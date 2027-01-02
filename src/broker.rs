//! The in-memory resource broker behind `ncue pool | pick | release | policy`:
//! it keeps host state cached and answers one-line JSON requests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::GpuCollector;
use crate::json::{parse, Json, Value};
use crate::policy::{self, Policy};
use crate::procfs::ProcCollector;
use crate::schedule::{
    aliases, free_cores, load_leases, save_leases, select, Choice, GpuState, HostState, Kind, Lease,
    Request, Skip, DEFAULT_TTL_SECS, MAX_TTL_SECS,
};
use crate::ssh::{RemoteNodeSnapshot, SshManager};

pub const LOCAL_HOST: &str = "local";
/// Cached local data older than this is collected again before answering.
const LOCAL_MAX_AGE: Duration = Duration::from_secs(4);
const LOCAL_REFRESH: Duration = Duration::from_secs(2);
/// Remote data older than this is never used to place work.
const REMOTE_FRESH_MS: u64 = 15_000;
const REMOTE_REFRESH_MS: u64 = 10_000;
const OFFLINE_RETRY_MS: u64 = 60_000;
const PROBE_WAIT: Duration = Duration::from_secs(7);
/// Background refreshing stops this long after the last request.
const ACTIVE_FOR: Duration = Duration::from_secs(60);

fn unix_now() -> (u64, u64) {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs(), d.as_millis() as u64)
}

/// `NCUE_CACHE_SOCK`, else a per-user directory that every process of the user
/// agrees on even without `XDG_RUNTIME_DIR` (agent shells often lack it).
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NCUE_CACHE_SOCK").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn getuid() -> u32;
        }
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { getuid() };
        let run = PathBuf::from(format!("/run/user/{uid}"));
        if run.is_dir() {
            return run.join("ncue/cache.sock");
        }
        if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("ncue/cache.sock");
        }
        PathBuf::from(format!("/tmp/ncue-{uid}/cache.sock"))
    }
    #[cfg(not(unix))]
    std::env::temp_dir().join("ncue/cache.sock")
}

/// The lease table lives next to the socket.
pub fn lease_path() -> PathBuf {
    socket_path().with_file_name("leases.json")
}

pub fn error_json(code: &str, detail: &str) -> String {
    let mut j = Json::with_capacity(128);
    j.obj_begin();
    j.field_bool("ok", false);
    j.field_str("error", code);
    j.field_str("detail", detail);
    j.obj_end();
    j.finish()
}

fn field_opt_str(j: &mut Json, key: &str, value: Option<&str>) {
    j.key(key);
    match value {
        Some(v) => j.str_val(v),
        None => j.null_val(),
    }
}

#[derive(Default)]
struct LocalProbe {
    collectors: Option<(ProcCollector, GpuCollector)>,
    cached: Option<(Instant, HostState)>,
}

impl LocalProbe {
    fn state(&mut self, max_age: Duration) -> HostState {
        if let Some((at, state)) = &self.cached {
            if at.elapsed() < max_age {
                let mut state = state.clone();
                state.age_ms = at.elapsed().as_millis() as u64;
                return state;
            }
        }
        // A usage percentage needs two close samples, so prime after a pause.
        let stale = self
            .cached
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(10));
        let (proc, gpu) = self
            .collectors
            .get_or_insert_with(|| (ProcCollector::new(), GpuCollector::new()));
        if stale {
            proc.prime();
            thread::sleep(Duration::from_millis(100));
        }
        let (gpus, pids) = gpu.sample();
        let snap = proc.sample(&pids);
        let cores = match snap.cpu_cores_pct.len() {
            0 => thread::available_parallelism().map_or(1, |n| n.get()),
            n => n,
        };
        let state = HostState {
            host: LOCAL_HOST.to_string(),
            machine: snap.hostname.clone(),
            reachable: true,
            age_ms: 0,
            cpu_total: cores as u32,
            cpu_busy_pct: snap.cpu_total_pct,
            mem_avail_mib: snap.mem.available_kib / 1024,
            gpus: gpus.iter().map(gpu_state).collect(),
            unschedulable: None,
        };
        self.cached = Some((Instant::now(), state.clone()));
        state
    }
}

fn gpu_state(g: &crate::gpu::GpuInfo) -> GpuState {
    GpuState {
        index: g.index,
        name: g.name.clone(),
        vram_total_mib: g.mem_total_mib,
        vram_free_mib: g.mem_total_mib.saturating_sub(g.mem_used_mib),
        util_pct: g.util_pct,
    }
}

fn remote_state(n: &RemoteNodeSnapshot, now_ms: u64, blocked: bool) -> HostState {
    let age_ms = now_ms.saturating_sub(n.updated_ms);
    let available = if n.mem_available_kib > 0 {
        n.mem_available_kib
    } else {
        n.mem_total_kib.saturating_sub(n.mem_used_kib)
    };
    HostState {
        host: n.alias.clone(),
        machine: n.hostname.clone(),
        reachable: !blocked && n.status == "online" && age_ms <= REMOTE_FRESH_MS,
        age_ms,
        // A host never probed has no known size.
        cpu_total: if n.updated_ms == 0 { 0 } else { n.cpu_count },
        cpu_busy_pct: n.cpu_pct,
        mem_avail_mib: available / 1024,
        gpus: n.gpus.iter().map(gpu_state).collect(),
        unschedulable: if blocked {
            Some("on the no-connect list")
        } else if n.slurm.is_some() {
            Some("Slurm manages it: submit jobs through Slurm")
        } else if n.jump_host.is_some() {
            Some("reached through a jump host: schedule through it")
        } else if n.status == "online" && n.mem_total_kib == 0 {
            Some("reports no Linux metrics")
        } else {
            None
        },
    }
}

pub struct Broker {
    ssh: Option<Arc<SshManager>>,
    local: Mutex<LocalProbe>,
    leases: Mutex<Result<Vec<Lease>, String>>,
    policy_path: PathBuf,
    lease_path: PathBuf,
    /// `None` until the first request.
    last_request: Mutex<Option<Instant>>,
    started: Instant,
    signal: Condvar,
    serial: AtomicU64,
    /// Off in the one-shot fallback, where leases could race another process.
    claims: bool,
}

impl Broker {
    /// `ssh == None` schedules on this machine only.
    pub fn new(
        ssh: Option<Arc<SshManager>>,
        policy_path: PathBuf,
        lease_path: PathBuf,
        claims: bool,
    ) -> Self {
        let leases = load_leases(&lease_path, unix_now().0);
        Self {
            ssh,
            local: Mutex::default(),
            leases: Mutex::new(leases),
            policy_path,
            lease_path,
            last_request: Mutex::new(None),
            started: Instant::now(),
            signal: Condvar::new(),
            serial: AtomicU64::new(0),
            claims,
        }
    }

    pub fn idle_for(&self) -> Duration {
        self.last_request
            .lock()
            .unwrap()
            .unwrap_or(self.started)
            .elapsed()
    }

    /// Keeps the cache warm while requests keep coming; otherwise sleeps
    /// without any wakeup.
    pub fn start_refresher(self: &Arc<Self>) {
        let broker = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("ncue-broker".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut discovered = Instant::now();
                loop {
                    {
                        let mut last = broker.last_request.lock().unwrap();
                        while last.is_none_or(|at| at.elapsed() >= ACTIVE_FOR) {
                            last = broker.signal.wait(last).unwrap();
                        }
                    }
                    thread::sleep(LOCAL_REFRESH);
                    broker.local.lock().unwrap().state(LOCAL_REFRESH);
                    if let Some(ssh) = &broker.ssh {
                        if discovered.elapsed() >= Duration::from_secs(30) {
                            ssh.refresh_discovery();
                            discovered = Instant::now();
                        }
                        let now = unix_now().1;
                        for n in ssh.snapshot_list() {
                            let age = now.saturating_sub(n.updated_ms);
                            if (n.status == "online" && age > REMOTE_REFRESH_MS)
                                || (n.status == "offline" && age > OFFLINE_RETRY_MS)
                            {
                                ssh.refresh_one(&n.alias);
                            }
                        }
                    }
                }
            });
    }

    fn touch(&self) {
        *self.last_request.lock().unwrap() = Some(Instant::now());
        self.signal.notify_all();
    }

    /// Probes every host the policy lets it connect to, without waiting.
    pub fn warm_up(&self) {
        let Some(ssh) = &self.ssh else { return };
        for n in ssh.snapshot_list() {
            ssh.refresh_one(&n.alias);
        }
    }

    /// Waits for hosts never probed yet and, with `fresh`, for stale ones.
    fn await_remote(&self, only: Option<&str>, fresh: bool) {
        let Some(ssh) = &self.ssh else { return };
        if only == Some(LOCAL_HOST) {
            return;
        }
        let blocked = ssh.blocked();
        let started = Instant::now();
        while started.elapsed() < PROBE_WAIT {
            let now = unix_now().1;
            let mut pending = false;
            for n in ssh.snapshot_list() {
                let wanted = !blocked.covers(&n.alias)
                    && match only {
                        Some(alias) => n.alias == alias,
                        None => n.jump_host.is_none(),
                    };
                let stale = n.status == "online"
                    && now.saturating_sub(n.updated_ms) > REMOTE_FRESH_MS;
                if wanted && (n.updated_ms == 0 || n.status == "probing" || (fresh && stale)) {
                    if n.status != "probing" {
                        ssh.refresh_one(&n.alias);
                    }
                    pending = true;
                }
            }
            if !pending {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// This machine first, then every SSH host.
    fn hosts(&self) -> Vec<HostState> {
        let mut hosts = vec![self.local.lock().unwrap().state(LOCAL_MAX_AGE)];
        if let Some(ssh) = &self.ssh {
            let now = unix_now().1;
            let blocked = ssh.blocked();
            let mut remote: Vec<HostState> = ssh
                .snapshot_list()
                .iter()
                .filter(|n| n.alias != LOCAL_HOST)
                .map(|n| remote_state(n, now, blocked.covers(&n.alias)))
                .collect();
            remote.sort_by(|a, b| a.host.cmp(&b.host));
            hosts.extend(remote);
        }
        hosts
    }

    /// Answers one request line with one response line (without newline).
    pub fn handle(&self, line: &str) -> String {
        let Some(req) = parse(line) else {
            return error_json("bad_request", "request is not a JSON object");
        };
        self.touch();
        match req.get("op").and_then(Value::as_str) {
            Some("pool") => self.pool(),
            Some("pick") => self.pick(&req),
            Some("release") => self.release(&req),
            Some("policy_list") => match Policy::load(&self.policy_path) {
                Ok(p) => policy_json(&p),
                Err(e) => error_json("policy_invalid", &e),
            },
            Some("policy_set") => self.policy_set(&req),
            _ => error_json(
                "bad_request",
                "op must be pool, pick, release, policy_list or policy_set",
            ),
        }
    }

    fn pool(&self) -> String {
        self.await_remote(None, false);
        let hosts = self.hosts();
        let loaded = Policy::load(&self.policy_path);
        let policy = loaded.as_ref().cloned().unwrap_or_default();
        let (now, _) = unix_now();
        let leases = match &*self.leases.lock().unwrap() {
            Ok(l) => l.iter().filter(|l| l.expires_at > now).cloned().collect(),
            Err(_) => Vec::new(),
        };

        let mut j = Json::with_capacity(8 * 1024);
        j.obj_begin();
        j.field_bool("ok", true);
        j.field_bool("cached", self.claims);
        j.field_u64("cache_age_ms", hosts[0].age_ms);
        j.field_u64("reserve_cores", u64::from(policy.reserve_cores));
        field_opt_str(
            &mut j,
            "policy_error",
            loaded.as_ref().err().map(String::as_str),
        );
        j.field_arr_begin("hosts");
        for host in &hosts {
            let names = aliases(host, &hosts);
            // A policy that cannot be read reserves everything.
            let reason = |gpu: Option<u32>| match &loaded {
                Ok(p) => p.find(&names, &host.machine, gpu).map(|r| r.reason.clone()),
                Err(_) => Some("policy_invalid".to_string()),
            };
            let host_reason = reason(None);
            j.obj_begin();
            j.field_str("host", &host.host);
            j.field_str("machine", &host.machine);
            j.field_bool("reachable", host.reachable);
            j.field_u64("age_ms", host.age_ms);
            j.field_bool("reserved", host_reason.is_some());
            field_opt_str(&mut j, "reserve_reason", host_reason.as_deref());
            field_opt_str(&mut j, "skip_reason", host.unschedulable);
            j.field_u64("cpu_total", u64::from(host.cpu_total));
            j.field_u64("cpu_usable", u64::from(policy.usable_cores(host.cpu_total)));
            j.field_u64("cpu_free", u64::from(free_cores(host, &policy, &leases)));
            j.field_f64("cpu_busy_pct", host.cpu_busy_pct);
            j.field_u64("mem_avail_mib", host.mem_avail_mib);
            j.field_arr_begin("gpus");
            for gpu in &host.gpus {
                let gpu_reason = reason(Some(gpu.index)).or_else(|| host_reason.clone());
                let machine = if host.machine.is_empty() {
                    &host.host
                } else {
                    &host.machine
                };
                let lease = leases
                    .iter()
                    .find(|l| l.on_machine(machine) && l.gpu_index == Some(gpu.index));
                j.obj_begin();
                j.field_u64("index", u64::from(gpu.index));
                j.field_str("name", &gpu.name);
                j.field_u64("vram_total_mib", gpu.vram_total_mib);
                j.field_u64("vram_free_mib", gpu.vram_free_mib);
                j.field_u64("util_pct", u64::from(gpu.util_pct));
                j.field_bool("reserved", gpu_reason.is_some());
                field_opt_str(&mut j, "reserve_reason", gpu_reason.as_deref());
                field_opt_str(&mut j, "leased_by", lease.map(|l| l.owner.as_str()));
                j.field_opt_u64(
                    "lease_expires_in_s",
                    lease.map(|l| l.expires_at.saturating_sub(now)),
                );
                j.obj_end();
            }
            j.arr_end();
            j.obj_end();
        }
        j.arr_end();
        j.field_arr_begin("leases");
        for lease in &leases {
            lease.write_json(&mut j);
        }
        j.arr_end();
        j.obj_end();
        j.finish()
    }

    fn pick(&self, req: &Value) -> String {
        let text = |k: &str| req.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
        let given = |k: &str| req.get(k).filter(|v| **v != Value::Null);
        let Some(kind) = text("kind").and_then(Kind::parse) else {
            return error_json("bad_request", "kind must be \"gpu\" or \"cpu\"");
        };
        let vram_gb = match given("vram_gb").map(Value::as_f64) {
            None => 0.0,
            Some(Some(v)) if v >= 0.0 => v,
            Some(_) => return error_json("bad_request", "vram_gb must be a number >= 0"),
        };
        let cores = match given("cores").map(Value::as_u64) {
            None => None,
            Some(Some(n)) if n > 0 => Some(u32::try_from(n).unwrap_or(u32::MAX)),
            Some(_) => return error_json("bad_request", "cores must be a positive integer"),
        };
        let ttl = match given("ttl_secs").map(Value::as_u64) {
            None => DEFAULT_TTL_SECS,
            Some(Some(n)) if n > 0 => n.min(MAX_TTL_SECS),
            Some(_) => return error_json("bad_request", "ttl_secs must be a positive integer"),
        };
        let claim = req.get("claim").and_then(Value::as_bool).unwrap_or(false);
        let owner = text("owner").unwrap_or_default();
        if claim && owner.is_empty() {
            return error_json("owner_required", "a claim needs an owner");
        }
        if claim && !self.claims {
            return error_json("broker_unavailable", "no broker is running, cannot claim");
        }
        let request = Request {
            kind,
            vram_gb,
            cores,
            host: text("host").map(str::to_string),
        };
        let policy = match Policy::load(&self.policy_path) {
            Ok(p) => p,
            Err(e) => return error_json("policy_invalid", &e),
        };
        self.await_remote(request.host.as_deref(), true);
        let hosts = self.hosts();

        // Selection and booking happen under one lock, so two picks never
        // receive the same resource.
        let mut guard = self.leases.lock().unwrap();
        let leases = match &mut *guard {
            Ok(l) => l,
            Err(e) => return error_json("lease_state_invalid", e),
        };
        let (now, now_ms) = unix_now();
        leases.retain(|l| l.expires_at > now);
        let choice = match select(&hosts, &policy, leases, &request) {
            Ok(c) => c,
            Err(skipped) => return no_resource_json(&skipped),
        };
        let mut lease = None;
        if claim {
            let serial = self.serial.fetch_add(1, Ordering::Relaxed);
            let new = Lease {
                lease_id: format!("L{now_ms:x}-{:x}-{serial:x}", std::process::id()),
                owner: owner.to_string(),
                host: choice.host.clone(),
                machine: choice.machine.clone(),
                kind,
                gpu_index: choice.gpu_index,
                cores: choice.assigned_cores,
                vram_gb,
                purpose: text("purpose").unwrap_or_default().to_string(),
                created_at: now,
                expires_at: now + ttl,
            };
            leases.push(new.clone());
            if let Err(e) = save_leases(&self.lease_path, leases) {
                leases.pop();
                return error_json("lease_state_invalid", &e);
            }
            lease = Some(new);
        }
        pick_json(kind, &choice, lease.as_ref())
    }

    fn release(&self, req: &Value) -> String {
        let text = |k: &str| req.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
        let Some(owner) = text("owner") else {
            return error_json("owner_required", "release needs an owner");
        };
        if !self.claims {
            return error_json("broker_unavailable", "no broker is running, cannot release");
        }
        let only = text("lease_id");
        let mut guard = self.leases.lock().unwrap();
        let leases = match &mut *guard {
            Ok(l) => l,
            Err(e) => return error_json("lease_state_invalid", e),
        };
        let now = unix_now().0;
        let mut released = Vec::new();
        let mut kept = Vec::new();
        for lease in leases.iter().filter(|l| l.expires_at > now) {
            if lease.owner == owner && only.is_none_or(|id| id == lease.lease_id) {
                released.push(lease.lease_id.clone());
            } else {
                kept.push(lease.clone());
            }
        }
        if let Err(e) = save_leases(&self.lease_path, &kept) {
            return error_json("lease_state_invalid", &e);
        }
        *leases = kept;
        let mut j = Json::with_capacity(128);
        j.obj_begin();
        j.field_bool("ok", true);
        j.field_u64("released", released.len() as u64);
        j.field_arr_begin("lease_ids");
        for id in &released {
            j.str_val(id);
        }
        j.arr_end();
        j.obj_end();
        j.finish()
    }

    fn policy_set(&self, req: &Value) -> String {
        let text = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or_default();
        let host = text("host");
        if host.is_empty() {
            return error_json("bad_request", "policy_set needs a host");
        }
        if let Some(blocked) = req.get("blocked").and_then(Value::as_bool) {
            return match policy::update(&self.policy_path, |p| {
                p.set_blocked(host, blocked, text("reason"));
            }) {
                Ok(p) => policy_json(&p),
                Err(e) => error_json("policy_invalid", &e),
            };
        }
        let Some(reserved) = req.get("reserved").and_then(Value::as_bool) else {
            return error_json("bad_request", "policy_set needs reserved or blocked: true or false");
        };
        let gpu = match req.get("gpu").filter(|v| **v != Value::Null) {
            None => None,
            Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                Some(n) => Some(n),
                None => return error_json("bad_request", "gpu must be a non-negative integer"),
            },
        };
        let machine = self
            .hosts()
            .into_iter()
            .find(|h| h.host == host)
            .map(|h| h.machine)
            .unwrap_or_default();
        match policy::update(&self.policy_path, |p| {
            p.set(host, &machine, gpu, reserved, text("reason"));
        }) {
            Ok(p) => policy_json(&p),
            Err(e) => error_json("policy_invalid", &e),
        }
    }
}

pub fn policy_json(policy: &Policy) -> String {
    let mut j = Json::with_capacity(1024);
    j.obj_begin();
    j.field_bool("ok", true);
    j.key("policy");
    policy.write_json(&mut j);
    j.obj_end();
    j.finish()
}

fn no_resource_json(skipped: &[Skip]) -> String {
    let mut j = Json::with_capacity(1024);
    j.obj_begin();
    j.field_bool("ok", false);
    j.field_str("error", "no_eligible_resource");
    j.field_str("detail", "every candidate was skipped");
    j.field_arr_begin("skipped");
    for s in skipped {
        j.obj_begin();
        j.field_str("host", &s.host);
        j.field_opt_u64("gpu", s.gpu.map(u64::from));
        j.field_str("reason", &s.reason);
        j.obj_end();
    }
    j.arr_end();
    j.obj_end();
    j.finish()
}

fn pick_json(kind: Kind, choice: &Choice, lease: Option<&Lease>) -> String {
    let device = choice.gpu_index.map(|i| i.to_string());
    let mut j = Json::with_capacity(512);
    j.obj_begin();
    j.field_bool("ok", true);
    j.field_bool("claimed", lease.is_some());
    field_opt_str(&mut j, "lease_id", lease.map(|l| l.lease_id.as_str()));
    j.field_str("host", &choice.host);
    j.field_str("kind", kind.name());
    j.field_opt_u64("gpu_index", choice.gpu_index.map(u64::from));
    field_opt_str(&mut j, "cuda_visible_devices", device.as_deref());
    j.field_u64("usable_cores", u64::from(choice.usable_cores));
    j.field_u64("assigned_cores", u64::from(choice.assigned_cores));
    j.field_opt_u64("expires_at", lease.map(|l| l.expires_at));
    j.field_u64("cache_age_ms", choice.age_ms);
    j.key("env");
    j.obj_begin();
    j.field_str("LICO_COMPUTE_HOST", &choice.host);
    j.field_str("LICO_COMPUTE_CORES", &choice.assigned_cores.to_string());
    if let Some(device) = &device {
        // Make CUDA number devices the way nvidia-smi does.
        j.field_str("CUDA_DEVICE_ORDER", "PCI_BUS_ID");
        j.field_str("CUDA_VISIBLE_DEVICES", device);
    }
    j.obj_end();
    j.obj_end();
    j.finish()
}
