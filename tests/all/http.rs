use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ncue::server::{start_server, start_server_with_security, ServerSecurity};
use ncue::ssh::SshManager;

#[test]
fn http_server_serves_assets_and_enforces_security() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let srv = start_server("127.0.0.1", 0, 500, ssh, false).expect("server starts");

    // GET / (Zero-JS Pure Rust SSR HTML)
    let root = http_get(srv.port, "/");
    assert!(
        root.starts_with("HTTP/1.1 200 OK"),
        "root status: {}",
        &root[..root.len().min(60)]
    );
    assert!(root.contains("text/html; charset=utf-8"));
    assert!(root.contains("Content-Security-Policy: default-src 'none'"));
    assert!(root.contains("X-Frame-Options: DENY"));
    assert!(root.contains("X-Content-Type-Options: nosniff"));
    assert!(root.contains("PURE RUST"));
    assert!(root.contains("MEMORY (RAM / SWAP)"));

    // GET /?view=storage
    let stor = http_get(srv.port, "/?view=storage&refresh=0");
    assert!(stor.starts_with("HTTP/1.1 200 OK"));
    assert!(stor.contains("STORAGE (DF)"));

    // GET /api/health + real self_rss_kib assertion
    let health = http_get(srv.port, "/api/health");
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"ok\":true"));
    assert!(health.contains("\"pure_rust\":true"));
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
    assert!(body.contains("\"storage\":["));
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
fn http_server_serves_static_assets_404_and_clamps_config() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let srv = start_server("127.0.0.1", 0, 1000, ssh, false).expect("server starts");

    let css = http_get(srv.port, "/styles.css");
    assert!(css.starts_with("HTTP/1.1 200 OK"), "css: {}", &css[..css.len().min(80)]);
    assert!(css.contains("text/css"));

    // Zero-JS pure Rust server does not expose /app.js
    let js = http_get(srv.port, "/app.js");
    assert!(
        js.starts_with("HTTP/1.1 404 Not Found"),
        "expected 404 for /app.js, got: {}",
        &js[..js.len().min(80)]
    );

    let missing = http_get(srv.port, "/does-not-exist");
    assert!(
        missing.starts_with("HTTP/1.1 404 Not Found"),
        "expected 404, got: {missing}"
    );

    let same_origin = format!(
        "Origin: http://127.0.0.1:{}\r\nSec-Fetch-Site: same-origin\r\n",
        srv.port
    );
    let low = http_post(srv.port, "/api/config?interval=50", &same_origin);
    assert!(low.starts_with("HTTP/1.1 200 OK"), "low: {low}");
    assert!(low.contains("\"interval_ms\":250"), "low body: {low}");

    let high = http_post(srv.port, "/api/config?interval=99999", &same_origin);
    assert!(high.starts_with("HTTP/1.1 200 OK"), "high: {high}");
    assert!(high.contains("\"interval_ms\":10000"), "high body: {high}");

    let probe_all_ok = http_post(srv.port, "/api/probe-all", &same_origin);
    assert!(
        probe_all_ok.starts_with("HTTP/1.1 202 Accepted"),
        "probe_all_ok: {probe_all_ok}"
    );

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
fn http_server_enforces_token_auth_and_read_only_mode() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let sec = ServerSecurity::for_bind("127.0.0.1", true, Some("top-secret-42".into()));
    let srv = start_server_with_security("127.0.0.1", 0, 1000, ssh, false, sec)
        .expect("secured server starts");

    // 1. Unauthenticated requests rejected with 401 + WWW-Authenticate
    let no_auth_snap = http_get(srv.port, "/api/snapshot");
    assert!(
        no_auth_snap.starts_with("HTTP/1.1 401 Unauthorized"),
        "expected 401, got: {no_auth_snap}"
    );
    assert!(no_auth_snap.contains("WWW-Authenticate: Bearer"));

    let bad_auth = http_raw(
        srv.port,
        &format!(
            "GET /api/snapshot HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer wrong\r\nConnection: close\r\n\r\n",
            srv.port
        ),
    );
    assert!(bad_auth.starts_with("HTTP/1.1 401 Unauthorized"));

    // 2. Valid Bearer header, X-NCUE-Token header, and ?token query all succeed on GET
    let ok_bearer = http_raw(
        srv.port,
        &format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer top-secret-42\r\nConnection: close\r\n\r\n",
            srv.port
        ),
    );
    assert!(ok_bearer.starts_with("HTTP/1.1 200 OK"), "ok_bearer: {ok_bearer}");
    assert!(ok_bearer.contains("\"read_only\":true"));
    assert!(ok_bearer.contains("\"auth\":true"));

    let ok_x_hdr = http_raw(
        srv.port,
        &format!(
            "GET /api/snapshot HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-NCUE-Token: top-secret-42\r\nConnection: close\r\n\r\n",
            srv.port
        ),
    );
    assert!(ok_x_hdr.starts_with("HTTP/1.1 200 OK"));

    let ok_qs = http_get(srv.port, "/?token=top-secret-42");
    assert!(ok_qs.starts_with("HTTP/1.1 200 OK"));
    assert!(ok_qs.contains("READ-ONLY"));
    assert!(ok_qs.contains("AUTH"));

    // 3. Even authenticated POST is rejected in read-only mode (403)
    let ro_post = http_post(
        srv.port,
        "/api/config?interval=500",
        &format!(
            "Authorization: Bearer top-secret-42\r\nOrigin: http://127.0.0.1:{}\r\nSec-Fetch-Site: same-origin\r\n",
            srv.port
        ),
    );
    assert!(
        ro_post.starts_with("HTTP/1.1 403 Forbidden") && ro_post.contains("read-only"),
        "expected read-only 403, got: {ro_post}"
    );

    srv.state.shutdown.store(true, Ordering::Relaxed);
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
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    http_raw(port, &req)
}
