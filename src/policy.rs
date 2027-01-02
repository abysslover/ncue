//! Shared "do not schedule here" policy (`ncue.policy/v1`).
//!
//! The file is the source of truth for the broker, the CLI and both GUIs. A file
//! that cannot be read or parsed is an error, so callers refuse to schedule.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::json::{parse, Json, Value};
use crate::procfs::resolve_real_home;

pub const SCHEMA: &str = "ncue.policy/v1";

/// A reserved host (`gpu == None`) or a single reserved GPU of a host.
#[derive(Clone, Debug, PartialEq)]
pub struct Reservation {
    pub host: String,
    /// Hostname the alias reported when reserved; empty when unknown.
    pub machine: String,
    pub gpu: Option<u32>,
    pub reason: String,
}

impl Reservation {
    fn covers(&self, aliases: &[&str], machine: &str, gpu: Option<u32>) -> bool {
        self.gpu == gpu
            && (aliases.contains(&self.host.as_str())
                || (!machine.is_empty() && (self.host == machine || self.machine == machine)))
    }
}

/// A host ncue never connects to by itself. Reserving is about running jobs;
/// this is about connecting at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub host: String,
    pub reason: String,
}

/// An explicit hardware/scheduling role label for a host (e.g. `gpu-server`,
/// `workstation`, `cpu-node`, `video-gen`).
#[derive(Clone, Debug, PartialEq)]
pub struct HostRole {
    pub host: String,
    pub machine: String,
    pub role: String,
}

impl HostRole {
    fn covers(&self, aliases: &[&str], machine: &str) -> bool {
        aliases.contains(&self.host.as_str())
            || (!machine.is_empty() && (self.host == machine || self.machine == machine))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    /// Cores of every host that are never handed out.
    pub reserve_cores: u32,
    pub reservations: Vec<Reservation>,
    pub blocked: Vec<Block>,
    pub roles: Vec<HostRole>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            reserve_cores: 1,
            reservations: Vec::new(),
            blocked: Vec::new(),
            roles: Vec::new(),
        }
    }
}

impl Policy {
    /// At least one core of a known host; none while its size is unknown.
    pub fn usable_cores(&self, total: u32) -> u32 {
        total.saturating_sub(self.reserve_cores).max(total.min(1))
    }

    /// The reservation of the host (`gpu == None`) or of one of its GPUs, matched
    /// by any alias of the machine or by the machine name itself.
    pub fn find(&self, aliases: &[&str], machine: &str, gpu: Option<u32>) -> Option<&Reservation> {
        self.reservations
            .iter()
            .find(|r| r.covers(aliases, machine, gpu))
    }

    /// Adds, replaces or removes the reservation of one host or GPU.
    pub fn set(&mut self, host: &str, machine: &str, gpu: Option<u32>, reserved: bool, reason: &str) {
        self.reservations
            .retain(|r| !r.covers(&[host], machine, gpu));
        if reserved {
            self.reservations.push(Reservation {
                host: host.to_string(),
                machine: machine.to_string(),
                gpu,
                reason: reason.to_string(),
            });
        }
    }

    /// Adds, replaces or removes one no-connect host.
    pub fn set_blocked(&mut self, host: &str, blocked: bool, reason: &str) {
        self.blocked.retain(|b| b.host != host);
        if blocked {
            self.blocked.push(Block {
                host: host.to_string(),
                reason: reason.to_string(),
            });
        }
    }

    /// Explicit role label for a host, matched by any alias or machine name.
    pub fn role(&self, aliases: &[&str], machine: &str) -> Option<&str> {
        self.roles
            .iter()
            .find(|r| r.covers(aliases, machine))
            .map(|r| r.role.as_str())
    }

    /// Sets or clears (when `role` is empty) the explicit role of one host.
    pub fn set_role(&mut self, host: &str, machine: &str, role: &str) {
        self.roles.retain(|r| !r.covers(&[host], machine));
        let trimmed = role.trim();
        if !trimmed.is_empty() {
            self.roles.push(HostRole {
                host: host.to_string(),
                machine: machine.to_string(),
                role: trimmed.to_string(),
            });
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let doc = parse(text).ok_or("not valid JSON")?;
        if doc.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
            return Err(format!("schema must be \"{SCHEMA}\""));
        }
        let mut policy = Policy::default();
        if let Some(v) = doc.get("reserve_cores") {
            policy.reserve_cores = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("reserve_cores must be a non-negative integer")?;
        }
        for (key, per_gpu) in [("reserved_hosts", false), ("reserved_gpus", true)] {
            let Some(list) = doc.get(key) else { continue };
            let Value::Arr(items) = list else {
                return Err(format!("{key} must be an array"));
            };
            for item in items {
                let text = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
                let host = text("host");
                if host.is_empty() {
                    return Err(format!("{key} entry without a host"));
                }
                let gpu = if per_gpu {
                    let index = item.get("gpu").and_then(Value::as_u64);
                    Some(
                        index
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or("reserved_gpus entry without a gpu index")?,
                    )
                } else {
                    None
                };
                policy.reservations.push(Reservation {
                    host: host.to_string(),
                    machine: text("machine").to_string(),
                    gpu,
                    reason: text("reason").to_string(),
                });
            }
        }
        if let Some(list) = doc.get("no_connect_hosts") {
            let Value::Arr(items) = list else {
                return Err("no_connect_hosts must be an array".to_string());
            };
            for item in items {
                let text = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
                if text("host").is_empty() {
                    return Err("no_connect_hosts entry without a host".to_string());
                }
                policy.set_blocked(text("host"), true, text("reason"));
            }
        }
        if let Some(list) = doc.get("host_roles") {
            let Value::Arr(items) = list else {
                return Err("host_roles must be an array".to_string());
            };
            for item in items {
                let text = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
                let host = text("host");
                let role = text("role");
                if host.is_empty() {
                    return Err("host_roles entry without a host".to_string());
                }
                if role.trim().is_empty() {
                    return Err("host_roles entry without a role".to_string());
                }
                policy.set_role(host, text("machine"), role);
            }
        }
        Ok(policy)
    }

    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("schema", SCHEMA);
        j.field_u64("reserve_cores", u64::from(self.reserve_cores));
        for (key, per_gpu) in [("reserved_hosts", false), ("reserved_gpus", true)] {
            j.field_arr_begin(key);
            for r in self.reservations.iter().filter(|r| r.gpu.is_some() == per_gpu) {
                j.obj_begin();
                j.field_str("host", &r.host);
                if !r.machine.is_empty() {
                    j.field_str("machine", &r.machine);
                }
                if let Some(gpu) = r.gpu {
                    j.field_u64("gpu", u64::from(gpu));
                }
                j.field_str("reason", &r.reason);
                j.obj_end();
            }
            j.arr_end();
        }
        j.field_arr_begin("no_connect_hosts");
        for b in &self.blocked {
            j.obj_begin();
            j.field_str("host", &b.host);
            j.field_str("reason", &b.reason);
            j.obj_end();
        }
        j.arr_end();
        j.field_arr_begin("host_roles");
        for r in &self.roles {
            j.obj_begin();
            j.field_str("host", &r.host);
            if !r.machine.is_empty() {
                j.field_str("machine", &r.machine);
            }
            j.field_str("role", &r.role);
            j.obj_end();
        }
        j.arr_end();
        j.obj_end();
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

/// `NCUE_POLICY_PATH`, else `~/.config/ncue/policy.json`.
pub fn policy_path() -> Option<PathBuf> {
    std::env::var_os("NCUE_POLICY_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| resolve_real_home().map(|h| h.join(".config/ncue/policy.json")))
}

/// Read-modify-write under an exclusive lock. A corrupt file is left untouched.
pub fn update(path: &Path, change: impl FnOnce(&mut Policy)) -> Result<Policy, String> {
    let lock_path = path.with_extension("lock");
    create_parent(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let _lock = lock_file(&lock_path, true).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let mut policy = Policy::load(path)?;
    change(&mut policy);
    let mut j = Json::with_capacity(1024);
    policy.write_json(&mut j);
    write_atomic(path, &j.finish()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(policy)
}

fn create_parent(path: &Path) -> io::Result<()> {
    let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Ok(());
    };
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn rename_replace(tmp: &Path, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        for _ in 0..9 {
            match fs::rename(tmp, path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return Err(e),
            }
        }
        fs::rename(tmp, path)
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, path)
    }
}

/// Writes a `0600` file by renaming a finished temporary file over `path`.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    create_parent(path)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = path.with_extension(format!("tmp-{}-{nanos}", std::process::id()));
    let result = private_options()
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| rename_replace(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Takes an exclusive advisory lock that lasts until the file is dropped.
/// With `wait` off, a lock held elsewhere is an error (`WouldBlock` / OS error).
pub fn lock_file(path: &Path, wait: bool) -> io::Result<File> {
    let file = private_options().create(true).truncate(false).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        let operation = if wait { LOCK_EX } else { LOCK_EX | LOCK_NB };
        // SAFETY: `file` owns a valid descriptor for the duration of the call.
        if unsafe { flock(file.as_raw_fd(), operation) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;

        #[repr(C)]
        struct Overlapped {
            internal: usize,
            internal_high: usize,
            offset: u32,
            offset_high: u32,
            h_event: *mut c_void,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn LockFileEx(
                h_file: *mut c_void,
                dw_flags: u32,
                dw_reserved: u32,
                n_number_of_bytes_to_lock_low: u32,
                n_number_of_bytes_to_lock_high: u32,
                lp_overlapped: *mut Overlapped,
            ) -> i32;
        }

        const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
        const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
        let flags = if wait {
            LOCKFILE_EXCLUSIVE_LOCK
        } else {
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY
        };
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: std::ptr::null_mut(),
        };
        // SAFETY: `file` owns a valid Windows handle for the duration of the call.
        if unsafe { LockFileEx(file.as_raw_handle(), flags, 0, u32::MAX, u32::MAX, &mut ov) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = wait;
    Ok(file)
}
