use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::ffi::{c_char, CString};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use crate::gpu::GpuPidUsage;
use crate::json::Json;

#[cfg(windows)]
pub use crate::win_proc::{
    load_uid_map, lookup_pid_meta, resolve_real_home, self_rss_kib, ProcCollector,
};

#[cfg(unix)]
#[repr(C)]
#[derive(Default)]
struct StatVfs {
    f_bsize: usize,
    f_frsize: usize,
    f_blocks: usize,
    f_bfree: usize,
    f_bavail: usize,
    f_files: usize,
    f_ffree: usize,
    f_favail: usize,
    f_fsid: usize,
    #[cfg(target_pointer_width = "32")]
    __f_unused: i32,
    f_flag: usize,
    f_namemax: usize,
    f_type: u32,
    __f_spare: [i32; 5],
}

#[cfg(unix)]
extern "C" {
    fn sysconf(name: i32) -> i64;
    fn getuid() -> u32;
    fn statvfs(path: *const c_char, buf: *mut StatVfs) -> i32;
}

#[cfg(unix)]
const STORAGE_REFRESH_SECS: u64 = 10;
#[cfg(unix)]
const PSS_REFRESH_SECS: u64 = 6;
#[cfg(unix)]
const PSS_DENIED_TTL_SECS: u64 = 30;
#[cfg(unix)]
const PSS_INITIAL_BUDGET_MS: u64 = 1000;
#[cfg(unix)]
const PSS_STEADY_BUDGET_MS: u64 = 35;

#[cfg(unix)]
struct ProcScanResult {
    procs: Vec<ProcessInfo>,
    ticks: HashMap<u32, u64>,
    starttimes: HashMap<u32, u64>,
    proc_total: u32,
    proc_running: u32,
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct PssCacheEntry {
    starttime: u64,
    rss_kib: u64,
    pss_kib: u64,
    sampled_at: Instant,
}

#[cfg(unix)]
const SC_CLK_TCK: i32 = 2;
#[cfg(unix)]
const SC_PAGESIZE: i32 = 30;

#[cfg(unix)]
#[derive(Clone, Copy, Default)]
struct CpuTimes {
    active: u64,
    total: u64,
}

#[derive(Clone, Debug)]
pub struct MemInfo {
    pub total_kib: u64,
    pub used_kib: u64,
    pub available_kib: u64,
    pub cached_kib: u64,
    pub buffers_kib: u64,
    pub swap_total_kib: u64,
    pub swap_used_kib: u64,
}

#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub comm: String,
    pub cmdline: String,
    pub cwd: String,
    pub state: char,
    pub threads: u32,
    pub rss_kib: u64,
    pub pss_kib: Option<u64>,
    pub swap_kib: u64,
    pub mem_pct: f64,
    pub cpu_pct: f64,
    pub gpu_mem_mib: u64,
    pub gpu_kind: String,
    pub gpu_devs: String,
}

impl ProcessInfo {
    /// Physical memory footprint: Linux kernel PSS (deduplicated shared pages) when available,
    /// falling back safely to VmRSS.
    #[inline]
    pub fn host_mem_kib(&self) -> u64 {
        self.pss_kib.unwrap_or(self.rss_kib)
    }
}

#[derive(Clone, Debug)]
pub struct CommandGroup {
    pub name: String,
    pub count: u32,
    pub rss_kib: u64,
    pub pss_kib: Option<u64>,
    pub swap_kib: u64,
    pub mem_pct: f64,
    pub cpu_pct: f64,
    pub gpu_mem_mib: u64,
    pub gpu_kind: String,
    pub gpu_devs: String,
    pub top_pid: u32,
    pub sample_cmd: String,
    pub sample_cwd: String,
}

impl CommandGroup {
    /// Deduplicated group host memory (sum of PSS where available, else sum of VmRSS).
    #[inline]
    pub fn host_mem_kib(&self) -> u64 {
        self.pss_kib.unwrap_or(self.rss_kib)
    }
}

#[derive(Clone, Debug)]
pub struct StorageMount {
    pub mount: String,
    pub source: String,
    pub fs_type: String,
    pub total_kib: u64,
    pub used_kib: u64,
    pub avail_kib: u64,
    pub used_pct: f32,
}

impl StorageMount {
    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("mount", &self.mount);
        j.field_str("source", &self.source);
        j.field_str("fs_type", &self.fs_type);
        j.field_u64("total_kib", self.total_kib);
        j.field_u64("used_kib", self.used_kib);
        j.field_u64("avail_kib", self.avail_kib);
        j.field_f64("used_pct", self.used_pct as f64);
        j.obj_end();
    }
}

pub fn clean_cpu_model(raw: &str) -> String {
    let cleaned = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .replace(" CPU @", " @")
        .replace(" Processor", "");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(unix)]
fn read_linux_cpu_model() -> String {
    let Ok(raw) = fs::read_to_string("/proc/cpuinfo") else {
        return String::new();
    };
    let mut fallback = String::new();
    for line in raw.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        if key.eq_ignore_ascii_case("model name") {
            let m = clean_cpu_model(v);
            if !m.is_empty() {
                return m;
            }
        } else if fallback.is_empty() && key.eq_ignore_ascii_case("hardware") {
            fallback = clean_cpu_model(v);
        }
    }
    fallback
}

#[derive(Clone, Debug)]
pub struct LocalSnapshot {
    pub hostname: String,
    pub kernel: String,
    pub cpu_model: String,
    pub uptime_sec: u64,
    pub load_1: f64,
    pub load_5: f64,
    pub load_15: f64,
    pub cpu_total_pct: f64,
    pub cpu_cores_pct: Vec<f64>,
    pub mem: MemInfo,
    pub proc_total: u32,
    pub proc_running: u32,
    pub command_groups: Vec<CommandGroup>,
    pub processes: Vec<ProcessInfo>,
    pub storage: Vec<StorageMount>,
}

impl LocalSnapshot {
    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("hostname", &self.hostname);
        j.field_str("kernel", &self.kernel);
        j.field_str("cpu_model", &self.cpu_model);
        j.field_u64("uptime_sec", self.uptime_sec);
        j.field_f64_2("load_1", self.load_1);
        j.field_f64_2("load_5", self.load_5);
        j.field_f64_2("load_15", self.load_15);
        j.field_f64("cpu_total_pct", self.cpu_total_pct);

        j.field_arr_begin("cpu_cores_pct");
        for &c in &self.cpu_cores_pct {
            j.f64_val(c);
        }
        j.arr_end();

        j.field_obj_begin("mem");
        j.field_u64("total_kib", self.mem.total_kib);
        j.field_u64("used_kib", self.mem.used_kib);
        j.field_u64("available_kib", self.mem.available_kib);
        j.field_u64("cached_kib", self.mem.cached_kib);
        j.field_u64("buffers_kib", self.mem.buffers_kib);
        j.field_u64("swap_total_kib", self.mem.swap_total_kib);
        j.field_u64("swap_used_kib", self.mem.swap_used_kib);
        j.obj_end();

        j.field_u64("proc_total", self.proc_total as u64);
        j.field_u64("proc_running", self.proc_running as u64);

        j.field_arr_begin("command_groups");
        for g in &self.command_groups {
            j.obj_begin();
            j.field_str("name", &g.name);
            j.field_u64("count", g.count as u64);
            j.field_u64("rss_kib", g.rss_kib);
            j.field_opt_u64("pss_kib", g.pss_kib);
            j.field_u64("swap_kib", g.swap_kib);
            j.field_f64("mem_pct", g.mem_pct);
            j.field_f64("cpu_pct", g.cpu_pct);
            j.field_u64("gpu_mem_mib", g.gpu_mem_mib);
            j.field_str("gpu_kind", &g.gpu_kind);
            j.field_str("gpu_devs", &g.gpu_devs);
            j.field_u64("top_pid", g.top_pid as u64);
            j.field_str("sample_cmd", &g.sample_cmd);
            j.field_str("sample_cwd", &g.sample_cwd);
            j.obj_end();
        }
        j.arr_end();

        j.field_arr_begin("processes");
        for p in &self.processes {
            j.obj_begin();
            j.field_u64("pid", p.pid as u64);
            j.field_u64("ppid", p.ppid as u64);
            j.field_str("user", &p.user);
            j.field_str("comm", &p.comm);
            j.field_str("cmdline", &p.cmdline);
            j.field_str("cwd", &p.cwd);
            let mut st = [0u8; 4];
            j.field_str("state", p.state.encode_utf8(&mut st));
            j.field_u64("threads", p.threads as u64);
            j.field_u64("rss_kib", p.rss_kib);
            j.field_opt_u64("pss_kib", p.pss_kib);
            j.field_u64("swap_kib", p.swap_kib);
            j.field_f64("mem_pct", p.mem_pct);
            j.field_f64("cpu_pct", p.cpu_pct);
            j.field_u64("gpu_mem_mib", p.gpu_mem_mib);
            j.field_str("gpu_kind", &p.gpu_kind);
            j.field_str("gpu_devs", &p.gpu_devs);
            j.obj_end();
        }
        j.arr_end();

        j.field_arr_begin("storage");
        for m in &self.storage {
            m.write_json(j);
        }
        j.arr_end();

        j.obj_end();
    }
}

#[cfg(unix)]
pub struct ProcCollector {
    hostname: String,
    kernel: String,
    cpu_model: String,
    clk_tck: f64,
    page_kib: u64,
    uid_map: HashMap<u32, String>,
    prev_total_cpu: Option<CpuTimes>,
    prev_core_cpu: Vec<CpuTimes>,
    prev_proc_ticks: HashMap<u32, u64>,
    prev_instant: Option<Instant>,
    cached_storage: Vec<StorageMount>,
    storage_refreshed_at: Option<Instant>,
    pss_cache: HashMap<u32, PssCacheEntry>,
    pss_denied: HashMap<u32, (u64, Instant)>,
    pss_primed: bool,
    pss_deferred: bool,
}

#[cfg(unix)]
impl ProcCollector {
    pub fn new() -> Self {
        let clk_tck = unsafe { sysconf(SC_CLK_TCK) };
        let clk_tck = if clk_tck > 0 { clk_tck as f64 } else { 100.0 };
        let page_bytes = unsafe { sysconf(SC_PAGESIZE) };
        let page_kib = if page_bytes >= 1024 {
            (page_bytes as u64) / 1024
        } else {
            4
        };

        let hostname = fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| fs::read_to_string("/etc/hostname"))
            .unwrap_or_else(|_| "localhost".to_string())
            .trim()
            .to_string();
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .to_string();
        let cpu_model = read_linux_cpu_model();

        Self {
            hostname,
            kernel,
            cpu_model,
            clk_tck,
            page_kib,
            uid_map: load_uid_map(),
            prev_total_cpu: None,
            prev_core_cpu: Vec::new(),
            prev_proc_ticks: HashMap::with_capacity(512),
            prev_instant: None,
            cached_storage: Vec::new(),
            storage_refreshed_at: None,
            pss_cache: HashMap::with_capacity(256),
            pss_denied: HashMap::with_capacity(64),
            pss_primed: false,
            pss_deferred: false,
        }
    }

    /// Gives the next sample only the per-tick PSS budget and leaves the large
    /// initial pass to the one after, for callers that repaint.
    pub fn defer_initial_pss(&mut self) {
        self.pss_deferred = true;
    }

    /// Switches PSS enrichment to progressive per-tick budgeting (`PSS_STEADY_BUDGET_MS`)
    /// so interactive frontends never stall a second frame with a 1-second CPU spike.
    pub fn set_progressive_pss(&mut self) {
        self.pss_primed = true;
        self.pss_deferred = false;
    }

    /// Collects a non-blocking initial snapshot in a single `/proc` pass while priming
    /// CPU tick baselines for the follow-up sample. Skips PSS, `cwd` readlinks, and
    /// `statvfs` storage probes so the first frame paints in a few milliseconds.
    pub fn sample_fast_initial(&mut self) -> LocalSnapshot {
        let now = Instant::now();
        let (curr_total, curr_cores) = read_proc_stat();
        let cpu_cores_pct = vec![0.0; curr_cores.len()];
        self.prev_total_cpu = Some(curr_total);
        self.prev_core_cpu = curr_cores;
        self.prev_instant = Some(now);
        self.set_progressive_pss();

        let mem = read_meminfo();
        let uptime_sec = read_uptime();
        let (load_1, load_5, load_15) = read_loadavg();

        let mut new_ticks = HashMap::with_capacity(512);
        let mut proc_total: u32 = 0;
        let mut proc_running: u32 = 0;
        let mut raw_procs: Vec<(u32, ParsedStat, u64)> = Vec::with_capacity(384);

        if let Ok(entries) = fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let fname = entry.file_name();
                let Some(s) = fname.to_str() else { continue };
                let Ok(pid) = s.parse::<u32>() else { continue };
                let Ok(stat_raw) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
                    continue;
                };
                let Some(parsed) = parse_proc_stat(&stat_raw) else {
                    continue;
                };
                proc_total += 1;
                if parsed.state == 'R' {
                    proc_running += 1;
                }
                let total_ticks = parsed.utime.saturating_add(parsed.stime);
                new_ticks.insert(pid, total_ticks);
                let rss_kib = parsed.rss_pages.saturating_mul(self.page_kib);
                if rss_kib > 0 {
                    raw_procs.push((pid, parsed, rss_kib));
                }
            }
        }
        self.prev_proc_ticks = new_ticks;

        // Enrich cmdline/uid only for the heaviest processes so frame 1 stays < 5 ms.
        raw_procs.sort_unstable_by_key(|b| std::cmp::Reverse(b.2));
        const FAST_DETAIL_LIMIT: usize = 64;
        let mut all_procs = Vec::with_capacity(raw_procs.len());
        for (idx, (pid, parsed, rss_kib)) in raw_procs.into_iter().enumerate() {
            let (user, swap_kib, cmdline) = if idx < FAST_DETAIL_LIMIT {
                let (uid, swap_kib) = read_status_uid_swap(pid);
                let user = self
                    .uid_map
                    .get(&uid)
                    .cloned()
                    .unwrap_or_else(|| uid.to_string());
                let cmdline = read_cmdline(pid, &parsed.comm);
                (user, swap_kib, cmdline)
            } else {
                (String::new(), 0, parsed.comm.clone())
            };
            let mem_pct = if mem.total_kib > 0 {
                (rss_kib as f64 / mem.total_kib as f64) * 100.0
            } else {
                0.0
            };
            all_procs.push(ProcessInfo {
                pid,
                ppid: parsed.ppid,
                user,
                comm: parsed.comm,
                cmdline,
                cwd: String::new(),
                state: parsed.state,
                threads: parsed.threads,
                rss_kib,
                pss_kib: None,
                swap_kib,
                mem_pct,
                cpu_pct: 0.0,
                gpu_mem_mib: 0,
                gpu_kind: String::new(),
                gpu_devs: String::new(),
            });
        }

        let command_groups = build_command_groups(&all_procs, mem.total_kib, 20);
        let processes = select_top_processes(&mut all_procs, 180);

        LocalSnapshot {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            cpu_model: self.cpu_model.clone(),
            uptime_sec,
            load_1,
            load_5,
            load_15,
            cpu_total_pct: 0.0,
            cpu_cores_pct,
            mem,
            proc_total,
            proc_running,
            command_groups,
            processes,
            storage: Vec::new(),
        }
    }

    pub fn prime(&mut self) {
        let (tot, cores) = read_proc_stat();
        self.prev_total_cpu = Some(tot);
        self.prev_core_cpu = cores;
        self.prev_proc_ticks = read_all_proc_ticks();
        self.prev_instant = Some(Instant::now());
    }

    pub fn sample(&mut self, gpu_pid_usage: &HashMap<u32, GpuPidUsage>) -> LocalSnapshot {
        let now = Instant::now();
        let elapsed_sec = self
            .prev_instant
            .map(|prev| now.duration_since(prev).as_secs_f64().max(0.05))
            .unwrap_or(1.0);

        let (curr_total, curr_cores) = read_proc_stat();
        let cpu_total_pct = self
            .prev_total_cpu
            .map(|prev| cpu_delta_pct(prev, curr_total))
            .unwrap_or(0.0);

        let mut cpu_cores_pct = Vec::with_capacity(curr_cores.len());
        for (idx, &cur) in curr_cores.iter().enumerate() {
            let pct = self
                .prev_core_cpu
                .get(idx)
                .map(|&prev| cpu_delta_pct(prev, cur))
                .unwrap_or(0.0);
            cpu_cores_pct.push(pct);
        }

        self.prev_total_cpu = Some(curr_total);
        self.prev_core_cpu = curr_cores;

        let mem = read_meminfo();
        let uptime_sec = read_uptime();
        let (load_1, load_5, load_15) = read_loadavg();

        let ProcScanResult {
            procs: mut all_procs,
            ticks: new_ticks,
            starttimes,
            proc_total,
            proc_running,
        } = self.scan_processes(elapsed_sec, mem.total_kib, gpu_pid_usage);
        self.prev_proc_ticks = new_ticks;
        self.prev_instant = Some(now);

        self.enrich_linux_pss(&mut all_procs, &starttimes, mem.total_kib, now);

        let command_groups = build_command_groups(&all_procs, mem.total_kib, 20);
        let processes = select_top_processes(&mut all_procs, 180);

        let need_storage = self
            .storage_refreshed_at
            .is_none_or(|t| now.duration_since(t).as_secs() >= STORAGE_REFRESH_SECS);
        if need_storage {
            self.cached_storage = read_linux_storage_mounts();
            self.storage_refreshed_at = Some(now);
        }

        LocalSnapshot {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            cpu_model: self.cpu_model.clone(),
            uptime_sec,
            load_1,
            load_5,
            load_15,
            cpu_total_pct,
            cpu_cores_pct,
            mem,
            proc_total,
            proc_running,
            command_groups,
            processes,
            storage: self.cached_storage.clone(),
        }
    }

    fn scan_processes(
        &self,
        elapsed_sec: f64,
        mem_total_kib: u64,
        gpu_pid_usage: &HashMap<u32, GpuPidUsage>,
    ) -> ProcScanResult {
        let mut procs = Vec::with_capacity(384);
        let mut new_ticks = HashMap::with_capacity(512);
        let mut starttimes = HashMap::with_capacity(512);
        let mut proc_total: u32 = 0;
        let mut proc_running: u32 = 0;

        let Ok(entries) = fs::read_dir("/proc") else {
            return ProcScanResult {
                procs,
                ticks: new_ticks,
                starttimes,
                proc_total: 0,
                proc_running: 0,
            };
        };

        let denom_ticks = elapsed_sec * self.clk_tck;
        let max_cpu = (self.prev_core_cpu.len().max(1) as f64) * 100.0;

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(s) = fname.to_str() else { continue };
            let Ok(pid) = s.parse::<u32>() else { continue };

            let stat_path = format!("/proc/{pid}/stat");
            let Ok(stat_raw) = fs::read_to_string(&stat_path) else {
                continue;
            };
            let Some(parsed) = parse_proc_stat(&stat_raw) else {
                continue;
            };

            proc_total += 1;
            if parsed.state == 'R' {
                proc_running += 1;
            }

            let total_ticks = parsed.utime.saturating_add(parsed.stime);
            new_ticks.insert(pid, total_ticks);
            starttimes.insert(pid, parsed.starttime);

            let cpu_pct = match self.prev_proc_ticks.get(&pid) {
                Some(&prev) if total_ticks >= prev && denom_ticks > 0.0 => {
                    let raw = ((total_ticks - prev) as f64 / denom_ticks) * 100.0;
                    raw.min(max_cpu)
                }
                _ => 0.0,
            };

            let rss_kib = parsed.rss_pages.saturating_mul(self.page_kib);
            let (gpu_mem_mib, gpu_kind, gpu_devs) = match gpu_pid_usage.get(&pid) {
                Some(u) => (u.mem_mib, u.kind_str().to_string(), u.gpus_label()),
                None => (0, String::new(), String::new()),
            };

            // Skip completely idle kernel threads (0 RSS, 0 CPU, 0 GPU) to keep memory and payload tiny
            if rss_kib == 0 && cpu_pct < 0.05 && gpu_mem_mib == 0 {
                continue;
            }

            let (uid, swap_kib) = read_status_uid_swap(pid);
            let user = self
                .uid_map
                .get(&uid)
                .cloned()
                .unwrap_or_else(|| uid.to_string());

            let cmdline = read_cmdline(pid, &parsed.comm);
            let cwd = read_cwd(pid);
            let mem_pct = if mem_total_kib > 0 {
                (rss_kib as f64 / mem_total_kib as f64) * 100.0
            } else {
                0.0
            };

            procs.push(ProcessInfo {
                pid,
                ppid: parsed.ppid,
                user,
                comm: parsed.comm,
                cmdline,
                cwd,
                state: parsed.state,
                threads: parsed.threads,
                rss_kib,
                pss_kib: None,
                swap_kib,
                mem_pct,
                cpu_pct,
                gpu_mem_mib,
                gpu_kind,
                gpu_devs,
            });
        }

        ProcScanResult {
            procs,
            ticks: new_ticks,
            starttimes,
            proc_total,
            proc_running,
        }
    }

    /// Populates Linux kernel PSS (`/proc/<pid>/smaps_rollup`) for multi-process command groups
    /// (`count >= 2`) so shared read-only binaries/libraries are not double-counted across
    /// workers (e.g. Chrome, Electron, Lico mcp-stdio). Uses a per-PID TTL cache with live
    /// RSS-delta discount adjustment and a per-tick time budget to keep CPU/latency minimal.
    fn enrich_linux_pss(
        &mut self,
        procs: &mut [ProcessInfo],
        starttimes: &HashMap<u32, u64>,
        mem_total_kib: u64,
        now: Instant,
    ) {
        // Identify multi-process commands and their aggregate RSS for prioritization
        let mut comm_stats: HashMap<String, (u32, u64)> = HashMap::with_capacity(128);
        for p in procs.iter() {
            let e = comm_stats.entry(p.comm.clone()).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.saturating_add(p.rss_kib);
        }

        // Priority queue entries: (is_stale_not_cold, sort_key_desc_or_age, proc_idx)
        let mut pending: Vec<(bool, u64, usize)> = Vec::with_capacity(128);
        let refresh_ttl = Duration::from_secs(PSS_REFRESH_SECS);
        let denied_ttl = Duration::from_secs(PSS_DENIED_TTL_SECS);

        for (idx, p) in procs.iter_mut().enumerate() {
            let Some(&(count, _group_rss)) = comm_stats.get(&p.comm) else {
                continue;
            };
            if count < 2 || p.rss_kib == 0 {
                continue;
            }
            let st = starttimes.get(&p.pid).copied().unwrap_or(0);
            if let Some(&entry) = self.pss_cache.get(&p.pid) {
                if entry.starttime == st {
                    let est = estimate_pss_from_cache(entry.pss_kib, entry.rss_kib, p.rss_kib);
                    p.pss_kib = Some(est);
                    if mem_total_kib > 0 {
                        p.mem_pct = (est as f64 / mem_total_kib as f64) * 100.0;
                    }
                    let age = now.saturating_duration_since(entry.sampled_at);
                    let rss_diff = p.rss_kib.abs_diff(entry.rss_kib);
                    let drifted = rss_diff > 4096 && rss_diff.saturating_mul(4) > entry.rss_kib;
                    if age >= refresh_ttl || drifted {
                        pending.push((true, age.as_millis() as u64, idx));
                    }
                    continue;
                }
            }
            if let Some(&(dst, denied_at)) = self.pss_denied.get(&p.pid) {
                if dst == st && now.saturating_duration_since(denied_at) < denied_ttl {
                    continue;
                }
            }
            pending.push((false, p.rss_kib, idx));
        }

        // Cold (never-measured) PIDs first (smaller RSS first so fast high-duplication workers
        // like mcp-stdio/ssh/renderers finish in milliseconds before multi-GiB processes),
        // then oldest stale PIDs.
        pending.sort_by(|a, b| match (a.0, b.0) {
            (false, true) => std::cmp::Ordering::Less,
            (true, false) => std::cmp::Ordering::Greater,
            (false, false) => a.1.cmp(&b.1),
            (true, true) => b.1.cmp(&a.1),
        });

        let deferred = std::mem::take(&mut self.pss_deferred);
        let budget = Duration::from_millis(if deferred || self.pss_primed {
            PSS_STEADY_BUDGET_MS
        } else {
            PSS_INITIAL_BUDGET_MS
        });
        let t0 = Instant::now();

        for (_, _, idx) in pending {
            if t0.elapsed() >= budget {
                break;
            }
            let p = &mut procs[idx];
            let st = starttimes.get(&p.pid).copied().unwrap_or(0);
            match read_proc_pss_kib(p.pid) {
                Ok(Some(raw_pss)) => {
                    let pss = raw_pss.min(p.rss_kib);
                    p.pss_kib = Some(pss);
                    if mem_total_kib > 0 {
                        p.mem_pct = (pss as f64 / mem_total_kib as f64) * 100.0;
                    }
                    self.pss_cache.insert(
                        p.pid,
                        PssCacheEntry {
                            starttime: st,
                            rss_kib: p.rss_kib,
                            pss_kib: pss,
                            sampled_at: now,
                        },
                    );
                    self.pss_denied.remove(&p.pid);
                }
                Ok(None) => {}
                Err(std::io::ErrorKind::PermissionDenied) => {
                    self.pss_denied.insert(p.pid, (st, now));
                }
                Err(_) => {}
            }
        }

        self.pss_primed |= !deferred;
        // Prune exited or recycled PIDs to keep cache memory tiny and bounded
        self.pss_cache
            .retain(|pid, e| starttimes.get(pid).copied() == Some(e.starttime));
        self.pss_denied
            .retain(|pid, (st, _)| starttimes.get(pid).copied() == Some(*st));
    }
}

#[cfg(unix)]
impl Default for ProcCollector {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads current process's own VmRSS in KiB from `/proc/self/status`.
#[cfg(unix)]
pub fn self_rss_kib() -> u64 {
    let Ok(raw) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    0
}

/// Resolves the OS user's real home directory from `/etc/passwd` (fallback to `$HOME`).
#[cfg(unix)]
pub fn resolve_real_home() -> Option<PathBuf> {
    let uid = unsafe { getuid() };
    if let Ok(raw) = fs::read_to_string("/etc/passwd") {
        for line in raw.lines() {
            let mut parts = line.split(':');
            let _name = parts.next();
            let _pw = parts.next();
            let Some(u) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if u == uid {
                let _gid = parts.next();
                let _gecos = parts.next();
                if let Some(dir) = parts.next() {
                    if !dir.is_empty() {
                        return Some(PathBuf::from(dir));
                    }
                }
            }
        }
    }
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(unix)]
pub fn lookup_pid_meta(pid: u32, uid_map: &HashMap<u32, String>) -> (String, String) {
    let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| format!("pid-{pid}"));
    let (uid, _) = read_status_uid_swap(pid);
    let user = uid_map
        .get(&uid)
        .cloned()
        .unwrap_or_else(|| uid.to_string());
    (comm, user)
}

#[cfg(unix)]
pub fn load_uid_map() -> HashMap<u32, String> {
    let mut map = HashMap::with_capacity(64);
    let Ok(raw) = fs::read_to_string("/etc/passwd") else {
        return map;
    };
    for line in raw.lines() {
        let mut parts = line.split(':');
        let Some(name) = parts.next() else { continue };
        let _pw = parts.next();
        let Some(uid) = parts.next().and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        map.insert(uid, name.to_string());
    }
    map
}

#[cfg(unix)]
fn read_all_proc_ticks() -> HashMap<u32, u64> {
    let mut map = HashMap::with_capacity(512);
    let Ok(entries) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(s) = fname.to_str() else { continue };
        let Ok(pid) = s.parse::<u32>() else { continue };
        if let Ok(raw) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            if let Some(p) = parse_proc_stat(&raw) {
                map.insert(pid, p.utime.saturating_add(p.stime));
            }
        }
    }
    map
}

#[cfg(any(unix, test))]
pub(crate) struct ParsedStat {
    comm: String,
    state: char,
    ppid: u32,
    utime: u64,
    stime: u64,
    threads: u32,
    #[cfg_attr(not(unix), allow(dead_code))]
    starttime: u64,
    rss_pages: u64,
}

#[cfg(any(unix, test))]
pub(crate) fn parse_proc_stat(raw: &str) -> Option<ParsedStat> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = raw[open + 1..close].to_string();
    let rest = raw.get(close + 2..)?;
    let mut fields = rest.split_whitespace();
    // field 3 (index 0 after ") "): state
    let state = fields.next()?.chars().next().unwrap_or('?');
    // field 4: ppid
    let ppid = fields.next()?.parse::<u32>().ok().unwrap_or(0);
    // skip fields 5..13 (9 fields: pgrp..cmajflt)
    for _ in 0..9 {
        fields.next()?;
    }
    // field 14: utime, field 15: stime
    let utime = fields.next()?.parse::<u64>().ok()?;
    let stime = fields.next()?.parse::<u64>().ok()?;
    // skip fields 16..19 (4 fields: cutime, cstime, priority, nice)
    for _ in 0..4 {
        fields.next()?;
    }
    // field 20: num_threads
    let threads = fields.next()?.parse::<u32>().ok().unwrap_or(1);
    // field 21: itrealvalue
    fields.next()?;
    // field 22: starttime (uniquely identifies PID incarnation)
    let starttime = fields.next()?.parse::<u64>().ok().unwrap_or(0);
    // field 23: vsize
    fields.next()?;
    // field 24: rss (in pages)
    let rss_pages = fields.next()?.parse::<i64>().ok().unwrap_or(0).max(0) as u64;

    Some(ParsedStat {
        comm,
        state,
        ppid,
        utime,
        stime,
        threads,
        starttime,
        rss_pages,
    })
}

#[cfg(any(unix, test))]
pub fn parse_smaps_rollup_pss(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

#[cfg(any(unix, test))]
pub(crate) fn estimate_pss_from_cache(cached_pss: u64, cached_rss: u64, cur_rss: u64) -> u64 {
    let discount = cached_rss.saturating_sub(cached_pss);
    if cur_rss > discount && cur_rss.saturating_mul(2) >= cached_rss {
        cur_rss.saturating_sub(discount).min(cur_rss)
    } else if cached_rss > 0 {
        ((cur_rss as u128 * cached_pss as u128) / cached_rss as u128) as u64
    } else {
        cur_rss
    }
}

#[cfg(unix)]
fn read_proc_pss_kib(pid: u32) -> Result<Option<u64>, std::io::ErrorKind> {
    let raw = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).map_err(|e| e.kind())?;
    Ok(parse_smaps_rollup_pss(&raw))
}

#[cfg(unix)]
fn read_cwd(pid: u32) -> String {
    match fs::read_link(format!("/proc/{pid}/cwd")) {
        Ok(p) => {
            let s = p.to_string_lossy();
            if s.len() > 200 {
                let tail: String = s.chars().rev().take(196).collect::<String>().chars().rev().collect();
                format!("...{tail}")
            } else {
                s.into_owned()
            }
        }
        Err(_) => String::new(),
    }
}

#[cfg(unix)]
fn read_status_uid_swap(pid: u32) -> (u32, u64) {
    let Ok(raw) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return (0, 0);
    };
    let mut uid = 0u32;
    let mut swap_kib = 0u64;
    let mut got_uid = false;
    let mut got_swap = false;
    for line in raw.lines() {
        if !got_uid {
            if let Some(rest) = line.strip_prefix("Uid:") {
                uid = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                got_uid = true;
                continue;
            }
        }
        if !got_swap {
            if let Some(rest) = line.strip_prefix("VmSwap:") {
                swap_kib = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                got_swap = true;
            }
        }
        if got_uid && got_swap {
            break;
        }
    }
    (uid, swap_kib)
}

#[cfg(unix)]
fn read_cmdline(pid: u32, fallback_comm: &str) -> String {
    let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return fallback_comm.to_string();
    };
    if bytes.is_empty() {
        return fallback_comm.to_string();
    }
    let mut out = String::with_capacity(bytes.len().min(240));
    for &b in bytes.iter().take(480) {
        if out.len() >= 220 {
            out.push_str("...");
            break;
        }
        if b == 0 {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else if (0x20..0x7f).contains(&b) {
            out.push(b as char);
        } else if b >= 0x80 {
            // Preserve valid UTF-8 lazily via fallback below
            let s = String::from_utf8_lossy(&bytes);
            let cleaned: String = s
                .replace('\0', " ")
                .trim()
                .chars()
                .take(220)
                .collect();
            return if cleaned.is_empty() {
                fallback_comm.to_string()
            } else {
                cleaned
            };
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        fallback_comm.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(unix)]
fn read_proc_stat() -> (CpuTimes, Vec<CpuTimes>) {
    let Ok(raw) = fs::read_to_string("/proc/stat") else {
        return (CpuTimes::default(), Vec::new());
    };
    let mut total = CpuTimes::default();
    let mut cores = Vec::with_capacity(32);
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            total = parse_cpu_line(rest);
        } else if line.starts_with("cpu") {
            let mut parts = line.split_whitespace();
            let Some(label) = parts.next() else { continue };
            if label.len() > 3 && label[3..].bytes().all(|b| b.is_ascii_digit()) {
                let rest = &line[label.len()..];
                cores.push(parse_cpu_line(rest));
            }
        } else {
            break;
        }
    }
    (total, cores)
}

#[cfg(unix)]
fn parse_cpu_line(rest: &str) -> CpuTimes {
    let mut nums = rest
        .split_whitespace()
        .map(|s| s.parse::<u64>().unwrap_or(0));
    let user = nums.next().unwrap_or(0);
    let nice = nums.next().unwrap_or(0);
    let system = nums.next().unwrap_or(0);
    let idle = nums.next().unwrap_or(0);
    let iowait = nums.next().unwrap_or(0);
    let irq = nums.next().unwrap_or(0);
    let softirq = nums.next().unwrap_or(0);
    let steal = nums.next().unwrap_or(0);
    let active = user + nice + system + irq + softirq + steal;
    let total = active + idle + iowait;
    CpuTimes { active, total }
}

#[cfg(unix)]
fn cpu_delta_pct(prev: CpuTimes, cur: CpuTimes) -> f64 {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let da = cur.active.saturating_sub(prev.active);
    ((da as f64 / dt as f64) * 100.0).clamp(0.0, 100.0)
}

#[cfg(any(unix, test))]
pub(crate) fn parse_meminfo(raw: &str) -> MemInfo {
    let mut total = 0u64;
    let mut free = 0u64;
    let mut available = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut sreclaimable = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;

    for line in raw.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let val = v
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        match k {
            "MemTotal" => total = val,
            "MemFree" => free = val,
            "MemAvailable" => available = val,
            "Buffers" => buffers = val,
            "Cached" => cached = val,
            "SReclaimable" => sreclaimable = val,
            "SwapTotal" => swap_total = val,
            "SwapFree" => swap_free = val,
            _ => {}
        }
    }
    let avail = if available > 0 {
        available
    } else {
        free.saturating_add(buffers).saturating_add(cached)
    };
    let used = total.saturating_sub(avail);
    let swap_used = swap_total.saturating_sub(swap_free);
    MemInfo {
        total_kib: total,
        used_kib: used,
        available_kib: avail,
        cached_kib: cached.saturating_add(sreclaimable),
        buffers_kib: buffers,
        swap_total_kib: swap_total,
        swap_used_kib: swap_used,
    }
}

#[cfg(unix)]
fn read_meminfo() -> MemInfo {
    fs::read_to_string("/proc/meminfo")
        .map(|s| parse_meminfo(&s))
        .unwrap_or(MemInfo {
            total_kib: 0,
            used_kib: 0,
            available_kib: 0,
            cached_kib: 0,
            buffers_kib: 0,
            swap_total_kib: 0,
            swap_used_kib: 0,
        })
}

#[cfg(unix)]
fn read_uptime() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|v| v.max(0.0) as u64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn read_loadavg() -> (f64, f64, f64) {
    let Ok(raw) = fs::read_to_string("/proc/loadavg") else {
        return (0.0, 0.0, 0.0);
    };
    let mut parts = raw.split_whitespace();
    let l1 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    (l1, l5, l15)
}

pub fn build_command_groups(
    procs: &[ProcessInfo],
    mem_total_kib: u64,
    limit: usize,
) -> Vec<CommandGroup> {
    struct Acc<'a> {
        count: u32,
        rss_kib: u64,
        host_kib: u64,
        has_pss: bool,
        swap_kib: u64,
        cpu_pct: f64,
        gpu_mem_mib: u64,
        has_compute: bool,
        has_graphics: bool,
        devs: Vec<String>,
        top_pid: u32,
        top_score: u64,
        sample: &'a str,
        sample_cwd: &'a str,
    }

    let mut by_name: HashMap<&str, Acc<'_>> = HashMap::with_capacity(128);

    for p in procs {
        let eff_kib = p.host_mem_kib();
        let score = eff_kib.saturating_add(p.gpu_mem_mib.saturating_mul(1024));
        let entry = by_name.entry(p.comm.as_str()).or_insert_with(|| Acc {
            count: 0,
            rss_kib: 0,
            host_kib: 0,
            has_pss: false,
            swap_kib: 0,
            cpu_pct: 0.0,
            gpu_mem_mib: 0,
            has_compute: false,
            has_graphics: false,
            devs: Vec::new(),
            top_pid: p.pid,
            top_score: 0,
            sample: p.cmdline.as_str(),
            sample_cwd: p.cwd.as_str(),
        });
        entry.count += 1;
        entry.rss_kib = entry.rss_kib.saturating_add(p.rss_kib);
        entry.host_kib = entry.host_kib.saturating_add(eff_kib);
        entry.has_pss |= p.pss_kib.is_some();
        entry.swap_kib = entry.swap_kib.saturating_add(p.swap_kib);
        entry.cpu_pct += p.cpu_pct;
        entry.gpu_mem_mib = entry.gpu_mem_mib.saturating_add(p.gpu_mem_mib);
        if p.gpu_kind.contains('C') {
            entry.has_compute = true;
        }
        if p.gpu_kind.contains('G') {
            entry.has_graphics = true;
        }
        if !p.gpu_devs.is_empty() {
            for dev in p.gpu_devs.split(',') {
                if !dev.is_empty() && !entry.devs.iter().any(|d| d == dev) {
                    entry.devs.push(dev.to_string());
                }
            }
        }
        if score >= entry.top_score {
            entry.top_pid = p.pid;
            entry.top_score = score;
            entry.sample = p.cmdline.as_str();
            if !p.cwd.is_empty() {
                entry.sample_cwd = p.cwd.as_str();
            }
        } else if entry.sample_cwd.is_empty() && !p.cwd.is_empty() {
            entry.sample_cwd = p.cwd.as_str();
        }
    }

    let mut groups: Vec<CommandGroup> = by_name
        .into_iter()
        .map(|(name, mut a)| {
            let pss_kib = if a.has_pss { Some(a.host_kib) } else { None };
            let eff_kib = pss_kib.unwrap_or(a.rss_kib);
            let mem_pct = if mem_total_kib > 0 {
                (eff_kib as f64 / mem_total_kib as f64) * 100.0
            } else {
                0.0
            };
            let gpu_kind = match (a.has_compute, a.has_graphics) {
                (true, true) => "C+G",
                (true, false) => "C",
                (false, true) => "G",
                (false, false) => "",
            }
            .to_string();
            a.devs.sort();
            CommandGroup {
                name: name.to_string(),
                count: a.count,
                rss_kib: a.rss_kib,
                pss_kib,
                swap_kib: a.swap_kib,
                mem_pct,
                cpu_pct: a.cpu_pct,
                gpu_mem_mib: a.gpu_mem_mib,
                gpu_kind,
                gpu_devs: a.devs.join(","),
                top_pid: a.top_pid,
                sample_cmd: a.sample.to_string(),
                sample_cwd: a.sample_cwd.to_string(),
            }
        })
        .collect();

    // Rank by combined deduplicated Host RAM (PSS when available) + GPU VRAM
    groups.sort_by(|a, b| {
        let ha = a.host_mem_kib();
        let hb = b.host_mem_kib();
        let ta = ha.saturating_add(a.gpu_mem_mib.saturating_mul(1024));
        let tb = hb.saturating_add(b.gpu_mem_mib.saturating_mul(1024));
        tb.cmp(&ta)
            .then_with(|| hb.cmp(&ha))
            .then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
    });
    groups.truncate(limit);
    groups
}

pub fn select_top_processes(procs: &mut Vec<ProcessInfo>, limit: usize) -> Vec<ProcessInfo> {
    if procs.len() <= limit {
        procs.sort_by(|a, b| {
            let ta = a.host_mem_kib().saturating_add(a.gpu_mem_mib.saturating_mul(1024));
            let tb = b.host_mem_kib().saturating_add(b.gpu_mem_mib.saturating_mul(1024));
            tb.cmp(&ta).then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
        });
        return std::mem::take(procs);
    }

    let ppid_map: HashMap<u32, u32> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut keep_pids: HashSet<u32> = HashSet::with_capacity(limit + 32);

    // Always include every GPU process
    for p in procs.iter() {
        if p.gpu_mem_mib > 0 {
            keep_pids.insert(p.pid);
        }
    }

    // Top CPU processes (up to 20)
    let mut by_cpu: Vec<usize> = (0..procs.len()).collect();
    by_cpu.sort_by(|&a, &b| procs[b].cpu_pct.total_cmp(&procs[a].cpu_pct));
    for &idx in by_cpu.iter().take(20) {
        if procs[idx].cpu_pct >= 0.5 {
            keep_pids.insert(procs[idx].pid);
        }
    }

    // Fill remainder with top combined (Host + GPU) memory processes
    procs.sort_by(|a, b| {
        let ta = a.host_mem_kib().saturating_add(a.gpu_mem_mib.saturating_mul(1024));
        let tb = b.host_mem_kib().saturating_add(b.gpu_mem_mib.saturating_mul(1024));
        tb.cmp(&ta).then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
    });
    for p in procs.iter() {
        if keep_pids.len() >= limit {
            break;
        }
        keep_pids.insert(p.pid);
    }

    // Preserve parent chains so the process tree stays intact
    let seeds: Vec<u32> = keep_pids.iter().copied().collect();
    for seed in seeds {
        let mut cur = seed;
        for _ in 0..12 {
            let Some(&parent) = ppid_map.get(&cur) else {
                break;
            };
            if parent <= 1 || parent == cur || !ppid_map.contains_key(&parent) {
                break;
            }
            keep_pids.insert(parent);
            cur = parent;
        }
    }

    let mut out: Vec<ProcessInfo> = procs
        .drain(..)
        .filter(|p| keep_pids.contains(&p.pid))
        .collect();
    out.sort_by(|a, b| {
        let ta = a.host_mem_kib().saturating_add(a.gpu_mem_mib.saturating_mul(1024));
        let tb = b.host_mem_kib().saturating_add(b.gpu_mem_mib.saturating_mul(1024));
        tb.cmp(&ta).then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
    });
    out
}

const IGNORED_STORAGE_FS_TYPES: &[&str] = &[
    "tmpfs",
    "devtmpfs",
    "proc",
    "sysfs",
    "cgroup",
    "cgroup2",
    "devpts",
    "efivarfs",
    "squashfs",
    "overlay",
    "autofs",
    "tracefs",
    "debugfs",
    "hugetlbfs",
    "mqueue",
    "pstore",
    "securityfs",
    "binfmt_misc",
    "configfs",
    "rpc_pipefs",
    "nsfs",
    "ramfs",
    "fusectl",
    "fuse.portal",
    "fuse.gvfsd-fuse",
    "fuse.lxcfs",
    "bpf",
    "selinuxfs",
    "pipefs",
    "sockfs",
    "anon_inodefs",
];

const IGNORED_STORAGE_MOUNT_PREFIXES: &[&str] = &[
    "/snap",
    "/apex",
    "/bootstrap-apex",
    "/run",
    "/sys",
    "/proc",
    "/dev",
    "/var/lib/docker",
    "/var/lib/containers",
];

/// Computes `df`-style usage percentage: `used / (used + avail) * 100`, clamped to `0..=100`.
pub fn compute_storage_used_pct(used_kib: u64, avail_kib: u64) -> f32 {
    let denom = (used_kib as f64) + (avail_kib as f64);
    if denom > 0.0 {
        (((used_kib as f64) * 100.0) / denom).clamp(0.0, 100.0) as f32
    } else {
        0.0
    }
}

/// Unescapes octal sequences (`\040`, `\011`, `\012`, `\134`, etc.) found in `/proc/mounts`.
pub fn unescape_mount_path(raw: &str) -> String {
    if !raw.contains('\\') {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let b1 = bytes[i + 1];
            let b2 = bytes[i + 2];
            let b3 = bytes[i + 3];
            if (b'0'..=b'3').contains(&b1)
                && (b'0'..=b'7').contains(&b2)
                && (b'0'..=b'7').contains(&b3)
            {
                let val = ((b1 - b'0') << 6) | ((b2 - b'0') << 3) | (b3 - b'0');
                out.push(val);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Returns true if a mount point or filesystem type is pseudo/noise and should be filtered out.
pub fn is_ignored_storage_mount(mount: &str, source: &str, fs_type: &str) -> bool {
    if mount.is_empty() {
        return true;
    }
    // Explicitly allow POSIX shared memory (/dev/shm) while keeping other tmpfs and /dev/* filtered.
    if mount == "/dev/shm" {
        return false;
    }
    if mount.starts_with("/tmp/.mount_") {
        return true;
    }
    for prefix in IGNORED_STORAGE_MOUNT_PREFIXES {
        if mount == *prefix
            || (mount.starts_with(prefix) && mount.as_bytes().get(prefix.len()) == Some(&b'/'))
        {
            return true;
        }
    }
    if IGNORED_STORAGE_FS_TYPES.contains(&fs_type) {
        return true;
    }
    if fs_type.starts_with("fuse.")
        && fs_type
            .get(fs_type.len().saturating_sub(9)..)
            .is_some_and(|s| s.eq_ignore_ascii_case(".AppImage"))
    {
        return true;
    }
    if fs_type.is_empty()
        && (IGNORED_STORAGE_FS_TYPES.contains(&source)
            || source == "udev"
            || source
                .get(source.len().saturating_sub(9)..)
                .is_some_and(|s| s.eq_ignore_ascii_case(".AppImage")))
    {
        return true;
    }
    false
}

fn prefers_mount_path(candidate: &str, existing: &str) -> bool {
    match (candidate == "/", existing == "/") {
        (true, false) => true,
        (false, true) => false,
        _ => (candidate.len(), candidate) < (existing.len(), existing),
    }
}

fn storage_sort_rank(m: &StorageMount) -> u8 {
    if m.mount == "/" {
        0
    } else if m.source.starts_with("/dev/") {
        1
    } else {
        2
    }
}

/// Filters zero-size entries, deduplicates bind mounts sharing `(source, total_kib)` keeping the
/// shortest mount path (preferring `/`), and sorts `/` first, then `/dev/*` by `total_kib` desc,
/// then other/network/FUSE mounts by mount path.
pub fn finalize_storage_mounts(mounts: Vec<StorageMount>) -> Vec<StorageMount> {
    let mut by_key: HashMap<(String, u64), StorageMount> = HashMap::with_capacity(mounts.len());
    let mut unkeyed: Vec<StorageMount> = Vec::new();

    for m in mounts {
        if m.total_kib == 0 {
            continue;
        }
        if m.source.is_empty() {
            unkeyed.push(m);
            continue;
        }
        let key = (m.source.clone(), m.total_kib);
        match by_key.get_mut(&key) {
            Some(existing) => {
                if prefers_mount_path(&m.mount, &existing.mount) {
                    *existing = m;
                }
            }
            None => {
                by_key.insert(key, m);
            }
        }
    }

    let mut out: Vec<StorageMount> = by_key.into_values().chain(unkeyed).collect();
    out.sort_by(|a, b| {
        let ra = storage_sort_rank(a);
        let rb = storage_sort_rank(b);
        ra.cmp(&rb).then_with(|| {
            if ra == 1 {
                b.total_kib
                    .cmp(&a.total_kib)
                    .then_with(|| a.mount.cmp(&b.mount))
            } else {
                a.mount.cmp(&b.mount)
            }
        })
    });
    out
}

#[cfg(unix)]
fn read_linux_storage_mounts() -> Vec<StorageMount> {
    let Ok(raw) = fs::read_to_string("/proc/mounts") else {
        return Vec::new();
    };
    let mut seen_mounts: HashSet<String> = HashSet::with_capacity(32);
    let mut mounts: Vec<StorageMount> = Vec::with_capacity(16);

    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(raw_source) = parts.next() else {
            continue;
        };
        let Some(raw_mount) = parts.next() else {
            continue;
        };
        let Some(fs_type) = parts.next() else {
            continue;
        };

        let source = unescape_mount_path(raw_source);
        let mount = unescape_mount_path(raw_mount);
        if is_ignored_storage_mount(&mount, &source, fs_type) {
            continue;
        }
        if !seen_mounts.insert(mount.clone()) {
            continue;
        }

        let Ok(c_path) = CString::new(mount.as_bytes()) else {
            continue;
        };
        let mut st = StatVfs::default();
        if unsafe { statvfs(c_path.as_ptr(), &mut st) } != 0 {
            continue;
        }
        let frsize = if st.f_frsize > 0 {
            st.f_frsize as u128
        } else {
            st.f_bsize as u128
        };
        if frsize == 0 || st.f_blocks == 0 {
            continue;
        }
        let total_kib = ((st.f_blocks as u128).saturating_mul(frsize) / 1024) as u64;
        if total_kib == 0 {
            continue;
        }
        let avail_kib = ((st.f_bavail as u128).saturating_mul(frsize) / 1024) as u64;
        let free_kib = ((st.f_bfree as u128).saturating_mul(frsize) / 1024) as u64;
        let used_kib = total_kib.saturating_sub(free_kib);
        let used_pct = compute_storage_used_pct(used_kib, avail_kib);

        mounts.push(StorageMount {
            mount,
            source,
            fs_type: fs_type.to_string(),
            total_kib,
            used_kib,
            avail_kib,
            used_pct,
        });
    }

    finalize_storage_mounts(mounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_with_spaces_and_parens() {
        let line = "1234 (Web Content (1)) R 1 1234 1234 0 -1 4194304 10 0 0 0 250 75 0 0 20 0 12 0 100 500000 10240 18446744073709551615";
        let p = parse_proc_stat(line).expect("parsed");
        assert_eq!(p.comm, "Web Content (1)");
        assert_eq!(p.state, 'R');
        assert_eq!(p.ppid, 1);
        assert_eq!(p.utime, 250);
        assert_eq!(p.stime, 75);
        assert_eq!(p.threads, 12);
        assert_eq!(p.rss_pages, 10240);
    }

    #[test]
    fn parses_meminfo_correctly() {
        let sample = "\
MemTotal:       16000000 kB
MemFree:         2000000 kB
MemAvailable:    6000000 kB
Buffers:          500000 kB
Cached:          3000000 kB
SReclaimable:     500000 kB
SwapTotal:       4000000 kB
SwapFree:        3500000 kB
";
        let m = parse_meminfo(sample);
        assert_eq!(m.total_kib, 16_000_000);
        assert_eq!(m.used_kib, 10_000_000);
        assert_eq!(m.cached_kib, 3_500_000);
        assert_eq!(m.swap_used_kib, 500_000);
    }

    #[test]
    fn aggregates_command_groups_by_rss() {
        let procs = vec![
            ProcessInfo {
                pid: 10,
                ppid: 1,
                user: "u".into(),
                comm: "chrome".into(),
                cmdline: "chrome --type=renderer".into(),
                cwd: "/home/u".into(),
                state: 'S',
                threads: 4,
                rss_kib: 500_000,
                pss_kib: None,
                swap_kib: 0,
                mem_pct: 5.0,
                cpu_pct: 12.0,
                gpu_mem_mib: 100,
                gpu_kind: "G".into(),
                gpu_devs: "G0".into(),
            },
            ProcessInfo {
                pid: 11,
                ppid: 10,
                user: "u".into(),
                comm: "chrome".into(),
                cmdline: "chrome --type=gpu".into(),
                cwd: "/home/u".into(),
                state: 'S',
                threads: 2,
                rss_kib: 300_000,
                pss_kib: None,
                swap_kib: 10,
                mem_pct: 3.0,
                cpu_pct: 8.0,
                gpu_mem_mib: 250,
                gpu_kind: "C+G".into(),
                gpu_devs: "G0".into(),
            },
            ProcessInfo {
                pid: 20,
                ppid: 1,
                user: "u".into(),
                comm: "python3".into(),
                cmdline: "python3 train.py".into(),
                cwd: "/work/train".into(),
                state: 'R',
                threads: 8,
                rss_kib: 1_200_000,
                pss_kib: None,
                swap_kib: 0,
                mem_pct: 12.0,
                cpu_pct: 95.0,
                gpu_mem_mib: 8192,
                gpu_kind: "C".into(),
                gpu_devs: "G0".into(),
            },
        ];
        let groups = build_command_groups(&procs, 10_000_000, 10);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "python3");
        assert_eq!(groups[0].rss_kib, 1_200_000);
        assert_eq!(groups[0].pss_kib, None);
        assert_eq!(groups[0].host_mem_kib(), 1_200_000);
        assert_eq!(groups[0].gpu_kind, "C");
        assert_eq!(groups[1].name, "chrome");
        assert_eq!(groups[1].count, 2);
        assert_eq!(groups[1].rss_kib, 800_000);
        assert_eq!(groups[1].pss_kib, None);
        assert_eq!(groups[1].gpu_mem_mib, 350);
        assert_eq!(groups[1].gpu_kind, "C+G");
    }

    #[test]
    fn parses_smaps_rollup_pss_and_estimates_from_cache() {
        let sample = "\
558c00000000-7fff99999000 ---p 00000000 00:00 0                          [rollup]
Rss:                6912 kB
Pss:                1270 kB
Pss_Dirty:           768 kB
Pss_Anon:            768 kB
Pss_File:            502 kB
";
        assert_eq!(parse_smaps_rollup_pss(sample), Some(1270));
        assert_eq!(parse_smaps_rollup_pss("Rss: 4096 kB\n"), None);

        // Exact cache hit preserves measured PSS
        assert_eq!(estimate_pss_from_cache(1270, 6912, 6912), 1270);
        // Private heap growth (+1000 KiB) passes straight through
        assert_eq!(estimate_pss_from_cache(1270, 6912, 7912), 2270);
        // Sharp drop below shared discount uses safe proportional scaling (never 0)
        assert_eq!(estimate_pss_from_cache(1270, 6912, 2000), 367);
        assert_eq!(estimate_pss_from_cache(1000, 1000, 0), 0);
    }

    #[test]
    fn aggregates_command_groups_preferring_pss_over_rss() {
        let mk = |pid: u32, comm: &str, rss: u64, pss: Option<u64>| ProcessInfo {
            pid,
            ppid: 1,
            user: "u".into(),
            comm: comm.into(),
            cmdline: comm.into(),
            cwd: "/work".into(),
            state: 'S',
            threads: 1,
            rss_kib: rss,
            pss_kib: pss,
            swap_kib: 0,
            mem_pct: 1.0,
            cpu_pct: 1.0,
            gpu_mem_mib: 0,
            gpu_kind: String::new(),
            gpu_devs: String::new(),
        };
        // Multi-proc command sharing read-only code pages: Sum(RSS)=200_000, Sum(PSS)=138_000
        let procs = vec![
            mk(1, "app", 110_000, Some(100_000)),
            mk(2, "app", 48_000, Some(34_000)),
            mk(3, "app", 14_000, Some(2_000)),
            mk(4, "app", 14_000, Some(1_000)),
            mk(5, "app", 14_000, Some(1_000)),
            // Unreadable root daemon: falls back cleanly to RSS=160_000 -> ranks above app(138_000 PSS)
            mk(10, "daemon", 160_000, None),
            // Mixed group (1 readable PSS + 1 unreadable RSS fallback)
            mk(20, "mixed", 30_000, Some(10_000)),
            mk(21, "mixed", 20_000, None),
        ];
        let groups = build_command_groups(&procs, 1_000_000, 10);
        assert_eq!(groups[0].name, "daemon");
        assert_eq!(groups[0].pss_kib, None);
        assert_eq!(groups[0].host_mem_kib(), 160_000);

        assert_eq!(groups[1].name, "app");
        assert_eq!(groups[1].count, 5);
        assert_eq!(groups[1].rss_kib, 200_000);
        assert_eq!(groups[1].pss_kib, Some(138_000));
        assert_eq!(groups[1].host_mem_kib(), 138_000);
        assert!((groups[1].mem_pct - 13.8).abs() < 0.01);

        assert_eq!(groups[2].name, "mixed");
        assert_eq!(groups[2].rss_kib, 50_000);
        assert_eq!(groups[2].pss_kib, Some(30_000));
        assert_eq!(groups[2].host_mem_kib(), 30_000);
    }

    #[test]
    fn unescapes_proc_mounts_octal_sequences() {
        assert_eq!(unescape_mount_path("/mnt/my\\040drive"), "/mnt/my drive");
        assert_eq!(
            unescape_mount_path("/mnt/a\\011b\\012c\\134d"),
            "/mnt/a\tb\nc\\d"
        );
        assert_eq!(unescape_mount_path("/work/한글\\040경로"), "/work/한글 경로");
        assert_eq!(unescape_mount_path("/plain/path"), "/plain/path");
    }

    #[test]
    fn filters_pseudo_fs_appimage_snap_and_system_prefixes() {
        assert!(is_ignored_storage_mount("/run", "tmpfs", "tmpfs"));
        assert!(is_ignored_storage_mount("/run/lock", "tmpfs", "tmpfs"));
        assert!(is_ignored_storage_mount("/run/user/1000", "tmpfs", "tmpfs"));
        assert!(is_ignored_storage_mount("/dev", "udev", "devtmpfs"));
        assert!(is_ignored_storage_mount("/dev/pts", "devpts", "devpts"));
        assert!(is_ignored_storage_mount(
            "/sys/firmware/efi/efivars",
            "efivarfs",
            "efivarfs"
        ));
        assert!(is_ignored_storage_mount(
            "/snap/firefox/9322",
            "/dev/loop12",
            "squashfs"
        ));
        assert!(is_ignored_storage_mount(
            "/tmp/.mount_demo-XXXXXX",
            "demo.AppImage",
            "fuse.demo.AppImage"
        ));
        assert!(is_ignored_storage_mount(
            "/mnt/custom_app",
            "tool.AppImage",
            "fuse.tool.AppImage"
        ));
        assert!(is_ignored_storage_mount(
            "/home/u/doc",
            "portal",
            "fuse.portal"
        ));
        assert!(is_ignored_storage_mount(
            "/var/lib/docker/overlay2/abc/merged",
            "overlay",
            "overlay"
        ));
        assert!(is_ignored_storage_mount(
            "/var/lib/containers/storage/overlay",
            "overlay",
            "ext4"
        ));

        // Real mounts and /dev/shm (POSIX shared memory) must pass through
        assert!(!is_ignored_storage_mount("/dev/shm", "tmpfs", "tmpfs"));
        assert!(!is_ignored_storage_mount("/dev/shm", "tmpfs", ""));
        assert!(!is_ignored_storage_mount("/", "/dev/nvme1n1p3", "ext4"));
        assert!(!is_ignored_storage_mount("/mnt/storage", "/dev/sda1", "ext4"));
        assert!(!is_ignored_storage_mount(
            "/home/user/cloud",
            "gdrive:",
            "fuse.rclone"
        ));
        assert!(!is_ignored_storage_mount(
            "/mnt/nas",
            "10.0.0.5:/export",
            "nfs4"
        ));
    }

    #[test]
    fn deduplicates_bind_mounts_and_sorts_cleanly() {
        let mk = |mount: &str, source: &str, fs_type: &str, total: u64, used: u64, avail: u64| {
            StorageMount {
                mount: mount.into(),
                source: source.into(),
                fs_type: fs_type.into(),
                total_kib: total,
                used_kib: used,
                avail_kib: avail,
                used_pct: compute_storage_used_pct(used, avail),
            }
        };

        let input = vec![
            mk("/var/snap/firefox/common/host-hunspell", "/dev/nvme1n1p3", "ext4", 1_000_000, 600_000, 350_000),
            mk("/home/u/z-nfs", "nas:/z", "nfs4", 50_000_000, 1_000_000, 49_000_000),
            mk("/mnt/nvme", "/dev/nvme0n1p1", "ext4", 4_000_000, 2_000_000, 1_800_000),
            mk("/mnt/storage", "/dev/sda1", "ext4", 15_000_000, 10_000_000, 4_000_000),
            mk("/mnt/storage/bind/sub", "/dev/sda1", "ext4", 15_000_000, 10_000_000, 4_000_000),
            mk("/", "/dev/nvme1n1p3", "ext4", 1_000_000, 600_000, 350_000),
            mk("/home/u/gdrive", "gdrive:", "fuse.rclone", 30_000_000, 100_000, 29_900_000),
            mk("/empty", "/dev/sdb1", "ext4", 0, 0, 0),
        ];

        let out = finalize_storage_mounts(input);
        let mounts: Vec<&str> = out.iter().map(|m| m.mount.as_str()).collect();
        assert_eq!(
            mounts,
            vec!["/", "/mnt/storage", "/mnt/nvme", "/home/u/gdrive", "/home/u/z-nfs"]
        );
    }

    #[test]
    fn computes_df_style_used_percentage() {
        // Matches df: used / (used + avail) * 100 (excludes root-reserved gap)
        let pct = compute_storage_used_pct(600, 350);
        let expected = (600.0_f64 * 100.0 / 950.0) as f32;
        assert!((pct - expected).abs() < 1e-4, "pct={pct} expected={expected}");
        assert_eq!(compute_storage_used_pct(0, 0), 0.0);
        assert_eq!(compute_storage_used_pct(100, 0), 100.0);
        assert_eq!(compute_storage_used_pct(0, 100), 0.0);
    }
}
