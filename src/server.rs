use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::GpuCollector;
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
use crate::DashboardSnapshot;

const INDEX_HTML_GZ: &[u8] = include_bytes!("../web/dist/index.html.gz");
const STYLES_CSS_GZ: &[u8] = include_bytes!("../web/dist/styles.css.gz");
const APP_JS_GZ: &[u8] = include_bytes!("../web/dist/app.js.gz");

pub struct ServerState {
    pub latest_json: Mutex<String>,
    pub version: AtomicU64,
    pub interval_ms: AtomicU64,
    pub active_sse: AtomicUsize,
    pub active_conns: AtomicUsize,
    pub shutdown: AtomicBool,
    pub bind_host: String,
    pub ssh: Arc<SshManager>,
}

const MAX_ACTIVE_CONNS: usize = 64;

pub struct ServerHandle {
    pub addr: String,
    pub port: u16,
    pub state: Arc<ServerState>,
}

pub fn start_server(
    bind_host: &str,
    port: u16,
    interval_ms: u64,
    ssh_mgr: Arc<SshManager>,
    probe_ssh_on_start: bool,
) -> Result<ServerHandle, String> {
    let listener = TcpListener::bind((bind_host, port))
        .map_err(|e| format!("failed to bind {bind_host}:{port}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr failed: {e}"))?;
    let actual_port = local_addr.port();

    // Prime collectors and grab immediate first snapshot so first HTTP load has instant data
    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    if probe_ssh_on_start {
        ssh_mgr.probe_all_async();
    } else {
        ssh_mgr.probe_active_async();
    }
    thread::sleep(Duration::from_millis(100));

    let (gpus, gpu_pid_mem) = gpu.sample();
    let local = proc.sample(&gpu_pid_mem);
    let init_snap = DashboardSnapshot {
        timestamp_ms: now_ms(),
        interval_ms,
        self_rss_kib: self_rss_kib(),
        local,
        gpus,
        nodes: ssh_mgr.snapshot_list(),
    };

    let state = Arc::new(ServerState {
        latest_json: Mutex::new(init_snap.to_json()),
        version: AtomicU64::new(1),
        interval_ms: AtomicU64::new(interval_ms.clamp(250, 10_000)),
        active_sse: AtomicUsize::new(0),
        active_conns: AtomicUsize::new(0),
        shutdown: AtomicBool::new(false),
        bind_host: bind_host.trim().to_ascii_lowercase(),
        ssh: Arc::clone(&ssh_mgr),
    });

    // Background sampler thread (small stack to keep RSS tiny)
    let sampler_state = Arc::clone(&state);
    thread::Builder::new()
        .name("ncue-sampler".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let mut last_ssh_refresh = Instant::now();
            let mut last_active_probe = Instant::now();

            while !sampler_state.shutdown.load(Ordering::Relaxed) {
                let sleep_ms = sampler_state.interval_ms.load(Ordering::Relaxed);
                thread::sleep(Duration::from_millis(sleep_ms));

                if last_ssh_refresh.elapsed() >= Duration::from_secs(5) {
                    sampler_state.ssh.refresh_discovery();
                    last_ssh_refresh = Instant::now();
                }
                if last_active_probe.elapsed() >= Duration::from_secs(12) {
                    sampler_state.ssh.probe_active_async();
                    last_active_probe = Instant::now();
                }

                let (gpus, gpu_pid_mem) = gpu.sample();
                let local = proc.sample(&gpu_pid_mem);
                let snap = DashboardSnapshot {
                    timestamp_ms: now_ms(),
                    interval_ms: sleep_ms,
                    self_rss_kib: self_rss_kib(),
                    local,
                    gpus,
                    nodes: sampler_state.ssh.snapshot_list(),
                };
                let json = snap.to_json();
                {
                    let mut guard = sampler_state.latest_json.lock().unwrap();
                    *guard = json;
                }
                sampler_state.version.fetch_add(1, Ordering::Release);
            }
        })
        .map_err(|e| format!("failed to spawn sampler thread: {e}"))?;

    // Background accept loop
    let accept_state = Arc::clone(&state);
    let _ = listener.set_nonblocking(true);
    thread::Builder::new()
        .name("ncue-http".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            while !accept_state.shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let prev = accept_state.active_conns.fetch_add(1, Ordering::AcqRel);
                        if prev >= MAX_ACTIVE_CONNS {
                            accept_state.active_conns.fetch_sub(1, Ordering::AcqRel);
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            send_json(
                                &mut stream,
                                "503 Service Unavailable",
                                "{\"error\":\"too many connections\"}",
                            );
                            continue;
                        }
                        let st = Arc::clone(&accept_state);
                        if thread::Builder::new()
                            .name("ncue-conn".into())
                            .stack_size(256 * 1024)
                            .spawn(move || {
                                handle_client(stream, Arc::clone(&st));
                                st.active_conns.fetch_sub(1, Ordering::AcqRel);
                            })
                            .is_err()
                        {
                            accept_state.active_conns.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })
        .map_err(|e| format!("failed to spawn http thread: {e}"))?;

    let display_host = if bind_host == "0.0.0.0" {
        "127.0.0.1"
    } else {
        bind_host
    };
    Ok(ServerHandle {
        addr: format!("http://{display_host}:{actual_port}"),
        port: actual_port,
        state,
    })
}

fn extract_authority_host(authority: &str) -> Option<&str> {
    let s = authority.trim();
    if s.is_empty() || s.contains('/') || s.contains('@') || s.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']')?;
        let after = &rest[end + 1..];
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        return Some(&s[..end + 2]);
    }
    if let Some((host, port)) = s.rsplit_once(':') {
        if host.contains(':') || port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(host)
    } else {
        Some(s)
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn is_allowed_host_header(host_hdr: Option<&str>, bind_host: &str) -> bool {
    let Some(raw) = host_hdr else {
        return true;
    };
    let Some(host) = extract_authority_host(raw) else {
        return false;
    };
    if is_loopback_host(host) {
        return true;
    }
    let trimmed_bind = bind_host.trim();
    if trimmed_bind == "0.0.0.0" || trimmed_bind == "::" {
        let bare = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        return bare.parse::<std::net::IpAddr>().is_ok();
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    bare.eq_ignore_ascii_case(trimmed_bind)
}

fn is_same_origin_post(
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
    host: Option<&str>,
    bind_host: &str,
) -> bool {
    if let Some(site) = sec_fetch_site {
        let s = site.trim();
        if !s.eq_ignore_ascii_case("same-origin") && !s.eq_ignore_ascii_case("none") {
            return false;
        }
    }
    if !is_allowed_host_header(host, bind_host) {
        return false;
    }
    if let Some(orig) = origin {
        let o = orig.trim();
        let Some(stripped) = o
            .strip_prefix("http://")
            .or_else(|| o.strip_prefix("https://"))
        else {
            return false;
        };
        let authority = stripped.trim_end_matches('/');
        let Some(orig_host) = extract_authority_host(authority) else {
            return false;
        };
        if let Some(h) = host {
            if !authority.eq_ignore_ascii_case(h.trim()) {
                return false;
            }
        } else if !is_loopback_host(orig_host) {
            return false;
        }
    }
    true
}

fn handle_client(mut stream: TcpStream, state: Arc<ServerState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let mut host_hdr: Option<String> = None;
    let mut origin_hdr: Option<String> = None;
    let mut fetch_site_hdr: Option<String> = None;
    let mut hdr = String::new();
    for _ in 0..64 {
        if Instant::now() >= deadline {
            return;
        }
        hdr.clear();
        if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr == "\r\n" || hdr == "\n" {
            break;
        }
        if let Some((k, v)) = hdr.split_once(':') {
            let kl = k.trim();
            let val = v.trim();
            if kl.eq_ignore_ascii_case("host") {
                host_hdr = Some(val.to_string());
            } else if kl.eq_ignore_ascii_case("origin") {
                origin_hdr = Some(val.to_string());
            } else if kl.eq_ignore_ascii_case("sec-fetch-site") {
                fetch_site_hdr = Some(val.to_string());
            }
        }
    }

    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));

    if !is_allowed_host_header(host_hdr.as_deref(), &state.bind_host) {
        send_json(
            &mut stream,
            "403 Forbidden",
            "{\"error\":\"invalid host header\"}",
        );
        return;
    }

    if method == "POST"
        && !is_same_origin_post(
            origin_hdr.as_deref(),
            fetch_site_hdr.as_deref(),
            host_hdr.as_deref(),
            &state.bind_host,
        )
    {
        send_json(
            &mut stream,
            "403 Forbidden",
            "{\"error\":\"cross-origin POST rejected\"}",
        );
        return;
    }

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            send_gz(&mut stream, "text/html; charset=utf-8", INDEX_HTML_GZ);
        }
        ("GET", "/styles.css") => {
            send_gz(&mut stream, "text/css; charset=utf-8", STYLES_CSS_GZ);
        }
        ("GET", "/app.js") => {
            send_gz(
                &mut stream,
                "application/javascript; charset=utf-8",
                APP_JS_GZ,
            );
        }
        ("GET", "/api/snapshot") => {
            let body = state.latest_json.lock().unwrap().clone();
            send_json(&mut stream, "200 OK", &body);
        }
        ("GET", "/api/health") => {
            let body = format!(
                "{{\"ok\":true,\"self_rss_kib\":{},\"sse_clients\":{}}}",
                self_rss_kib(),
                state.active_sse.load(Ordering::Relaxed)
            );
            send_json(&mut stream, "200 OK", &body);
        }
        ("GET", "/events") => {
            serve_sse(stream, state);
        }
        ("POST", "/api/probe") => {
            if let Some(host) = query_param(query, "host") {
                if !crate::ssh::is_valid_probe_target(&host) {
                    send_json(&mut stream, "400 Bad Request", "{\"error\":\"invalid host\"}");
                    return;
                }
                state.ssh.refresh_discovery();
                if !state.ssh.is_allowed_web_probe(&host) {
                    send_json(
                        &mut stream,
                        "403 Forbidden",
                        "{\"error\":\"host not in discovered SSH or Slurm nodes\"}",
                    );
                    return;
                }
                state.ssh.probe_one_async(&host);
                send_json(&mut stream, "202 Accepted", "{\"ok\":true}");
            } else {
                send_json(&mut stream, "400 Bad Request", "{\"error\":\"missing host\"}");
            }
        }
        ("POST", "/api/probe-all") => {
            state.ssh.refresh_discovery();
            state.ssh.probe_all_async();
            send_json(&mut stream, "202 Accepted", "{\"ok\":true}");
        }
        ("POST", "/api/config") => {
            if let Some(ms_str) = query_param(query, "interval") {
                if let Ok(ms) = ms_str.parse::<u64>() {
                    let clamped = ms.clamp(250, 10_000);
                    state.interval_ms.store(clamped, Ordering::Relaxed);
                    send_json(
                        &mut stream,
                        "200 OK",
                        &format!("{{\"ok\":true,\"interval_ms\":{clamped}}}"),
                    );
                    return;
                }
            }
            send_json(
                &mut stream,
                "400 Bad Request",
                "{\"error\":\"invalid interval\"}",
            );
        }
        _ => {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found",
            );
        }
    }
}

fn serve_sse(mut stream: TcpStream, state: Arc<ServerState>) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let hdr = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "X-Accel-Buffering: no\r\n\r\n"
    );
    if stream.write_all(hdr.as_bytes()).is_err() {
        return;
    }

    state.active_sse.fetch_add(1, Ordering::Relaxed);

    let mut last_ver = 0u64;
    let mut last_ping = Instant::now();

    while !state.shutdown.load(Ordering::Relaxed) {
        let ver = state.version.load(Ordering::Acquire);
        if ver != last_ver {
            let payload = state.latest_json.lock().unwrap().clone();
            if write!(stream, "data: {payload}\n\n").is_err() || stream.flush().is_err() {
                break;
            }
            last_ver = ver;
            last_ping = Instant::now();
        } else if last_ping.elapsed() >= Duration::from_secs(10) {
            if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                break;
            }
            last_ping = Instant::now();
        }
        thread::sleep(Duration::from_millis(80));
    }

    state.active_sse.fetch_sub(1, Ordering::Relaxed);
}

fn send_gz(stream: &mut TcpStream, content_type: &str, gz: &[u8]) {
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Encoding: gzip\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        gz.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(gz);
}

fn send_json(stream: &mut TcpStream, status: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(url_decode(v));
            }
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_host_and_same_origin_post_strictly() {
        // Loopback & exact bound host
        assert!(is_allowed_host_header(Some("127.0.0.1:8792"), "127.0.0.1"));
        assert!(is_allowed_host_header(Some("localhost:8792"), "127.0.0.1"));
        assert!(is_allowed_host_header(Some("[::1]:8792"), "127.0.0.1"));
        assert!(!is_allowed_host_header(Some("evil.example:8792"), "127.0.0.1"));
        assert!(!is_allowed_host_header(Some("127.0.0.1.evil.com:8792"), "127.0.0.1"));
        assert!(is_allowed_host_header(Some("192.168.1.50:8792"), "0.0.0.0"));
        assert!(!is_allowed_host_header(Some("evil.example:8792"), "0.0.0.0"));

        // Sec-Fetch-Site must be same-origin or none
        assert!(is_same_origin_post(
            Some("http://127.0.0.1:8792"),
            Some("same-origin"),
            Some("127.0.0.1:8792"),
            "127.0.0.1"
        ));
        assert!(is_same_origin_post(None, Some("none"), Some("127.0.0.1:8792"), "127.0.0.1"));
        assert!(!is_same_origin_post(
            Some("http://127.0.0.1:8792"),
            Some("same-site"),
            Some("127.0.0.1:8792"),
            "127.0.0.1"
        ));
        assert!(!is_same_origin_post(
            Some("http://127.0.0.1.evil.com"),
            None,
            None,
            "127.0.0.1"
        ));
        assert!(is_same_origin_post(
            Some("http://[::1]:8792"),
            None,
            None,
            "127.0.0.1"
        ));
    }
}
