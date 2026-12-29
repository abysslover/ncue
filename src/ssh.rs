use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::{GpuInfo, GpuPidUsage, GpuProcess};
use crate::json::Json;
use crate::procfs::{
    build_command_groups, resolve_real_home, CommandGroup, LocalSnapshot, MemInfo, ProcessInfo,
};

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

#[derive(Clone, Debug)]
pub struct SshHostConfig {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub source: String, // "active", "config", "cli"
}

#[derive(Clone, Debug)]
pub struct RemoteProcInfo {
    pub pid: u32,
    pub user: String,
    pub cpu_pct: f64,
    pub rss_kib: u64,
    pub comm: String,
    pub cmdline: String,
}

#[derive(Clone, Debug)]
pub struct RemoteNodeSnapshot {
    pub alias: String,
    pub target: String,
    pub user: Option<String>,
    pub source: String,
    pub active_sessions: u32,
    pub status: String, // "idle", "probing", "online", "offline"
    pub latency_ms: u64,
    pub hostname: String,
    pub kernel: String,
    pub uptime_sec: u64,
    pub load_1: f64,
    pub load_5: f64,
    pub load_15: f64,
    pub cpu_pct: f64,
    pub cpu_count: u32,
    pub mem_used_kib: u64,
    pub mem_total_kib: u64,
    pub mem_available_kib: u64,
    pub mem_cached_kib: u64,
    pub swap_used_kib: u64,
    pub swap_total_kib: u64,
    pub proc_total: u32,
    pub proc_running: u32,
    pub gpus: Vec<GpuInfo>,
    pub command_groups: Vec<CommandGroup>,
    pub processes: Vec<ProcessInfo>,
    pub top_procs: Vec<RemoteProcInfo>,
    pub error: Option<String>,
    pub updated_ms: u64,
}

impl RemoteNodeSnapshot {
    fn new_idle(cfg: &SshHostConfig, active_sessions: u32) -> Self {
        Self {
            alias: cfg.alias.clone(),
            target: cfg.hostname.clone().unwrap_or_else(|| cfg.alias.clone()),
            user: cfg.user.clone(),
            source: cfg.source.clone(),
            active_sessions,
            status: "idle".to_string(),
            latency_ms: 0,
            hostname: String::new(),
            kernel: String::new(),
            uptime_sec: 0,
            load_1: 0.0,
            load_5: 0.0,
            load_15: 0.0,
            cpu_pct: 0.0,
            cpu_count: 1,
            mem_used_kib: 0,
            mem_total_kib: 0,
            mem_available_kib: 0,
            mem_cached_kib: 0,
            swap_used_kib: 0,
            swap_total_kib: 0,
            proc_total: 0,
            proc_running: 0,
            gpus: Vec::new(),
            command_groups: Vec::new(),
            processes: Vec::new(),
            top_procs: Vec::new(),
            error: None,
            updated_ms: 0,
        }
    }

    /// Converts this remote node into a `LocalSnapshot` so GUI and Web UI render
    /// the exact same dashboard perspective as the local host.
    pub fn as_local_view(&self) -> LocalSnapshot {
        let cores = (self.cpu_count as usize).clamp(1, 128);
        LocalSnapshot {
            hostname: if self.hostname.is_empty() {
                self.alias.clone()
            } else {
                format!("{} ({})", self.alias, self.hostname)
            },
            kernel: self.kernel.clone(),
            uptime_sec: self.uptime_sec,
            load_1: self.load_1,
            load_5: self.load_5,
            load_15: self.load_15,
            cpu_total_pct: self.cpu_pct,
            cpu_cores_pct: vec![self.cpu_pct; cores],
            mem: MemInfo {
                total_kib: self.mem_total_kib,
                used_kib: self.mem_used_kib,
                available_kib: if self.mem_available_kib > 0 {
                    self.mem_available_kib
                } else {
                    self.mem_total_kib.saturating_sub(self.mem_used_kib)
                },
                cached_kib: self.mem_cached_kib,
                buffers_kib: 0,
                swap_total_kib: self.swap_total_kib,
                swap_used_kib: self.swap_used_kib,
            },
            proc_total: self.proc_total.max(self.processes.len() as u32),
            proc_running: self.proc_running,
            command_groups: self.command_groups.clone(),
            processes: self.processes.clone(),
        }
    }

    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("alias", &self.alias);
        j.field_str("target", &self.target);
        j.field_opt_str("user", self.user.as_deref());
        j.field_str("source", &self.source);
        j.field_u64("active_sessions", self.active_sessions as u64);
        j.field_str("status", &self.status);
        j.field_u64("latency_ms", self.latency_ms);
        j.field_str("hostname", &self.hostname);
        j.field_str("kernel", &self.kernel);
        j.field_u64("uptime_sec", self.uptime_sec);
        j.field_f64_2("load_1", self.load_1);
        j.field_f64_2("load_5", self.load_5);
        j.field_f64_2("load_15", self.load_15);
        j.field_f64("cpu_pct", self.cpu_pct);
        j.field_u64("cpu_count", self.cpu_count as u64);
        j.field_u64("mem_used_kib", self.mem_used_kib);
        j.field_u64("mem_total_kib", self.mem_total_kib);
        j.field_u64("mem_available_kib", self.mem_available_kib);
        j.field_u64("mem_cached_kib", self.mem_cached_kib);
        j.field_u64("swap_used_kib", self.swap_used_kib);
        j.field_u64("swap_total_kib", self.swap_total_kib);
        j.field_u64("proc_total", self.proc_total as u64);
        j.field_u64("proc_running", self.proc_running as u64);

        j.field_arr_begin("gpus");
        for g in &self.gpus {
            g.write_json(j);
        }
        j.arr_end();

        j.field_arr_begin("command_groups");
        for g in &self.command_groups {
            j.obj_begin();
            j.field_str("name", &g.name);
            j.field_u64("count", g.count as u64);
            j.field_u64("rss_kib", g.rss_kib);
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
            j.field_u64("swap_kib", p.swap_kib);
            j.field_f64("mem_pct", p.mem_pct);
            j.field_f64("cpu_pct", p.cpu_pct);
            j.field_u64("gpu_mem_mib", p.gpu_mem_mib);
            j.field_str("gpu_kind", &p.gpu_kind);
            j.field_str("gpu_devs", &p.gpu_devs);
            j.obj_end();
        }
        j.arr_end();

        j.field_arr_begin("top_procs");
        for p in &self.top_procs {
            j.obj_begin();
            j.field_u64("pid", p.pid as u64);
            j.field_str("user", &p.user);
            j.field_f64("cpu_pct", p.cpu_pct);
            j.field_u64("rss_kib", p.rss_kib);
            j.field_str("comm", &p.comm);
            j.field_str("cmdline", &p.cmdline);
            j.obj_end();
        }
        j.arr_end();

        j.field_opt_str("error", self.error.as_deref());
        j.field_u64("updated_ms", self.updated_ms);
        j.obj_end();
    }
}

/// Unified POSIX sh probe executed over SSH on remote Linux nodes.
/// Collects full host metrics, GPU + per-PID C/G VRAM (`pmon`), and top processes with
/// `ppid`, `cwd`, and `cmdline` so remote nodes render the exact same dashboard view as local.
const REMOTE_PROBE_SCRIPT: &str = r#"sh -c '
H=$(hostname 2>/dev/null || echo unknown)
K=$(uname -r 2>/dev/null || echo linux)
U=$(awk "{print int(\$1)}" /proc/uptime 2>/dev/null || echo 0)
L=$(awk "{print \$1\"|\"\$2\"|\"\$3}" /proc/loadavg 2>/dev/null || echo "0|0|0")
NCPU=$(nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo 2>/dev/null || echo 1)
read _ a1 b1 c1 d1 e1 f1 g1 h1 _ < /proc/stat
sleep 0.15
read _ a2 b2 c2 d2 e2 f2 g2 h2 _ < /proc/stat
CPU=$(awk -v a1="$a1" -v b1="$b1" -v c1="$c1" -v d1="$d1" -v e1="$e1" -v f1="$f1" -v g1="$g1" -v h1="$h1" \
          -v a2="$a2" -v b2="$b2" -v c2="$c2" -v d2="$d2" -v e2="$e2" -v f2="$f2" -v g2="$g2" -v h2="$h2" \
          "BEGIN{act1=a1+b1+c1+f1+g1+h1;tot1=act1+d1+e1;act2=a2+b2+c2+f2+g2+h2;tot2=act2+d2+e2;dt=tot2-tot1;printf \"%.1f\", (dt>0?((act2-act1)/dt)*100:0)}")
MEM=$(awk "/^MemTotal:/{t=\$2} /^MemAvailable:/{a=\$2} /^MemFree:/{f=\$2} /^Buffers:/{b=\$2} /^Cached:/{c=\$2} /^SwapTotal:/{st=\$2} /^SwapFree:/{sf=\$2} END{if(a==0)a=f; printf \"%d|%d|%d|%d|%d|%d\", t-a, t, a, b+c, st-sf, st}" /proc/meminfo 2>/dev/null || echo "0|0|0|0|0|0")
echo "META2|$H|$K|$U|$L|$CPU|$MEM|$NCPU"
if command -v nvidia-smi >/dev/null 2>&1; then
  nvidia-smi --query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed --format=csv,noheader,nounits 2>/dev/null | sed "s/^/GPU|/"
  nvidia-smi pmon -c 1 -s m 2>/dev/null | awk "!/^#/ && NF>=5 && \$2~/^[0-9]+$/ {printf \"PMON|%s|%s|%s|%s\n\", \$1, \$2, \$3, \$4}"
fi
ps -eo pid=,ppid=,user:16=,stat=,nlwp=,pcpu=,rss=,comm=,args= --sort=-rss 2>/dev/null | head -n 120 | while IFS= read -r line; do
  set -- $line
  pid=$1; ppid=$2; usr=$3; st=$4; thr=$5; cpu=$6; rss=$7; comm=$8
  shift 8 2>/dev/null || true
  cwd=$(readlink "/proc/$pid/cwd" 2>/dev/null || true)
  printf "PROC2|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s\n" "$pid" "$ppid" "$usr" "$st" "$thr" "$cpu" "$rss" "$comm" "$cwd" "$*"
done
'"#;

const SKIP_GIT_HOSTS: &[&str] = &[
    "github.com",
    "ssh.github.com",
    "gitlab.com",
    "bitbucket.org",
    "codeberg.org",
    "sr.ht",
];

fn is_ignored_host(alias: &str) -> bool {
    let lower = alias.to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains('*')
        || lower.contains('?')
        || lower.starts_with('!')
        || lower == "localhost"
        || lower == "127.0.0.1"
    {
        return true;
    }
    SKIP_GIT_HOSTS.iter().any(|&h| lower == h)
}

/// Parses `~/.ssh/config` Host blocks into concrete host aliases (skipping wildcards and git hosts).
pub fn parse_ssh_config(content: &str) -> Vec<SshHostConfig> {
    let mut hosts: Vec<SshHostConfig> = Vec::new();
    let mut current_indices: Vec<usize> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let key_lower = key.to_ascii_lowercase();

        if key_lower == "host" {
            current_indices.clear();
            for alias in parts {
                if is_ignored_host(alias) {
                    continue;
                }
                if seen.insert(alias.to_string()) {
                    let idx = hosts.len();
                    hosts.push(SshHostConfig {
                        alias: alias.to_string(),
                        hostname: None,
                        user: None,
                        port: None,
                        source: "config".to_string(),
                    });
                    current_indices.push(idx);
                }
            }
        } else if key_lower == "match" {
            current_indices.clear();
        } else if let Some(val) = parts.next() {
            for &idx in &current_indices {
                match key_lower.as_str() {
                    "hostname" => hosts[idx].hostname = Some(val.to_string()),
                    "user" => hosts[idx].user = Some(val.to_string()),
                    "port" => hosts[idx].port = val.parse().ok(),
                    _ => {}
                }
            }
        }
    }

    hosts
}

/// Extracts the destination host alias from an `ssh` / `ssh.exe` client command-line argv.
pub fn extract_ssh_target(argv: &[String]) -> Option<String> {
    let bin = argv.first()?;
    let exe = bin.rsplit(|c| c == '/' || c == '\\').next().unwrap_or(bin);
    if !exe.eq_ignore_ascii_case("ssh") && !exe.eq_ignore_ascii_case("ssh.exe") {
        return None;
    }

    const VAL_FLAGS: &[&str] = &[
        "-B", "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o",
        "-P", "-p", "-Q", "-R", "-S", "-W", "-w",
    ];

    let mut i = 1;
    let mut target: Option<String> = None;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            if let Some(next) = argv.get(i + 1) {
                target = Some(next.clone());
            }
            break;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            if VAL_FLAGS.contains(&arg.as_str()) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        target = Some(arg.clone());
        break;
    }

    let raw = target?;
    if argv
        .iter()
        .any(|a| a.contains("git-upload-pack") || a.contains("git-receive-pack"))
    {
        return None;
    }
    let cleaned = raw
        .strip_prefix("ssh://")
        .unwrap_or(&raw)
        .split('/')
        .next()
        .unwrap_or(&raw);
    let host_part = cleaned.rsplit('@').next().unwrap_or(cleaned);
    let host = host_part.split(':').next().unwrap_or(host_part);
    if is_ignored_host(host) {
        None
    } else {
        Some(host.to_string())
    }
}

#[cfg(unix)]
pub fn scan_active_ssh_sessions() -> HashMap<String, u32> {
    let mut counts: HashMap<String, u32> = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return counts;
    };
    let my_pid = std::process::id();

    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(s) = fname.to_str() else { continue };
        let Ok(pid) = s.parse::<u32>() else { continue };
        if pid == my_pid {
            continue;
        }
        let Ok(comm) = fs::read_to_string(format!("/proc/{pid}/comm")) else {
            continue;
        };
        if comm.trim() != "ssh" {
            continue;
        }
        let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let argv: Vec<String> = bytes
            .split(|&b| b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect();
        if argv
            .iter()
            .any(|a| a.contains("META|$H|") || a.contains("META2|$H|"))
        {
            continue;
        }
        if let Some(target) = extract_ssh_target(&argv) {
            *counts.entry(target).or_insert(0) += 1;
        }
    }
    counts
}

#[cfg(windows)]
pub fn scan_active_ssh_sessions() -> HashMap<String, u32> {
    let mut counts: HashMap<String, u32> = HashMap::new();
    for cmdline in crate::win_proc::scan_windows_ssh_cmdlines() {
        if cmdline.contains("META|$H|") || cmdline.contains("META2|$H|") {
            continue;
        }
        let argv: Vec<String> = cmdline
            .split_whitespace()
            .map(|s| s.trim_matches('"').to_string())
            .collect();
        if let Some(target) = extract_ssh_target(&argv) {
            *counts.entry(target).or_insert(0) += 1;
        }
    }
    counts
}

pub fn resolve_ssh_config_path(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = override_path {
        if p.exists() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(real_home) = resolve_real_home() {
        let p = real_home.join(".ssh").join("config");
        if p.exists() {
            return Some(p);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".ssh").join("config");
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn parse_remote_probe_output(out: &str, snap: &mut RemoteNodeSnapshot) -> Result<(), String> {
    let mut got_meta = false;
    snap.gpus.clear();
    snap.command_groups.clear();
    snap.processes.clear();
    snap.top_procs.clear();

    let mut gpu_pid_usage: HashMap<u32, GpuPidUsage> = HashMap::new();
    let mut raw_pmon: Vec<(u32, u32, String, u64)> = Vec::new();
    let mut raw_procs: Vec<ProcessInfo> = Vec::new();
    let mut running_cnt = 0u32;

    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("META2|") {
            // META2|host|kernel|uptime|l1|l5|l15|cpu|mem_used|mem_tot|mem_avail|mem_cached|swap_used|swap_tot|ncpu
            let parts: Vec<&str> = rest.split('|').collect();
            if parts.len() >= 14 {
                snap.hostname = parts[0].trim().to_string();
                snap.kernel = parts[1].trim().to_string();
                snap.uptime_sec = parts[2].trim().parse().unwrap_or(0);
                snap.load_1 = parts[3].trim().parse().unwrap_or(0.0);
                snap.load_5 = parts[4].trim().parse().unwrap_or(0.0);
                snap.load_15 = parts[5].trim().parse().unwrap_or(0.0);
                snap.cpu_pct = parts[6].trim().parse().unwrap_or(0.0);
                snap.mem_used_kib = parts[7].trim().parse().unwrap_or(0);
                snap.mem_total_kib = parts[8].trim().parse().unwrap_or(0);
                snap.mem_available_kib = parts[9].trim().parse().unwrap_or(0);
                snap.mem_cached_kib = parts[10].trim().parse().unwrap_or(0);
                snap.swap_used_kib = parts[11].trim().parse().unwrap_or(0);
                snap.swap_total_kib = parts[12].trim().parse().unwrap_or(0);
                snap.cpu_count = parts[13].trim().parse().unwrap_or(1).max(1);
                got_meta = true;
            }
        } else if let Some(rest) = line.strip_prefix("META|") {
            // Legacy META format compatibility
            let parts: Vec<&str> = rest.split('|').collect();
            if parts.len() >= 6 {
                snap.hostname = parts[0].trim().to_string();
                snap.uptime_sec = parts[1].trim().parse().unwrap_or(0);
                snap.load_1 = parts[2].trim().parse().unwrap_or(0.0);
                snap.load_5 = snap.load_1;
                snap.load_15 = snap.load_1;
                snap.cpu_pct = parts[3].trim().parse().unwrap_or(0.0);
                snap.mem_used_kib = parts[4].trim().parse().unwrap_or(0);
                snap.mem_total_kib = parts[5].trim().parse().unwrap_or(0);
                snap.mem_available_kib = snap.mem_total_kib.saturating_sub(snap.mem_used_kib);
                got_meta = true;
            }
        } else if let Some(rest) = line.strip_prefix("GPU|") {
            let cols: Vec<&str> = rest.split(',').map(|s| s.trim()).collect();
            if cols.len() >= 10 {
                snap.gpus.push(GpuInfo {
                    index: cols[0].parse().unwrap_or(snap.gpus.len() as u32),
                    name: cols[1].to_string(),
                    util_pct: cols[2].parse().unwrap_or(0),
                    mem_util_pct: cols[3].parse().unwrap_or(0),
                    mem_used_mib: cols[4].parse().unwrap_or(0),
                    mem_total_mib: cols[5].parse().unwrap_or(0),
                    temp_c: cols[6].parse().unwrap_or(0),
                    power_w: cols[7].parse().unwrap_or(0.0),
                    power_limit_w: cols[8].parse().unwrap_or(0.0),
                    fan_pct: cols[9].parse().ok(),
                    processes: Vec::new(),
                });
            } else if cols.len() >= 8 {
                snap.gpus.push(GpuInfo {
                    index: cols[0].parse().unwrap_or(snap.gpus.len() as u32),
                    name: cols[1].to_string(),
                    util_pct: cols[2].parse().unwrap_or(0),
                    mem_util_pct: 0,
                    mem_used_mib: cols[3].parse().unwrap_or(0),
                    mem_total_mib: cols[4].parse().unwrap_or(0),
                    temp_c: cols[5].parse().unwrap_or(0),
                    power_w: cols[6].parse().unwrap_or(0.0),
                    power_limit_w: cols[7].parse().unwrap_or(0.0),
                    fan_pct: None,
                    processes: Vec::new(),
                });
            }
        } else if let Some(rest) = line.strip_prefix("PMON|") {
            let cols: Vec<&str> = rest.split('|').collect();
            if cols.len() >= 4 {
                if let (Ok(gidx), Ok(pid)) = (cols[0].trim().parse::<u32>(), cols[1].trim().parse::<u32>())
                {
                    let kind = cols[2].trim().to_string();
                    let mem_mib = cols[3].trim().parse::<u64>().unwrap_or(0);
                    gpu_pid_usage
                        .entry(pid)
                        .or_default()
                        .merge_kind(&kind, gidx, mem_mib);
                    raw_pmon.push((gidx, pid, kind, mem_mib));
                }
            }
        } else if let Some(rest) = line.strip_prefix("PROC2|") {
            // PROC2|pid|ppid|user|state|threads|cpu|rss|comm|cwd|cmdline
            let parts: Vec<&str> = rest.splitn(10, '|').collect();
            if parts.len() >= 10 {
                let pid = parts[0].trim().parse().unwrap_or(0);
                if pid > 0 {
                    let ppid = parts[1].trim().parse().unwrap_or(0);
                    let user = parts[2].trim().to_string();
                    let state = parts[3].trim().chars().next().unwrap_or('S');
                    if state == 'R' {
                        running_cnt += 1;
                    }
                    let threads = parts[4].trim().parse().unwrap_or(1);
                    let cpu_pct = parts[5].trim().parse().unwrap_or(0.0);
                    let rss_kib = parts[6].trim().parse().unwrap_or(0);
                    let comm = parts[7].trim().to_string();
                    let cwd = parts[8].trim().to_string();
                    let cmdline = {
                        let c = parts[9].trim();
                        if c.is_empty() {
                            comm.clone()
                        } else {
                            c.chars().take(220).collect()
                        }
                    };
                    let mem_pct = if snap.mem_total_kib > 0 {
                        (rss_kib as f64 / snap.mem_total_kib as f64) * 100.0
                    } else {
                        0.0
                    };
                    raw_procs.push(ProcessInfo {
                        pid,
                        ppid,
                        user,
                        comm,
                        cmdline,
                        cwd,
                        state,
                        threads,
                        rss_kib,
                        swap_kib: 0,
                        mem_pct,
                        cpu_pct,
                        gpu_mem_mib: 0,
                        gpu_kind: String::new(),
                        gpu_devs: String::new(),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("PROC|") {
            let parts: Vec<&str> = rest.splitn(6, '|').collect();
            if parts.len() >= 6 {
                let pid = parts[0].trim().parse().unwrap_or(0);
                if pid > 0 {
                    let user = parts[1].trim().to_string();
                    let cpu_pct = parts[2].trim().parse().unwrap_or(0.0);
                    let rss_kib = parts[3].trim().parse().unwrap_or(0);
                    let comm = parts[4].trim().to_string();
                    let cmdline = parts[5].trim().to_string();
                    let mem_pct = if snap.mem_total_kib > 0 {
                        (rss_kib as f64 / snap.mem_total_kib as f64) * 100.0
                    } else {
                        0.0
                    };
                    raw_procs.push(ProcessInfo {
                        pid,
                        ppid: 1,
                        user,
                        comm,
                        cmdline,
                        cwd: String::new(),
                        state: 'S',
                        threads: 1,
                        rss_kib,
                        swap_kib: 0,
                        mem_pct,
                        cpu_pct,
                        gpu_mem_mib: 0,
                        gpu_kind: String::new(),
                        gpu_devs: String::new(),
                    });
                }
            }
        }
    }

    if !got_meta {
        return Err("unexpected probe output".to_string());
    }

    // Merge GPU PMON usage into processes and GPU cards
    let mut pid_meta: HashMap<u32, (String, String)> = HashMap::with_capacity(raw_procs.len());
    for p in &mut raw_procs {
        if let Some(u) = gpu_pid_usage.get(&p.pid) {
            p.gpu_mem_mib = u.mem_mib;
            p.gpu_kind = u.kind_str().to_string();
            p.gpu_devs = u.gpus_label();
        }
        pid_meta.insert(p.pid, (p.comm.clone(), p.user.clone()));
    }

    for (gidx, pid, kind, mem_mib) in raw_pmon {
        if let Some(gpu) = snap.gpus.iter_mut().find(|g| g.index == gidx) {
            let (comm, user) = pid_meta
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| (format!("pid-{pid}"), "?".to_string()));
            gpu.processes.push(GpuProcess {
                pid,
                user,
                comm,
                kind,
                mem_mib,
            });
        }
    }
    for g in &mut snap.gpus {
        g.processes
            .sort_by(|a, b| b.mem_mib.cmp(&a.mem_mib).then_with(|| a.pid.cmp(&b.pid)));
    }

    snap.proc_total = raw_procs.len() as u32;
    snap.proc_running = running_cnt;
    snap.command_groups = build_command_groups(&raw_procs, snap.mem_total_kib, 20);

    // Sort processes by combined Host + GPU memory
    raw_procs.sort_by(|a, b| {
        let ta = a.rss_kib.saturating_add(a.gpu_mem_mib.saturating_mul(1024));
        let tb = b.rss_kib.saturating_add(b.gpu_mem_mib.saturating_mul(1024));
        tb.cmp(&ta).then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
    });

    snap.top_procs = raw_procs
        .iter()
        .take(15)
        .map(|p| RemoteProcInfo {
            pid: p.pid,
            user: p.user.clone(),
            cpu_pct: p.cpu_pct,
            rss_kib: p.rss_kib,
            comm: p.comm.clone(),
            cmdline: p.cmdline.clone(),
        })
        .collect();
    snap.processes = raw_procs;

    Ok(())
}

pub fn probe_ssh_host(
    alias: &str,
    ssh_config: Option<&Path>,
    existing: &RemoteNodeSnapshot,
) -> RemoteNodeSnapshot {
    let mut snap = existing.clone();
    let started = Instant::now();
    let mut cmd = Command::new("ssh");
    hide_console(&mut cmd);
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=2",
        "-o",
        "ConnectionAttempts=1",
        "-o",
        "LogLevel=ERROR",
    ]);
    if let Some(cfg) = ssh_config {
        cmd.arg("-F").arg(cfg);
    }
    cmd.arg(alias).arg(REMOTE_PROBE_SCRIPT);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    match cmd.output() {
        Ok(out) => {
            snap.latency_ms = started.elapsed().as_millis() as u64;
            snap.updated_ms = now_ms;
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                match parse_remote_probe_output(&stdout, &mut snap) {
                    Ok(()) => {
                        snap.status = "online".to_string();
                        snap.error = None;
                    }
                    Err(e) => {
                        snap.status = "offline".to_string();
                        snap.error = Some(e);
                    }
                }
            } else {
                snap.status = "offline".to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                snap.error = Some(if stderr.is_empty() {
                    format!("ssh exited {}", out.status)
                } else {
                    stderr.chars().take(120).collect()
                });
            }
        }
        Err(e) => {
            snap.latency_ms = started.elapsed().as_millis() as u64;
            snap.updated_ms = now_ms;
            snap.status = "offline".to_string();
            snap.error = Some(e.to_string());
        }
    }
    snap
}

pub struct SshManager {
    ssh_config: Option<PathBuf>,
    extra_nodes: Vec<String>,
    nodes: Arc<Mutex<BTreeMap<String, RemoteNodeSnapshot>>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl SshManager {
    pub fn new(ssh_config_override: Option<PathBuf>, extra_nodes: Vec<String>) -> Self {
        let ssh_config = resolve_ssh_config_path(ssh_config_override.as_deref());
        let mgr = Self {
            ssh_config,
            extra_nodes,
            nodes: Arc::new(Mutex::new(BTreeMap::new())),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        };
        mgr.refresh_discovery();
        mgr
    }

    pub fn refresh_discovery(&self) {
        let active = scan_active_ssh_sessions();
        let mut discovered: Vec<SshHostConfig> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for node in &self.extra_nodes {
            if !is_ignored_host(node) && seen.insert(node.clone()) {
                discovered.push(SshHostConfig {
                    alias: node.clone(),
                    hostname: None,
                    user: None,
                    port: None,
                    source: "cli".to_string(),
                });
            }
        }

        if let Some(ref cfg_path) = self.ssh_config {
            if let Ok(raw) = fs::read_to_string(cfg_path) {
                for h in parse_ssh_config(&raw) {
                    if seen.insert(h.alias.clone()) {
                        discovered.push(h);
                    }
                }
            }
        }

        for host in active.keys() {
            if seen.insert(host.clone()) {
                discovered.push(SshHostConfig {
                    alias: host.clone(),
                    hostname: None,
                    user: None,
                    port: None,
                    source: "active".to_string(),
                });
            }
        }

        let mut map = self.nodes.lock().unwrap();
        for cfg in discovered {
            let sess = active.get(&cfg.alias).copied().unwrap_or(0);
            map.entry(cfg.alias.clone())
                .and_modify(|n| {
                    n.active_sessions = sess;
                    if sess > 0 && n.source == "config" {
                        n.source = "active".to_string();
                    }
                })
                .or_insert_with(|| RemoteNodeSnapshot::new_idle(&cfg, sess));
        }
        for (alias, node) in map.iter_mut() {
            node.active_sessions = active.get(alias).copied().unwrap_or(0);
        }
    }

    pub fn snapshot_list(&self) -> Vec<RemoteNodeSnapshot> {
        let map = self.nodes.lock().unwrap();
        let mut list: Vec<RemoteNodeSnapshot> = map.values().cloned().collect();
        list.sort_by(|a, b| {
            b.active_sessions
                .cmp(&a.active_sessions)
                .then_with(|| status_rank(&a.status).cmp(&status_rank(&b.status)))
                .then_with(|| a.alias.cmp(&b.alias))
        });
        list
    }

    pub fn probe_one_async(&self, alias: &str) {
        let alias = alias.to_string();
        let existing = {
            let mut map = self.nodes.lock().unwrap();
            let Some(entry) = map.get_mut(&alias) else {
                return;
            };
            let mut flight = self.in_flight.lock().unwrap();
            if !flight.insert(alias.clone()) {
                return;
            }
            if entry.status == "idle" {
                entry.status = "probing".to_string();
            }
            entry.clone()
        };

        let nodes = Arc::clone(&self.nodes);
        let in_flight = Arc::clone(&self.in_flight);
        let ssh_config = self.ssh_config.clone();

        let _ = thread::Builder::new()
            .name("ncue-ssh".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let updated = probe_ssh_host(&alias, ssh_config.as_deref(), &existing);
                {
                    let mut map = nodes.lock().unwrap();
                    if let Some(slot) = map.get_mut(&alias) {
                        let active_now = slot.active_sessions;
                        *slot = updated;
                        slot.active_sessions = active_now;
                    }
                }
                in_flight.lock().unwrap().remove(&alias);
            });
    }

    pub fn probe_active_async(&self) {
        let targets: Vec<String> = {
            let map = self.nodes.lock().unwrap();
            map.values()
                .filter(|n| n.active_sessions > 0 || n.source == "cli")
                .map(|n| n.alias.clone())
                .collect()
        };
        for alias in targets {
            self.probe_one_async(&alias);
        }
    }

    pub fn probe_all_async(&self) {
        let targets: Vec<String> = {
            let map = self.nodes.lock().unwrap();
            map.keys().cloned().collect()
        };
        let nodes = Arc::clone(&self.nodes);
        let in_flight = Arc::clone(&self.in_flight);
        let ssh_config = self.ssh_config.clone();

        let _ = thread::Builder::new()
            .name("ncue-ssh-all".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let chunks: Vec<Vec<String>> = {
                    let mut buckets = vec![Vec::new(); 4];
                    for (i, t) in targets.into_iter().enumerate() {
                        buckets[i % 4].push(t);
                    }
                    buckets.into_iter().filter(|b| !b.is_empty()).collect()
                };
                let mut handles = Vec::new();
                for bucket in chunks {
                    let nodes = Arc::clone(&nodes);
                    let in_flight = Arc::clone(&in_flight);
                    let ssh_config = ssh_config.clone();
                    if let Ok(h) = thread::Builder::new()
                        .name("ncue-ssh-w".into())
                        .stack_size(512 * 1024)
                        .spawn(move || {
                            for alias in bucket {
                                let existing = {
                                    let mut map = nodes.lock().unwrap();
                                    let Some(entry) = map.get_mut(&alias) else {
                                        continue;
                                    };
                                    let mut flight = in_flight.lock().unwrap();
                                    if !flight.insert(alias.clone()) {
                                        continue;
                                    }
                                    if entry.status == "idle" {
                                        entry.status = "probing".to_string();
                                    }
                                    entry.clone()
                                };
                                let updated =
                                    probe_ssh_host(&alias, ssh_config.as_deref(), &existing);
                                {
                                    let mut map = nodes.lock().unwrap();
                                    if let Some(slot) = map.get_mut(&alias) {
                                        let active_now = slot.active_sessions;
                                        *slot = updated;
                                        slot.active_sessions = active_now;
                                    }
                                }
                                in_flight.lock().unwrap().remove(&alias);
                            }
                        })
                    {
                        handles.push(h);
                    }
                }
                for h in handles {
                    let _ = h.join();
                }
            });
    }

    pub fn probe_blocking_targets(&self, all: bool) {
        let targets: Vec<String> = {
            let map = self.nodes.lock().unwrap();
            map.values()
                .filter(|n| all || n.active_sessions > 0 || n.source == "cli")
                .map(|n| n.alias.clone())
                .collect()
        };
        let mut handles = Vec::new();
        for alias in targets.into_iter().take(8) {
            let existing = {
                let map = self.nodes.lock().unwrap();
                match map.get(&alias) {
                    Some(v) => v.clone(),
                    None => continue,
                }
            };
            let nodes = Arc::clone(&self.nodes);
            let ssh_config = self.ssh_config.clone();
            if let Ok(h) = thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || {
                    let updated = probe_ssh_host(&alias, ssh_config.as_deref(), &existing);
                    let mut map = nodes.lock().unwrap();
                    if let Some(slot) = map.get_mut(&alias) {
                        *slot = updated;
                    }
                })
            {
                handles.push(h);
            }
        }
        for h in handles {
            let _ = h.join();
        }
    }
}

fn status_rank(s: &str) -> u8 {
    match s {
        "online" => 0,
        "probing" => 1,
        "idle" => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_config_and_skips_wildcards_and_git() {
        let cfg = r#"
# comment
Host *
    ServerAliveInterval 60

Host github.com
    User git

Host gpu-node-01 gpu-node-02
    HostName 10.0.0.11
    User alice
    Port 2222

Host devbox
    HostName 192.168.1.50
"#;
        let hosts = parse_ssh_config(cfg);
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0].alias, "gpu-node-01");
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.0.0.11"));
        assert_eq!(hosts[0].user.as_deref(), Some("alice"));
        assert_eq!(hosts[0].port, Some(2222));
        assert_eq!(hosts[1].alias, "gpu-node-02");
        assert_eq!(hosts[2].alias, "devbox");
    }

    #[test]
    fn extracts_ssh_target_from_cmdline() {
        let argv: Vec<String> = [
            "ssh",
            "-p",
            "2222",
            "-i",
            "/key",
            "-o",
            "BatchMode=yes",
            "alice@gpu1",
            "htop",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(extract_ssh_target(&argv).as_deref(), Some("gpu1"));

        let win_argv: Vec<String> = ["C:\\Windows\\System32\\OpenSSH\\ssh.exe", "ahn-elim"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&win_argv).as_deref(), Some("ahn-elim"));

        let git_argv: Vec<String> = ["ssh", "git@github.com", "git-upload-pack", "repo"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&git_argv), None);
    }

    #[test]
    fn parses_remote_probe_v2_with_pmon_and_tree_fields() {
        let cfg = SshHostConfig {
            alias: "ahn-elim".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = "\
META2|ahn-NS|5.15.0|86400|2.35|1.90|1.50|42.5|16384000|65536000|49152000|8000000|1000|4000000|64
GPU|0, NVIDIA RTX 3090, 91, 80, 24000, 24576, 68, 245.5, 350.0, 50
PMON|0|999|C|23900
PROC2|999|100|elim|Ssl|8|88.2|8192000|tensorfold|/workspace|tensorfold serve --port 8000
PROC2|100|1|elim|Ss|1|0.1|12000|bash|/home/elim|bash
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        assert_eq!(snap.hostname, "ahn-NS");
        assert_eq!(snap.cpu_pct, 42.5);
        assert_eq!(snap.cpu_count, 64);
        assert_eq!(snap.gpus.len(), 1);
        assert_eq!(snap.gpus[0].processes.len(), 1);
        assert_eq!(snap.gpus[0].processes[0].comm, "tensorfold");
        assert_eq!(snap.command_groups.len(), 2);
        assert_eq!(snap.command_groups[0].name, "tensorfold");
        assert_eq!(snap.command_groups[0].gpu_mem_mib, 23900);
        assert_eq!(snap.command_groups[0].gpu_kind, "C");
        assert_eq!(snap.command_groups[0].sample_cwd, "/workspace");
        assert_eq!(snap.processes[0].ppid, 100);
    }
}
