use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::json::Json;
use crate::procfs::resolve_real_home;

#[derive(Clone, Debug)]
pub struct SshHostConfig {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub source: String, // "active", "config", "cli"
}

#[derive(Clone, Debug)]
pub struct RemoteGpuInfo {
    pub index: u32,
    pub name: String,
    pub util_pct: u32,
    pub mem_used_mib: u64,
    pub mem_total_mib: u64,
    pub temp_c: u32,
    pub power_w: f64,
    pub power_limit_w: f64,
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
    pub uptime_sec: u64,
    pub load_1: f64,
    pub cpu_pct: f64,
    pub mem_used_kib: u64,
    pub mem_total_kib: u64,
    pub gpus: Vec<RemoteGpuInfo>,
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
            uptime_sec: 0,
            load_1: 0.0,
            cpu_pct: 0.0,
            mem_used_kib: 0,
            mem_total_kib: 0,
            gpus: Vec::new(),
            top_procs: Vec::new(),
            error: None,
            updated_ms: 0,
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
        j.field_u64("uptime_sec", self.uptime_sec);
        j.field_f64_2("load_1", self.load_1);
        j.field_f64("cpu_pct", self.cpu_pct);
        j.field_u64("mem_used_kib", self.mem_used_kib);
        j.field_u64("mem_total_kib", self.mem_total_kib);

        j.field_arr_begin("gpus");
        for g in &self.gpus {
            j.obj_begin();
            j.field_u64("index", g.index as u64);
            j.field_str("name", &g.name);
            j.field_u64("util_pct", g.util_pct as u64);
            j.field_u64("mem_used_mib", g.mem_used_mib);
            j.field_u64("mem_total_mib", g.mem_total_mib);
            j.field_u64("temp_c", g.temp_c as u64);
            j.field_f64("power_w", g.power_w);
            j.field_f64("power_limit_w", g.power_limit_w);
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

/// Compact POSIX sh probe executed over SSH on remote Linux nodes.
/// Read-only, zero dependencies, ~200ms CPU sample + Mem + Top RSS procs + optional nvidia-smi.
const REMOTE_PROBE_SCRIPT: &str = r#"sh -c '
H=$(hostname 2>/dev/null || echo unknown)
U=$(awk "{print int(\$1)}" /proc/uptime 2>/dev/null || echo 0)
L=$(awk "{print \$1}" /proc/loadavg 2>/dev/null || echo 0)
read _ a1 b1 c1 d1 e1 f1 g1 h1 _ < /proc/stat
sleep 0.15
read _ a2 b2 c2 d2 e2 f2 g2 h2 _ < /proc/stat
CPU=$(awk -v a1="$a1" -v b1="$b1" -v c1="$c1" -v d1="$d1" -v e1="$e1" -v f1="$f1" -v g1="$g1" -v h1="$h1" \
          -v a2="$a2" -v b2="$b2" -v c2="$c2" -v d2="$d2" -v e2="$e2" -v f2="$f2" -v g2="$g2" -v h2="$h2" \
          "BEGIN{act1=a1+b1+c1+f1+g1+h1;tot1=act1+d1+e1;act2=a2+b2+c2+f2+g2+h2;tot2=act2+d2+e2;dt=tot2-tot1;printf \"%.1f\", (dt>0?((act2-act1)/dt)*100:0)}")
MEM=$(awk "/^MemTotal:/{t=\$2} /^MemAvailable:/{a=\$2} /^MemFree:/{f=\$2} END{if(a==0)a=f; printf \"%d|%d\", t-a, t}" /proc/meminfo 2>/dev/null || echo "0|0")
echo "META|$H|$U|$L|$CPU|$MEM"
ps -eo pid=,user:16=,pcpu=,rss=,comm=,args= --sort=-rss 2>/dev/null | head -n 10 | awk "{pid=\$1;usr=\$2;cpu=\$3;rss=\$4;comm=\$5; \$1=\$2=\$3=\$4=\$5=\"\"; sub(/^ +/,\"\",\$0); printf \"PROC|%s|%s|%s|%s|%s|%s\n\", pid, usr, cpu, rss, comm, substr(\$0,1,160)}"
if command -v nvidia-smi >/dev/null 2>&1; then
  nvidia-smi --query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit --format=csv,noheader,nounits 2>/dev/null | sed "s/^/GPU|/"
fi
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

/// Extracts the destination host alias from an `ssh` client command-line argv.
pub fn extract_ssh_target(argv: &[String]) -> Option<String> {
    let bin = argv.first()?;
    let exe = Path::new(bin)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(bin);
    if exe != "ssh" {
        return None;
    }

    // Flags that consume the next argument as a parameter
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
    // Ignore git-upload-pack / ssh:// git remotes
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

/// Scans `/proc` for active local `ssh` client sessions and returns `{host_alias: session_count}`.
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
        // Skip our own short-lived ncue probes
        if argv.iter().any(|a| a.contains("META|$H|")) {
            continue;
        }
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
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".ssh").join("config");
        if p.exists() {
            return Some(p);
        }
    }
    if let Some(real_home) = resolve_real_home() {
        let p = real_home.join(".ssh").join("config");
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn parse_remote_probe_output(
    out: &str,
    snap: &mut RemoteNodeSnapshot,
) -> Result<(), String> {
    let mut got_meta = false;
    snap.gpus.clear();
    snap.top_procs.clear();

    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("META|") {
            let parts: Vec<&str> = rest.split('|').collect();
            if parts.len() >= 6 {
                snap.hostname = parts[0].trim().to_string();
                snap.uptime_sec = parts[1].trim().parse().unwrap_or(0);
                snap.load_1 = parts[2].trim().parse().unwrap_or(0.0);
                snap.cpu_pct = parts[3].trim().parse().unwrap_or(0.0);
                snap.mem_used_kib = parts[4].trim().parse().unwrap_or(0);
                snap.mem_total_kib = parts[5].trim().parse().unwrap_or(0);
                got_meta = true;
            }
        } else if let Some(rest) = line.strip_prefix("PROC|") {
            let parts: Vec<&str> = rest.splitn(6, '|').collect();
            if parts.len() >= 6 {
                let pid = parts[0].trim().parse().unwrap_or(0);
                if pid > 0 {
                    snap.top_procs.push(RemoteProcInfo {
                        pid,
                        user: parts[1].trim().to_string(),
                        cpu_pct: parts[2].trim().parse().unwrap_or(0.0),
                        rss_kib: parts[3].trim().parse().unwrap_or(0),
                        comm: parts[4].trim().to_string(),
                        cmdline: parts[5].trim().to_string(),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("GPU|") {
            let cols: Vec<&str> = rest.split(',').map(|s| s.trim()).collect();
            if cols.len() >= 8 {
                snap.gpus.push(RemoteGpuInfo {
                    index: cols[0].parse().unwrap_or(snap.gpus.len() as u32),
                    name: cols[1].to_string(),
                    util_pct: cols[2].parse().unwrap_or(0),
                    mem_used_mib: cols[3].parse().unwrap_or(0),
                    mem_total_mib: cols[4].parse().unwrap_or(0),
                    temp_c: cols[5].parse().unwrap_or(0),
                    power_w: cols[6].parse().unwrap_or(0.0),
                    power_limit_w: cols[7].parse().unwrap_or(0.0),
                });
            }
        }
    }

    if got_meta {
        Ok(())
    } else {
        Err("unexpected probe output".to_string())
    }
}

pub fn probe_ssh_host(alias: &str, ssh_config: Option<&Path>, existing: &RemoteNodeSnapshot) -> RemoteNodeSnapshot {
    let mut snap = existing.clone();
    let started = Instant::now();
    let mut cmd = Command::new("ssh");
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
        // Reset session counts for hosts no longer active
        for (alias, node) in map.iter_mut() {
            node.active_sessions = active.get(alias).copied().unwrap_or(0);
        }
    }

    pub fn snapshot_list(&self) -> Vec<RemoteNodeSnapshot> {
        let map = self.nodes.lock().unwrap();
        let mut list: Vec<RemoteNodeSnapshot> = map.values().cloned().collect();
        // Sort: active SSH sessions first, then online, then probing, then idle, then offline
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
            entry.status = "probing".to_string();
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

        // Bounded fan-out (4 workers max) so probing many SSH hosts stays ultra-light on RAM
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
                                    entry.status = "probing".to_string();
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
        let argv: Vec<String> = ["ssh", "-p", "2222", "-i", "/key", "-o", "BatchMode=yes", "alice@gpu1", "htop"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&argv).as_deref(), Some("gpu1"));

        let git_argv: Vec<String> = ["ssh", "git@github.com", "git-upload-pack", "repo"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&git_argv), None);
    }

    #[test]
    fn parses_remote_probe_output_payload() {
        let cfg = SshHostConfig {
            alias: "gpu1".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = "\
META|gpu1-host|86400|2.35|42.5|16384000|65536000
PROC|999|alice|88.2|8192000|python3|python3 serve.py --port 8000
GPU|0, NVIDIA A100, 91, 41000, 81920, 68, 245.5, 400.0
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        assert_eq!(snap.hostname, "gpu1-host");
        assert_eq!(snap.cpu_pct, 42.5);
        assert_eq!(snap.mem_used_kib, 16_384_000);
        assert_eq!(snap.top_procs.len(), 1);
        assert_eq!(snap.top_procs[0].comm, "python3");
        assert_eq!(snap.gpus.len(), 1);
        assert_eq!(snap.gpus[0].util_pct, 91);
    }
}
