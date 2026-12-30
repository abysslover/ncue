use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ncue::server::start_server;
use ncue::ssh::SshManager;

#[test]
fn http_server_serves_assets_and_enforces_security() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let srv = start_server("127.0.0.1", 0, 500, ssh, false).expect("server starts");

    // GET /
    let root = http_get(srv.port, "/");
    assert!(
        root.starts_with("HTTP/1.1 200 OK"),
        "root status: {}",
        &root[..root.len().min(60)]
    );
    assert!(root.contains("Content-Encoding: gzip"));

    // GET /api/health + real self_rss_kib assertion
    let health = http_get(srv.port, "/api/health");
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"ok\":true"));
    let health_body = health.split("\r\n\r\n").nth(1).unwrap_or("");
    let rss_kib = extract_u64_field(health_body, "\"self_rss_kib\":").expect("self_rss_kib present");
    assert!(rss_kib > 0, "self_rss_kib should be > 0, got {rss_kib}");
    // Debug test binary includes libtest harness overhead; still verify bounded RSS (< 64 MiB)
    assert!(
        rss_kib < 65_536,
        "self_rss_kib unexpectedly high in test process: {rss_kib} KiB"
    );

    // GET /api/snapshot
    let snap = http_get(srv.port, "/api/snapshot");
    assert!(snap.starts_with("HTTP/1.1 200 OK"));
    let body = snap.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(body.starts_with("{\"ts\":"));
    assert!(body.contains("\"local\":{"));
    assert!(body.contains("\"command_groups\":["));
    assert!(body.contains("\"processes\":["));
    assert!(body.contains("\"gpus\":["));
    assert!(body.contains("\"nodes\":["));

    // POST /api/probe cross-site CSRF rejection (403)
    let csrf = http_post(
        srv.port,
        "/api/probe?host=node-01",
        "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n",
    );
    assert!(csrf.starts_with("HTTP/1.1 403 Forbidden"), "csrf: {csrf}");

    // Origin prefix-spoof rejection (with Host and without Host) -> 403
    let spoof_with_host = http_post(
        srv.port,
        "/api/probe-all",
        "Origin: http://127.0.0.1.evil.com\r\n",
    );
    assert!(
        spoof_with_host.starts_with("HTTP/1.1 403 Forbidden"),
        "spoof_with_host: {spoof_with_host}"
    );
    let spoof_no_host = http_raw(
        srv.port,
        "POST /api/probe-all HTTP/1.1\r\nOrigin: http://127.0.0.1.evil.com\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(
        spoof_no_host.starts_with("HTTP/1.1 403 Forbidden"),
        "spoof_no_host: {spoof_no_host}"
    );

    // Sec-Fetch-Site: same-site rejection -> 403
    let same_site = http_post(
        srv.port,
        "/api/config?interval=500",
        &format!(
            "Origin: http://127.0.0.1:{}\r\nSec-Fetch-Site: same-site\r\n",
            srv.port
        ),
    );
    assert!(
        same_site.starts_with("HTTP/1.1 403 Forbidden"),
        "same_site: {same_site}"
    );

    // Foreign DNS-rebinding Host header rejection -> 403 (GET and POST)
    let rebind_get = http_raw(
        srv.port,
        "GET /api/snapshot HTTP/1.1\r\nHost: evil.example:8792\r\nConnection: close\r\n\r\n",
    );
    assert!(
        rebind_get.starts_with("HTTP/1.1 403 Forbidden"),
        "rebind_get: {rebind_get}"
    );
    let rebind_post = http_raw(
        srv.port,
        "POST /api/probe-all HTTP/1.1\r\nHost: evil.example:8792\r\nOrigin: http://evil.example:8792\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(
        rebind_post.starts_with("HTTP/1.1 403 Forbidden"),
        "rebind_post: {rebind_post}"
    );

    // /api/probe-all & /api/config CSRF rejection -> 403, valid same-origin -> 202/200
    let probe_all_csrf = http_post(
        srv.port,
        "/api/probe-all",
        "Origin: https://attacker.test\r\n",
    );
    assert!(
        probe_all_csrf.starts_with("HTTP/1.1 403 Forbidden"),
        "probe_all_csrf: {probe_all_csrf}"
    );
    let cfg_csrf = http_post(
        srv.port,
        "/api/config?interval=500",
        "Origin: https://attacker.test\r\n",
    );
    assert!(
        cfg_csrf.starts_with("HTTP/1.1 403 Forbidden"),
        "cfg_csrf: {cfg_csrf}"
    );
    let cfg_ok = http_post(
        srv.port,
        "/api/config?interval=750",
        &format!(
            "Origin: http://127.0.0.1:{}\r\nSec-Fetch-Site: same-origin\r\n",
            srv.port
        ),
    );
    assert!(cfg_ok.starts_with("HTTP/1.1 200 OK"), "cfg_ok: {cfg_ok}");
    assert!(cfg_ok.contains("\"interval_ms\":750"));

    // POST /api/probe option-injection host rejection (400)
    let inj = http_post(srv.port, "/api/probe?host=-oProxyCommand%3Did", "");
    assert!(inj.starts_with("HTTP/1.1 400 Bad Request"), "inj: {inj}");

    // POST /api/probe unknown host rejection (403)
    let unk = http_post(srv.port, "/api/probe?host=unregistered-host", "");
    assert!(unk.starts_with("HTTP/1.1 403 Forbidden"), "unk: {unk}");

    srv.state.shutdown.store(true, Ordering::Relaxed);
}

#[test]
fn http_server_enforces_connection_cap_503() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let srv = start_server("127.0.0.1", 0, 1000, ssh, false).expect("server starts");

    // Hold 64 idle TCP connections open until active_conns reaches the cap
    let mut held: Vec<TcpStream> = Vec::with_capacity(64);
    for _ in 0..64 {
        held.push(TcpStream::connect(("127.0.0.1", srv.port)).expect("hold connect"));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while srv.state.active_conns.load(Ordering::Acquire) < 64 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        srv.state.active_conns.load(Ordering::Acquire),
        64,
        "expected 64 active connections"
    );

    // 65th connection must receive 503 Service Unavailable
    let resp = http_get(srv.port, "/api/health");
    assert!(
        resp.starts_with("HTTP/1.1 503 Service Unavailable"),
        "expected 503, got: {resp}"
    );

    drop(held);
    srv.state.shutdown.store(true, Ordering::Relaxed);
}

#[test]
fn cli_exit_code_contracts() {
    let bin = env!("CARGO_BIN_EXE_ncue");

    // 1. `ncue version` -> exit 0
    let ver = Command::new(bin)
        .arg("version")
        .output()
        .expect("run version");
    assert_eq!(ver.status.code(), Some(0));
    let ver_out = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_out.starts_with("ncue "), "version stdout: {ver_out}");

    // 2. Conflicting modes `ncue top --json` -> exit 2
    let conflict = Command::new(bin)
        .args(["top", "--json"])
        .output()
        .expect("run top --json");
    assert_eq!(conflict.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&conflict.stderr).contains("conflicting mode"),
        "conflict stderr: {}",
        String::from_utf8_lossy(&conflict.stderr)
    );

    // 3. Offline/missing SSH host `ncue ssh __missing__` -> exit 1 with stderr
    let ssh_missing = Command::new(bin)
        .args(["ssh", "__missing__"])
        .output()
        .expect("run ssh __missing__");
    assert_eq!(ssh_missing.status.code(), Some(1));
    let ssh_err = String::from_utf8_lossy(&ssh_missing.stderr);
    assert!(
        !ssh_err.trim().is_empty() && ssh_err.contains("__missing__"),
        "expected clean stderr for offline ssh host, got stderr={ssh_err:?} stdout={:?}",
        String::from_utf8_lossy(&ssh_missing.stdout)
    );

    // 4. Non-TTY `ncue tui` -> exit 2
    let tui_non_tty = Command::new(bin)
        .arg("tui")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run tui");
    assert_eq!(tui_non_tty.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&tui_non_tty.stderr).contains("interactive terminal"),
        "tui stderr: {}",
        String::from_utf8_lossy(&tui_non_tty.stderr)
    );

    // 5. Detached `ncue web --port 0` without `--fg` -> exit 2
    let web_port0 = Command::new(bin)
        .args(["web", "--port", "0", "--no-open"])
        .output()
        .expect("run web --port 0");
    assert_eq!(web_port0.status.code(), Some(2));
    let web_err = String::from_utf8_lossy(&web_port0.stderr);
    assert!(
        web_err.contains("--fg") && web_err.contains("--port 0"),
        "web --port 0 stderr: {web_err}"
    );

    // 6. `ncue -h` still prints full help including COMMANDS:
    let help = Command::new(bin)
        .arg("-h")
        .output()
        .expect("run -h");
    assert_eq!(help.status.code(), Some(0));
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(
        help_out.contains("COMMANDS:") && help_out.contains("OPTIONS:"),
        "help stdout: {help_out}"
    );

    // 7. Headless `DISPLAY="" WAYLAND_DISPLAY="" ncue` prints a single concise line mentioning `ncue -h`
    #[cfg(unix)]
    {
        let headless = Command::new(bin)
            .env("DISPLAY", "")
            .env("WAYLAND_DISPLAY", "")
            .env("SSH_TTY", "/dev/pts/0")
            .output()
            .expect("run headless ncue");
        assert_eq!(headless.status.code(), Some(0));
        let out = String::from_utf8_lossy(&headless.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "expected single concise startup line, got {} lines: {out:?}",
            lines.len()
        );
        assert!(
            lines[0].contains("no X11 DISPLAY found")
                && lines[0].contains("ncue -h")
                && !out.contains("COMMANDS:"),
            "unexpected headless output: {out:?}"
        );

        let wayland = Command::new(bin)
            .env("DISPLAY", "")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .output()
            .expect("run wayland-only ncue");
        assert_eq!(wayland.status.code(), Some(0));
        let wout = String::from_utf8_lossy(&wayland.stdout);
        let wlines: Vec<&str> = wout.lines().collect();
        assert_eq!(
            wlines.len(),
            1,
            "expected single concise wayland line, got {} lines: {wout:?}",
            wlines.len()
        );
        assert!(
            wlines[0].contains("Wayland-only")
                && wlines[0].contains("ncue -h")
                && !wout.contains("COMMANDS:"),
            "unexpected wayland output: {wout:?}"
        );
    }
}

fn extract_u64_field(json: &str, key: &str) -> Option<u64> {
    let idx = json.find(key)? + key.len();
    let digits: String = json[idx..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn http_raw(port: u16, req: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    stream.write_all(req.as_bytes()).expect("write");
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn http_post(port: u16, path: &str, extra_headers: &str) -> String {
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra_headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    http_raw(port, &req)
}

fn http_get(port: u16, path: &str) -> String {
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    http_raw(port, &req)
}
