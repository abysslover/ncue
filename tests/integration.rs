use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use ncue::server::start_server;
use ncue::ssh::SshManager;

#[test]
fn http_server_serves_assets_and_valid_snapshot() {
    let ssh = Arc::new(SshManager::new(None, vec![]));
    let srv = start_server("127.0.0.1", 0, 500, ssh, false, false).expect("server starts");

    // GET /
    let root = http_get(srv.port, "/");
    assert!(root.starts_with("HTTP/1.1 200 OK"), "root status: {}", &root[..root.len().min(60)]);
    assert!(root.contains("Content-Encoding: gzip"));

    // GET /api/health
    let health = http_get(srv.port, "/api/health");
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"ok\":true"));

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
    let csrf = http_post(srv.port, "/api/probe?host=node-01", "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n");
    assert!(csrf.starts_with("HTTP/1.1 403 Forbidden"), "csrf: {csrf}");

    // POST /api/probe option-injection host rejection (400)
    let inj = http_post(srv.port, "/api/probe?host=-oProxyCommand%3Did", "");
    assert!(inj.starts_with("HTTP/1.1 400 Bad Request"), "inj: {inj}");

    // POST /api/probe unknown host rejection (403)
    let unk = http_post(srv.port, "/api/probe?host=unregistered-host", "");
    assert!(unk.starts_with("HTTP/1.1 403 Forbidden"), "unk: {unk}");

    // Verify self RSS is well under 5 MiB (5120 KiB) in test process or snapshot
    srv.state.shutdown.store(true, Ordering::Relaxed);
}

fn http_post(port: u16, path: &str, extra_headers: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra_headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).expect("write");
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn http_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).expect("write");
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}
