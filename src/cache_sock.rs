//! The broker's local IPC endpoint: one NDJSON request line, one response line.
//! Uses a private Unix domain socket on Unix and a local-only Win32 Named Pipe
//! on Windows. Only the process holding `server.lock` owns the endpoint.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::Arc;

use crate::broker::{lease_path, socket_path, Broker};
use crate::policy::policy_path;
use crate::ssh::SshManager;

const MAX_LINE_BYTES: u64 = 64 * 1024;

fn answer_stream<S: Read + Write>(broker: &Broker, stream: S) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if reader.by_ref().take(MAX_LINE_BYTES).read_line(&mut line)? == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') && line.len() as u64 >= MAX_LINE_BYTES {
            return Ok(());
        }
        let mut response = broker.handle(line.trim());
        response.push('\n');
        let out = reader.get_mut();
        out.write_all(response.as_bytes())?;
        out.flush()?;
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::{self, File};
    use std::io::{self, BufRead, BufReader, Write};
    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    #[cfg(target_os = "android")]
    use std::os::unix::net::SocketAddr;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use super::answer_stream;
    use crate::broker::Broker;
    use crate::policy::lock_file;

    #[cfg(target_os = "android")]
    fn abstract_name(path: &Path) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in path.to_string_lossy().as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("ncue-{h:016x}")
    }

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
        #[cfg(not(target_os = "android"))]
        let listener = {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let listener = UnixListener::bind(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            listener
        };
        #[cfg(target_os = "android")]
        let listener = {
            let name = abstract_name(path);
            let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
            let listener = UnixListener::bind_addr(&addr)?;
            let _ = fs::write(path, format!("@{name}\n"));
            listener
        };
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
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                            let _ = answer_stream(&broker, stream);
                        });
                }
            })?;
        Ok(Some(Server {
            path: path.to_path_buf(),
            _lock: lock,
        }))
    }

    /// Sends one request to a running server.
    pub fn request(path: &Path, line: &str) -> io::Result<String> {
        #[cfg(not(target_os = "android"))]
        let mut stream = UnixStream::connect(path)?;
        #[cfg(target_os = "android")]
        let mut stream = {
            let name = abstract_name(path);
            let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
            UnixStream::connect_addr(&addr)?
        };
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
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, BufRead, BufReader, Write};
    use std::os::windows::io::FromRawHandle;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    use super::answer_stream;
    use crate::broker::Broker;
    use crate::policy::{lock_file, write_atomic};

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const ERROR_PIPE_BUSY: i32 = 231;
    const ERROR_PIPE_CONNECTED: i32 = 535;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut c_void) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// Maps an endpoint file path (or an explicit `\\.\pipe\...` path) to a
    /// deterministic local Win32 Named Pipe path.
    pub fn pipe_name_for(path: &Path) -> String {
        let raw = path.to_string_lossy();
        if raw.starts_with(r"\\.\pipe\") {
            return raw.into_owned();
        }
        let norm = raw.replace('/', "\\").to_ascii_lowercase();
        format!(r"\\.\pipe\ncue-{:016x}", fnv1a_64(norm.as_bytes()))
    }

    fn create_pipe_instance(pipe_wide: &[u16]) -> io::Result<Handle> {
        // SAFETY: `pipe_wide` is NUL-terminated UTF-16 and security attrs is NULL (default user DACL).
        let h = unsafe {
            CreateNamedPipeW(
                pipe_wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65_536,
                65_536,
                5_000,
                std::ptr::null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(h)
        }
    }

    /// Stops the pipe accept thread, removes the endpoint marker file, and
    /// releases `server.lock` when dropped.
    pub struct Server {
        path: PathBuf,
        pipe_name: String,
        stop: Arc<AtomicBool>,
        _lock: File,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Unblock a waiting ConnectNamedPipe call cleanly.
            let _ = OpenOptions::new().read(true).write(true).open(&self.pipe_name);
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Starts serving a local-only Win32 Named Pipe in the background.
    /// `Ok(None)` means another process already owns `server.lock`.
    pub fn serve(broker: Arc<Broker>, path: &Path) -> io::Result<Option<Server>> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let Ok(lock) = lock_file(&path.with_file_name("server.lock"), false) else {
            return Ok(None);
        };
        let pipe_name = pipe_name_for(path);
        let pipe_wide = to_wide(&pipe_name);
        // Create the first listening instance synchronously so callers can
        // connect as soon as `serve` returns.
        let first_raw = create_pipe_instance(&pipe_wide)? as usize;
        let _ = write_atomic(path, &format!("{pipe_name}\n"));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);

        thread::Builder::new()
            .name("ncue-pipe".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let mut current = Some(first_raw as Handle);
                loop {
                    let handle = match current.take() {
                        Some(h) => h,
                        None => match create_pipe_instance(&pipe_wide) {
                            Ok(h) => h,
                            Err(_) => break,
                        },
                    };
                    // SAFETY: `handle` is an owned valid pipe instance.
                    let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
                    let err = io::Error::last_os_error();
                    let ok =
                        connected != 0 || err.raw_os_error() == Some(ERROR_PIPE_CONNECTED);
                    if thread_stop.load(Ordering::Acquire) {
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                        break;
                    }
                    if ok {
                        // SAFETY: transfers ownership of the connected pipe handle to `File`.
                        let file = unsafe { File::from_raw_handle(handle) };
                        let broker = Arc::clone(&broker);
                        let _ = thread::Builder::new()
                            .name("ncue-pipe-c".into())
                            .stack_size(512 * 1024)
                            .spawn(move || {
                                let _ = answer_stream(&broker, file);
                            });
                    } else {
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                    }
                }
            })?;

        Ok(Some(Server {
            path: path.to_path_buf(),
            pipe_name,
            stop,
            _lock: lock,
        }))
    }

    /// Sends one NDJSON request line to the local broker Named Pipe.
    pub fn request(path: &Path, line: &str) -> io::Result<String> {
        let pipe_name = pipe_name_for(path);
        let pipe_wide = to_wide(&pipe_name);
        let mut stream = None;
        for attempt in 0..8 {
            match OpenOptions::new().read(true).write(true).open(&pipe_name) {
                Ok(f) => {
                    stream = Some(f);
                    break;
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 7 => {
                    // SAFETY: `pipe_wide` is NUL-terminated UTF-16.
                    unsafe {
                        let _ = WaitNamedPipeW(pipe_wide.as_ptr(), 3_000);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        let mut stream = stream.ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()?;
        let mut response = String::new();
        BufReader::new(stream).read_line(&mut response)?;
        while response.ends_with('\n') || response.ends_with('\r') {
            response.pop();
        }
        if response.is_empty() {
            Err(io::ErrorKind::UnexpectedEof.into())
        } else {
            Ok(response)
        }
    }
}

pub use imp::{request, serve, Server};

/// Lets an open dashboard answer broker requests from its own SSH sessions, so
/// no second process polls the same hosts. `None` when another one already does.
pub fn serve_from_dashboard(ssh: Arc<SshManager>) -> Option<Server> {
    let broker = Arc::new(Broker::new(Some(ssh), policy_path()?, lease_path(), true));
    let server = serve(Arc::clone(&broker), &socket_path()).ok()??;
    broker.start_refresher();
    Some(server)
}
