//! The broker's Unix socket: one NDJSON request line, one response line.
//! Only the process holding `server.lock` owns the socket.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::broker::{lease_path, socket_path, Broker};
use crate::policy::{lock_file, policy_path};
use crate::ssh::SshManager;

const MAX_LINE_BYTES: u64 = 64 * 1024;

/// Removes the socket file when dropped and releases the ownership lock.
pub struct Server {
    path: PathBuf,
    _lock: File,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Creates the socket's directory and refuses one that another user controls.
fn private_dir(path: &Path) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("socket path has no directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { getuid() } {
        return Err(io::Error::other(format!(
            "{} is not a directory of this user",
            dir.display()
        )));
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Starts serving in the background. `Ok(None)` means another process already
/// serves this socket.
pub fn serve(broker: Arc<Broker>, path: &Path) -> io::Result<Option<Server>> {
    private_dir(path)?;
    let Ok(lock) = lock_file(&path.with_file_name("server.lock"), false) else {
        return Ok(None);
    };
    // Holding the lock, any socket file left behind is stale.
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    thread::Builder::new()
        .name("ncue-sock".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let broker = Arc::clone(&broker);
                let _ = thread::Builder::new()
                    .name("ncue-sock-c".into())
                    .stack_size(512 * 1024)
                    .spawn(move || {
                        let _ = answer(&broker, stream);
                    });
            }
        })?;
    Ok(Some(Server {
        path: path.to_path_buf(),
        _lock: lock,
    }))
}

fn answer(broker: &Broker, stream: UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if input.by_ref().take(MAX_LINE_BYTES).read_line(&mut line)? == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') && line.len() as u64 >= MAX_LINE_BYTES {
            return Ok(());
        }
        let mut response = broker.handle(line.trim());
        response.push('\n');
        out.write_all(response.as_bytes())?;
    }
}

/// Sends one request to a running server.
pub fn request(path: &Path, line: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response)?;
    if response.ends_with('\n') {
        response.pop();
        Ok(response)
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

/// Lets an open dashboard answer broker requests from its own SSH sessions, so
/// no second process polls the same hosts. `None` when another one already does.
pub fn serve_from_dashboard(ssh: Arc<SshManager>) -> Option<Server> {
    let broker = Arc::new(Broker::new(Some(ssh), policy_path()?, lease_path(), true));
    let server = serve(Arc::clone(&broker), &socket_path()).ok()??;
    broker.start_refresher();
    Some(server)
}
