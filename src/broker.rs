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
use crate::procfs::{ProcCollector, StorageMount};
use crate::schedule::{
    active_lease_count, aliases, free_cores, free_mem_mib, load_leases, save_leases, select,
    select_slurm, Choice, GpuState, HostState, Kind, Lease, Request, Skip, SlurmNodeSpec,
    SlurmRecommendation, StorageSpec, Strategy, DEFAULT_TTL_SECS, MAX_TTL_SECS,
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
        std::env::temp_dir().join(format!("ncue-{uid}/cache.sock"))
    }
    #[cfg(windows)]
    {
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local_app).join("ncue").join("cache.sock");
        }
        std::env::temp_dir().join("ncue").join("cache.sock")
    }
    #[cfg(not(any(unix, windows)))]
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

fn storage_specs(mounts: &[StorageMount]) -> Vec<StorageSpec> {
    mounts
        .iter()
        .map(|m| StorageSpec {
            mount: m.mount.clone(),
            fs_type: m.fs_type.clone(),
            total_mib: m.total_kib / 1024,
            avail_mib: m.avail_kib / 1024,
        })
        .collect()
}

fn inferred_role(host: &str, gpu_count: usize, is_slurm: bool, is_jump: bool) -> String {
    if is_slurm {
        "slurm-head".to_string()
    } else if is_jump {
        "jump-node".to_string()
    } else if gpu_count >= 2 {
        "gpu-server".to_string()
    } else if gpu_count == 1 {
        "gpu-node".to_string()
    } else if host == LOCAL_HOST {
        "workstation".to_string()
    } else {
        "cpu-node".to_string()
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
        let gpu_states: Vec<GpuState> = gpus.iter().map(gpu_state).collect();
        let state = HostState {
            host: LOCAL_HOST.to_string(),
            machine: snap.hostname.clone(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            kernel: snap.kernel.clone(),
            cpu_model: snap.cpu_model.clone(),
            role: inferred_role(LOCAL_HOST, gpu_states.len(), false, false),
            reachable: true,
            age_ms: 0,
            cpu_total: cores as u32,
            cpu_busy_pct: snap.cpu_total_pct,
            mem_total_mib: snap.mem.total_kib / 1024,
            mem_avail_mib: snap.mem.available_kib / 1024,
            storage: storage_specs(&snap.storage),
            gpus: gpu_states,
            slurm_nodes: Vec::new(),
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
        temp_c: g.temp_c,
        power_w: g.power_w,
        power_limit_w: g.power_limit_w,
    }
}

fn remote_state(n: &RemoteNodeSnapshot, now_ms: u64, blocked: bool) -> HostState {
    let age_ms = now_ms.saturating_sub(n.updated_ms);
    let available = if n.mem_available_kib > 0 {
        n.mem_available_kib
    } else {
        n.mem_total_kib.saturating_sub(n.mem_used_kib)
    };
    let os = if !n.os.is_empty() {
        n.os.clone()
    } else if n.mem_total_kib > 0 {
        "linux".to_string()
    } else {
        String::new()
    };
    HostState {
        host: n.alias.clone(),
        machine: n.hostname.clone(),
        os,
        arch: n.arch.clone(),
        kernel: n.kernel.clone(),
        cpu_model: n.cpu_model.clone(),
        role: inferred_role(&n.alias, n.gpus.len(), n.slurm.is_some(), n.jump_host.is_some()),
        reachable: !blocked && n.status == "online" && age_ms <= REMOTE_FRESH_MS,
        age_ms,
        // A host never probed has no known size.
        cpu_total: if n.updated_ms == 0 { 0 } else { n.cpu_count },
        cpu_busy_pct: n.cpu_pct,
        mem_total_mib: n.mem_total_kib / 1024,
        mem_avail_mib: available / 1024,
        storage: storage_specs(&n.storage),
        gpus: n.gpus.iter().map(gpu_state).collect(),
        slurm_nodes: n
            .slurm
            .as_ref()
            .map(|sl| {
                sl.nodes
                    .iter()
                    .map(|sn| {
                        let mem_alloc_free = sn.mem_total_mib.saturating_sub(sn.mem_alloc_mib);
                        let mem_free = if sn.mem_free_mib > 0 {
                            sn.mem_free_mib.min(mem_alloc_free)
                        } else {
                            mem_alloc_free
                        };
                        SlurmNodeSpec {
                            name: sn.name.clone(),
                            partitions: sn.partitions.clone(),
                            state: sn.state.clone(),
                            cpu_total: sn.cpu_total,
                            cpu_free: sn.cpu_total.saturating_sub(sn.cpu_alloc),
                            mem_total_mib: sn.mem_total_mib,
                            mem_free_mib: mem_free,
                            gpu_total: sn.gpu_total,
                            gpu_free: sn.gpu_total.saturating_sub(sn.gpu_used),
                            gres: sn.gres.clone(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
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

        let mut j = Json::with_capacity(12 * 1024);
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
            let role = host.effective_role(&policy, &hosts);
            let mem_free = free_mem_mib(host, &leases);
            let lease_count = active_lease_count(host, &leases);
            j.obj_begin();
            j.field_str("host", &host.host);
            j.field_str("machine", &host.machine);
            j.field_str("os", &host.os);
            j.field_str("arch", &host.arch);
            j.field_str("kernel", &host.kernel);
            j.field_str("role", role);
            j.field_str("cpu_model", &host.cpu_model);
            j.field_bool("reachable", host.reachable);
            j.field_u64("age_ms", host.age_ms);
            j.field_bool("reserved", host_reason.is_some());
            field_opt_str(&mut j, "reserve_reason", host_reason.as_deref());
            field_opt_str(&mut j, "skip_reason", host.unschedulable);
            j.field_u64("cpu_total", u64::from(host.cpu_total));
            j.field_u64("cpu_usable", u64::from(policy.usable_cores(host.cpu_total)));
            j.field_u64("cpu_free", u64::from(free_cores(host, &policy, &leases)));
            j.field_f64("cpu_busy_pct", host.cpu_busy_pct);
            j.field_u64("mem_total_mib", host.mem_total_mib);
            j.field_u64("mem_avail_mib", host.mem_avail_mib);
            j.field_u64("mem_free_mib", mem_free);
            j.field_u64("active_leases", u64::from(lease_count));
            j.field_arr_begin("storage");
            for s in &host.storage {
                j.obj_begin();
                j.field_str("mount", &s.mount);
                j.field_str("fs_type", &s.fs_type);
                j.field_u64("total_mib", s.total_mib);
                j.field_u64("avail_mib", s.avail_mib);
                j.obj_end();
            }
            j.arr_end();
            j.field_arr_begin("gpus");
            for gpu in &host.gpus {
                let gpu_reason = reason(Some(gpu.index)).or_else(|| host_reason.clone());
                let machine = host.machine_key();
                let lease = leases
                    .iter()
                    .find(|l| l.on_machine(machine) && l.gpu_index == Some(gpu.index));
                j.obj_begin();
                j.field_u64("index", u64::from(gpu.index));
                j.field_str("name", &gpu.name);
                j.field_u64("vram_total_mib", gpu.vram_total_mib);
                j.field_u64("vram_free_mib", gpu.vram_free_mib);
                j.field_u64("util_pct", u64::from(gpu.util_pct));
                j.field_u64("temp_c", u64::from(gpu.temp_c));
                j.field_f64("power_w", gpu.power_w);
                j.field_f64("power_limit_w", gpu.power_limit_w);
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
            if !host.slurm_nodes.is_empty() {
                j.field_arr_begin("slurm_nodes");
                for sn in &host.slurm_nodes {
                    let scoped = format!("{}/{}", host.host, sn.name);
                    let sn_reason = match &loaded {
                        Ok(p) => p
                            .find(&[scoped.as_str(), sn.name.as_str()], &sn.name, None)
                            .map(|r| r.reason.clone())
                            .or_else(|| host_reason.clone()),
                        Err(_) => Some("policy_invalid".to_string()),
                    };
                    j.obj_begin();
                    j.field_str("name", &sn.name);
                    j.field_str("partitions", &sn.partitions);
                    j.field_str("state", &sn.state);
                    j.field_u64("cpu_free", u64::from(sn.cpu_free));
                    j.field_u64("cpu_total", u64::from(sn.cpu_total));
                    j.field_u64("mem_free_mib", sn.mem_free_mib);
                    j.field_u64("mem_total_mib", sn.mem_total_mib);
                    j.field_u64("gpu_free", u64::from(sn.gpu_free));
                    j.field_u64("gpu_total", u64::from(sn.gpu_total));
                    j.field_str("gres", &sn.gres);
                    j.field_bool("reserved", sn_reason.is_some());
                    field_opt_str(&mut j, "reserve_reason", sn_reason.as_deref());
                    j.obj_end();
                }
                j.arr_end();
            }
            j.obj_end();
        }
        j.arr_end();
        j.field_arr_begin("leases");
        for lease in &leases {
            lease.write_json(&mut j);
        }
        j.arr_end();
        write_recommendations(&mut j, &hosts, &loaded, &leases);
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
        let ram_gb = match given("ram_gb").map(Value::as_f64) {
            None => 0.0,
            Some(Some(v)) if v >= 0.0 => v,
            Some(_) => return error_json("bad_request", "ram_gb must be a number >= 0"),
        };
        let storage_gb = match given("storage_gb").map(Value::as_f64) {
            None => 0.0,
            Some(Some(v)) if v >= 0.0 => v,
            Some(_) => return error_json("bad_request", "storage_gb must be a number >= 0"),
        };
        let cores = match given("cores").map(Value::as_u64) {
            None => None,
            Some(Some(n)) if n > 0 => Some(u32::try_from(n).unwrap_or(u32::MAX)),
            Some(_) => return error_json("bad_request", "cores must be a positive integer"),
        };
        let strategy = match given("strategy") {
            None => Strategy::Spread,
            Some(v) => match v.as_str().and_then(Strategy::parse) {
                Some(s) => s,
                None => {
                    return error_json(
                        "bad_request",
                        "strategy must be \"spread\", \"pack\" or \"best-fit\"",
                    )
                }
            },
        };
        let ttl = match given("ttl_secs").map(Value::as_u64) {
            None => DEFAULT_TTL_SECS,
            Some(Some(n)) if n > 0 => n.min(MAX_TTL_SECS),
            Some(_) => return error_json("bad_request", "ttl_secs must be a positive integer"),
        };
        let claim = req.get("claim").and_then(Value::as_bool).unwrap_or(false);
        let allow_slurm = req
            .get("allow_slurm")
            .and_then(Value::as_bool)
            .unwrap_or(false);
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
            ram_gb,
            storage_gb,
            cores,
            host: text("host").map(str::to_string),
            role: text("role").map(str::to_string),
            gpu_model: text("gpu_model").map(str::to_string),
            strategy,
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
            Err(skipped) => {
                if allow_slurm {
                    let min_ram_mib = if ram_gb > 0.0 {
                        (ram_gb * 1024.0).ceil() as u64
                    } else {
                        0
                    };
                    if let Some(rec) = select_slurm(
                        &hosts,
                        &policy,
                        kind,
                        cores.unwrap_or(1),
                        min_ram_mib,
                        request.host.as_deref(),
                    ) {
                        return slurm_pick_json(kind, ram_gb, &rec);
                    }
                }
                return no_resource_json(&skipped);
            }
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
                ram_gb,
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
        pick_json(kind, ram_gb, &choice, lease.as_ref())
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
        if req.get("role").is_some() || req.get("clear_role").and_then(Value::as_bool) == Some(true)
        {
            let role = if req.get("clear_role").and_then(Value::as_bool) == Some(true) {
                ""
            } else {
                match req.get("role").and_then(Value::as_str) {
                    Some(r) => r,
                    None => return error_json("bad_request", "role must be a string"),
                }
            };
            let machine = self
                .hosts()
                .into_iter()
                .find(|h| h.host == host)
                .map(|h| h.machine)
                .unwrap_or_default();
            return match policy::update(&self.policy_path, |p| {
                p.set_role(host, &machine, role);
            }) {
                Ok(p) => policy_json(&p),
                Err(e) => error_json("policy_invalid", &e),
            };
        }
        let Some(reserved) = req.get("reserved").and_then(Value::as_bool) else {
            return error_json(
                "bad_request",
                "policy_set needs reserved, blocked or role",
            );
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

fn write_slurm_rec(j: &mut Json, rec: &SlurmRecommendation) {
    j.obj_begin();
    j.field_str("head", &rec.head);
    j.field_str("node", &rec.node);
    j.field_str("partition", &rec.partition);
    j.field_str("state", &rec.state);
    j.field_u64("cpu_free", u64::from(rec.cpu_free));
    j.field_u64("cpu_total", u64::from(rec.cpu_total));
    j.field_u64("mem_free_mib", rec.mem_free_mib);
    j.field_u64("mem_total_mib", rec.mem_total_mib);
    j.field_u64("gpu_free", u64::from(rec.gpu_free));
    j.field_u64("gpu_total", u64::from(rec.gpu_total));
    j.field_str("gres", &rec.gres);
    j.field_u64("load_bps", u64::from(rec.load_bps));
    j.field_str("submit_hint", &rec.submit_hint);
    j.obj_end();
}

fn write_recommendations(
    j: &mut Json,
    hosts: &[HostState],
    loaded_policy: &Result<Policy, String>,
    leases: &[Lease],
) {
    j.field_obj_begin("recommendations");
    let Ok(policy) = loaded_policy else {
        j.key("gpu");
        j.null_val();
        j.key("cpu");
        j.null_val();
        j.key("slurm_cpu");
        j.null_val();
        j.key("slurm_gpu");
        j.null_val();
        j.obj_end();
        return;
    };
    let base = |kind: Kind| Request {
        kind,
        vram_gb: 0.0,
        ram_gb: 0.0,
        storage_gb: 0.0,
        cores: Some(1),
        host: None,
        role: None,
        gpu_model: None,
        strategy: Strategy::Spread,
    };
    j.key("gpu");
    if let Ok(c) = select(hosts, policy, leases, &base(Kind::Gpu)) {
        j.obj_begin();
        j.field_str("host", &c.host);
        j.field_opt_u64("gpu_index", c.gpu_index.map(u64::from));
        field_opt_str(j, "gpu_name", c.gpu_name.as_deref());
        j.field_opt_u64("vram_free_mib", c.gpu_vram_free_mib);
        j.field_u64("cpu_free", u64::from(c.free_cores_before));
        j.field_u64("mem_free_mib", c.mem_free_mib);
        j.field_u64("load_bps", u64::from(c.load_bps));
        j.field_u64("eligible_candidates", u64::from(c.eligible_candidates));
        j.obj_end();
    } else {
        j.null_val();
    }
    j.key("cpu");
    if let Ok(c) = select(hosts, policy, leases, &base(Kind::Cpu)) {
        j.obj_begin();
        j.field_str("host", &c.host);
        j.field_u64("cpu_free", u64::from(c.free_cores_before));
        j.field_u64("mem_free_mib", c.mem_free_mib);
        j.field_u64("load_bps", u64::from(c.load_bps));
        j.field_u64("eligible_candidates", u64::from(c.eligible_candidates));
        j.obj_end();
    } else {
        j.null_val();
    }
    j.key("slurm_cpu");
    if let Some(rec) = select_slurm(hosts, policy, Kind::Cpu, 1, 0, None) {
        write_slurm_rec(j, &rec);
    } else {
        j.null_val();
    }
    j.key("slurm_gpu");
    if let Some(rec) = select_slurm(hosts, policy, Kind::Gpu, 1, 0, None) {
        write_slurm_rec(j, &rec);
    } else {
        j.null_val();
    }
    j.obj_end();
}

fn slurm_pick_json(kind: Kind, ram_gb: f64, rec: &SlurmRecommendation) -> String {
    let scoped = format!("{}/{}", rec.head, rec.node);
    let mut j = Json::with_capacity(512);
    j.obj_begin();
    j.field_bool("ok", true);
    j.field_bool("claimed", false);
    j.field_bool("slurm", true);
    j.key("lease_id");
    j.null_val();
    j.field_str("host", &scoped);
    j.field_str("slurm_head", &rec.head);
    j.field_str("slurm_node", &rec.node);
    j.field_str("slurm_partition", &rec.partition);
    j.field_str("kind", kind.name());
    j.field_str("submit_hint", &rec.submit_hint);
    j.field_f64("ram_gb", ram_gb);
    j.field_obj_begin("score");
    j.field_u64("load_bps", u64::from(rec.load_bps));
    j.obj_end();
    j.key("slurm_spec");
    write_slurm_rec(&mut j, rec);
    j.field_obj_begin("env");
    j.field_str("LICO_COMPUTE_HOST", &scoped);
    j.field_str("LICO_SLURM_HEAD", &rec.head);
    j.field_str("LICO_SLURM_PARTITION", &rec.partition);
    j.field_str("LICO_SLURM_NODELIST", &rec.node);
    j.obj_end();
    j.obj_end();
    j.finish()
}

fn pick_json(kind: Kind, ram_gb: f64, choice: &Choice, lease: Option<&Lease>) -> String {
    let device = choice.gpu_index.map(|i| i.to_string());
    let mut j = Json::with_capacity(1024);
    j.obj_begin();
    j.field_bool("ok", true);
    j.field_bool("claimed", lease.is_some());
    field_opt_str(&mut j, "lease_id", lease.map(|l| l.lease_id.as_str()));
    j.field_str("host", &choice.host);
    j.field_str("kind", kind.name());
    j.field_str("strategy", choice.strategy.name());
    j.field_opt_u64("gpu_index", choice.gpu_index.map(u64::from));
    field_opt_str(&mut j, "cuda_visible_devices", device.as_deref());
    j.field_u64("usable_cores", u64::from(choice.usable_cores));
    j.field_u64("assigned_cores", u64::from(choice.assigned_cores));
    j.field_f64("ram_gb", ram_gb);
    j.field_opt_u64("expires_at", lease.map(|l| l.expires_at));
    j.field_u64("cache_age_ms", choice.age_ms);
    j.field_obj_begin("score");
    j.field_u64("load_bps", u64::from(choice.load_bps));
    j.field_u64("active_leases", u64::from(choice.active_leases));
    j.field_u64("eligible_candidates", u64::from(choice.eligible_candidates));
    j.obj_end();
    j.field_obj_begin("hw_spec");
    j.field_str("host", &choice.host);
    j.field_str("machine", &choice.machine);
    j.field_str("os", &choice.os);
    j.field_str("arch", &choice.arch);
    j.field_str("role", &choice.role);
    j.field_str("cpu_model", &choice.cpu_model);
    j.field_u64("cpu_total", u64::from(choice.cpu_total));
    j.field_u64("cpu_usable", u64::from(choice.usable_cores));
    j.field_u64("cpu_free", u64::from(choice.free_cores_before));
    j.field_u64("mem_total_mib", choice.mem_total_mib);
    j.field_u64("mem_avail_mib", choice.mem_avail_mib);
    j.field_u64("mem_free_mib", choice.mem_free_mib);
    j.field_u64("storage_avail_mib", choice.storage_avail_mib);
    j.key("gpu");
    if let Some(idx) = choice.gpu_index {
        j.obj_begin();
        j.field_u64("index", u64::from(idx));
        j.field_str("name", choice.gpu_name.as_deref().unwrap_or_default());
        j.field_u64("vram_total_mib", choice.gpu_vram_total_mib.unwrap_or(0));
        j.field_u64("vram_free_mib", choice.gpu_vram_free_mib.unwrap_or(0));
        j.field_u64("util_pct", u64::from(choice.gpu_util_pct.unwrap_or(0)));
        j.obj_end();
    } else {
        j.null_val();
    }
    j.obj_end();
    j.key("env");
    j.obj_begin();
    j.field_str("LICO_COMPUTE_HOST", &choice.host);
    j.field_str("LICO_COMPUTE_CORES", &choice.assigned_cores.to_string());
    if ram_gb > 0.0 {
        let rounded = (ram_gb * 10.0).round() / 10.0;
        j.field_str("LICO_COMPUTE_RAM_GB", &format!("{rounded:.1}"));
    }
    if let Some(device) = &device {
        // Make CUDA number devices the way nvidia-smi does.
        j.field_str("CUDA_DEVICE_ORDER", "PCI_BUS_ID");
        j.field_str("CUDA_VISIBLE_DEVICES", device);
    }
    j.obj_end();
    j.obj_end();
    j.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::Strategy;

    #[test]
    fn pick_json_emits_hw_spec_score_and_env() {
        let choice = Choice {
            host: "gpu-box".to_string(),
            machine: "gpu-box.lan".to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            role: "gpu-server".to_string(),
            cpu_model: "AMD EPYC 7543".to_string(),
            cpu_total: 64,
            gpu_index: Some(2),
            gpu_name: Some("NVIDIA RTX 3090".to_string()),
            gpu_vram_total_mib: Some(24_576),
            gpu_vram_free_mib: Some(22_000),
            gpu_util_pct: Some(5),
            usable_cores: 63,
            free_cores_before: 55,
            assigned_cores: 8,
            mem_total_mib: 262_144,
            mem_avail_mib: 200_000,
            mem_free_mib: 184_000,
            storage_avail_mib: 500_000,
            active_leases: 1,
            load_bps: 1250,
            eligible_candidates: 6,
            strategy: Strategy::Spread,
            age_ms: 42,
        };
        let lease = Lease {
            lease_id: "L-demo".to_string(),
            owner: "agent-1".to_string(),
            host: "gpu-box".to_string(),
            machine: "gpu-box.lan".to_string(),
            kind: Kind::Gpu,
            gpu_index: Some(2),
            cores: 8,
            vram_gb: 12.0,
            ram_gb: 16.0,
            purpose: "train".to_string(),
            created_at: 1000,
            expires_at: 2800,
        };
        let raw = pick_json(Kind::Gpu, 16.0, &choice, Some(&lease));
        let v = parse(&raw).expect("valid JSON");
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(v.get("strategy").and_then(Value::as_str), Some("spread"));
        assert_eq!(v.get("ram_gb").and_then(Value::as_f64), Some(16.0));
        let score = v.get("score").expect("score");
        assert_eq!(score.get("load_bps").and_then(Value::as_u64), Some(1250));
        assert_eq!(score.get("eligible_candidates").and_then(Value::as_u64), Some(6));
        let spec = v.get("hw_spec").expect("hw_spec");
        assert_eq!(spec.get("role").and_then(Value::as_str), Some("gpu-server"));
        assert_eq!(spec.get("os").and_then(Value::as_str), Some("linux"));
        assert_eq!(spec.get("arch").and_then(Value::as_str), Some("x86_64"));
        assert_eq!(spec.get("mem_free_mib").and_then(Value::as_u64), Some(184_000));
        let gpu = spec.get("gpu").expect("gpu");
        assert_eq!(gpu.get("name").and_then(Value::as_str), Some("NVIDIA RTX 3090"));
        assert_eq!(gpu.get("vram_free_mib").and_then(Value::as_u64), Some(22_000));
        let env = v.get("env").expect("env");
        assert_eq!(
            env.get("LICO_COMPUTE_RAM_GB").and_then(Value::as_str),
            Some("16.0")
        );
        assert_eq!(
            env.get("CUDA_VISIBLE_DEVICES").and_then(Value::as_str),
            Some("2")
        );
    }
}
