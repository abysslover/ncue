use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::gpu::{GpuInfo, GpuPidUsage, GpuProcess};
use crate::json::Json;
use crate::procfs::{
    build_command_groups, compute_storage_used_pct, finalize_storage_mounts,
    is_ignored_storage_mount, resolve_real_home, CommandGroup, LocalSnapshot, MemInfo,
    ProcessInfo, StorageMount,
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
pub struct SlurmNodeInfo {
    pub name: String,
    pub partitions: String,
    pub state: String,
    pub cpu_alloc: u32,
    pub cpu_total: u32,
    pub cpu_load: f64,
    pub mem_alloc_mib: u64,
    pub mem_total_mib: u64,
    pub mem_free_mib: u64,
    pub gpu_used: u32,
    pub gpu_total: u32,
    pub gres: String,
    pub ssh_ok: bool,
}

#[derive(Clone, Debug)]
pub struct SlurmJobInfo {
    pub job_id: String,
    pub name: String,
    pub user: String,
    pub partition: String,
    pub state: String,
    pub elapsed: String,
    pub time_limit: String,
    pub cpus: u32,
    pub mem: String,
    pub gpus: u32,
    pub nodelist: String,
    pub reason: String,
    pub work_dir: String,
}

#[derive(Clone, Debug, Default)]
pub struct SlurmClusterInfo {
    pub nodes: Vec<SlurmNodeInfo>,
    pub jobs: Vec<SlurmJobInfo>,
    pub total_cpus: u32,
    pub alloc_cpus: u32,
    pub avail_cpus: u32,
    pub total_mem_mib: u64,
    pub alloc_mem_mib: u64,
    pub avail_mem_mib: u64,
    pub total_gpus: u32,
    pub used_gpus: u32,
    pub avail_gpus: u32,
    pub running_jobs: u32,
    pub pending_jobs: u32,
}

impl SlurmClusterInfo {
    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_u64("total_cpus", self.total_cpus as u64);
        j.field_u64("alloc_cpus", self.alloc_cpus as u64);
        j.field_u64("avail_cpus", self.avail_cpus as u64);
        j.field_u64("total_mem_mib", self.total_mem_mib);
        j.field_u64("alloc_mem_mib", self.alloc_mem_mib);
        j.field_u64("avail_mem_mib", self.avail_mem_mib);
        j.field_u64("total_gpus", self.total_gpus as u64);
        j.field_u64("used_gpus", self.used_gpus as u64);
        j.field_u64("avail_gpus", self.avail_gpus as u64);
        j.field_u64("running_jobs", self.running_jobs as u64);
        j.field_u64("pending_jobs", self.pending_jobs as u64);

        j.field_arr_begin("nodes");
        for n in &self.nodes {
            j.obj_begin();
            j.field_str("name", &n.name);
            j.field_str("partitions", &n.partitions);
            j.field_str("state", &n.state);
            j.field_u64("cpu_alloc", n.cpu_alloc as u64);
            j.field_u64("cpu_total", n.cpu_total as u64);
            j.field_f64_2("cpu_load", n.cpu_load);
            j.field_u64("mem_alloc_mib", n.mem_alloc_mib);
            j.field_u64("mem_total_mib", n.mem_total_mib);
            j.field_u64("mem_free_mib", n.mem_free_mib);
            j.field_u64("gpu_used", n.gpu_used as u64);
            j.field_u64("gpu_total", n.gpu_total as u64);
            j.field_str("gres", &n.gres);
            j.field_bool("ssh_ok", n.ssh_ok);
            j.obj_end();
        }
        j.arr_end();

        j.field_arr_begin("jobs");
        for job in &self.jobs {
            j.obj_begin();
            j.field_str("job_id", &job.job_id);
            j.field_str("name", &job.name);
            j.field_str("user", &job.user);
            j.field_str("partition", &job.partition);
            j.field_str("state", &job.state);
            j.field_str("elapsed", &job.elapsed);
            j.field_str("time_limit", &job.time_limit);
            j.field_u64("cpus", job.cpus as u64);
            j.field_str("mem", &job.mem);
            j.field_u64("gpus", job.gpus as u64);
            j.field_str("nodelist", &job.nodelist);
            j.field_str("reason", &job.reason);
            j.field_str("work_dir", &job.work_dir);
            j.obj_end();
        }
        j.arr_end();
        j.obj_end();
    }
}

#[derive(Clone, Debug)]
pub struct RemoteNodeSnapshot {
    pub alias: String,
    pub target: String,
    pub jump_host: Option<String>,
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
    pub slurm: Option<SlurmClusterInfo>,
    pub command_groups: Vec<CommandGroup>,
    pub processes: Vec<ProcessInfo>,
    pub top_procs: Vec<RemoteProcInfo>,
    pub storage: Vec<StorageMount>,
    pub error: Option<String>,
    pub updated_ms: u64,
}

impl RemoteNodeSnapshot {
    fn new_idle(cfg: &SshHostConfig, active_sessions: u32) -> Self {
        Self {
            alias: cfg.alias.clone(),
            target: cfg.hostname.clone().unwrap_or_else(|| cfg.alias.clone()),
            jump_host: None,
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
            slurm: None,
            command_groups: Vec::new(),
            processes: Vec::new(),
            top_procs: Vec::new(),
            storage: Vec::new(),
            error: None,
            updated_ms: 0,
        }
    }

    fn new_jump(jump_host: &str, compute_node: &str) -> Self {
        Self {
            alias: format!("{jump_host}/{compute_node}"),
            target: compute_node.to_string(),
            jump_host: Some(jump_host.to_string()),
            user: None,
            source: "slurm".to_string(),
            active_sessions: 0,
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
            slurm: None,
            command_groups: Vec::new(),
            processes: Vec::new(),
            top_procs: Vec::new(),
            storage: Vec::new(),
            error: None,
            updated_ms: 0,
        }
    }

    /// Converts this remote node into a `LocalSnapshot` so GUI and Web UI render
    /// the exact same dashboard perspective as the local host.
    pub fn as_local_view(&self) -> LocalSnapshot {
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
            cpu_cores_pct: Vec::new(),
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
            storage: self.storage.clone(),
        }
    }

    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("alias", &self.alias);
        j.field_str("target", &self.target);
        j.field_opt_str("jump_host", self.jump_host.as_deref());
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

        if let Some(ref slurm) = self.slurm {
            j.key("slurm");
            slurm.write_json(j);
        } else {
            j.key("slurm");
            j.null_val();
        }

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

        j.field_arr_begin("storage");
        for m in &self.storage {
            m.write_json(j);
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
export LC_ALL=C
SEP=$(printf "\037")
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
DF_T=$(df -P -T -k 2>/dev/null)
if [ -n "$DF_T" ]; then
  printf "%s\n" "$DF_T" | awk '\''NR>1 && NF>=7 && $3~/^[0-9]+$/ && $4~/^[0-9]+$/ && $5~/^[0-9]+$/ {
    src=$1; fst=$2; tot=$3; usd=$4; avl=$5; line=$0
    sub(/^[ \t]+/, "", line)
    for (i=1; i<=6; i++) sub(/^[^ \t]+[ \t]+/, "", line)
    gsub(/\037/, " ", src); gsub(/\037/, " ", fst); gsub(/\037/, " ", line)
    printf "DF\037%s\037%s\037%s\037%s\037%s\037%s\n", src, fst, tot, usd, avl, line
  }'\''
else
  df -P -k 2>/dev/null | awk '\''NR>1 && NF>=6 && $2~/^[0-9]+$/ && $3~/^[0-9]+$/ && $4~/^[0-9]+$/ {
    src=$1; tot=$2; usd=$3; avl=$4; line=$0
    sub(/^[ \t]+/, "", line)
    for (i=1; i<=5; i++) sub(/^[^ \t]+[ \t]+/, "", line)
    gsub(/\037/, " ", src); gsub(/\037/, " ", line)
    printf "DF\037%s\037\037%s\037%s\037%s\037%s\n", src, tot, usd, avl, line
  }'\''
fi
HAS_LOCAL_GPU=0
PMON_PIDS=""
if command -v nvidia-smi >/dev/null 2>&1; then
  GPU_OUT=$(nvidia-smi --query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed --format=csv,noheader,nounits 2>/dev/null)
  if [ -n "$GPU_OUT" ]; then
    HAS_LOCAL_GPU=1
    printf "%s\n" "$GPU_OUT" | sed "s/^/GPU|/"
    PMON_OUT=$(nvidia-smi pmon -c 1 -s m 2>/dev/null | awk "!/^#/ && NF>=5 && \$2~/^[0-9]+$/ {printf \"PMON|%s|%s|%s|%s\n\", \$1, \$2, \$3, \$4}")
    if [ -n "$PMON_OUT" ]; then
      printf "%s\n" "$PMON_OUT"
      PMON_PIDS=$(printf "%s\n" "$PMON_OUT" | awk -F"|" '\''!u[$3]++{s=(s==""?$3:s","$3)} END{print s}'\'')
    fi
  fi
fi
if command -v scontrol >/dev/null 2>&1 && command -v squeue >/dev/null 2>&1; then
  SNODES=$(scontrol -o -d show node 2>/dev/null)
  if [ -n "$SNODES" ]; then
    printf "%s\n" "$SNODES" | awk '\''
      function gnum(s,   a, b, n, i, k, t) {
        if (s == "" || s ~ /null/) return 0
        gsub(/\([^)]*\)/, "", s); t = 0
        n = split(s, a, ",")
        for (i = 1; i <= n; i++) if (a[i] ~ /gpu/) { k = split(a[i], b, ":"); t += b[k] + 0 }
        return t
      }
      {
        delete f
        for (i = 1; i <= NF; i++) if (index($i, "=")) { k = $i; sub(/=.*/, "", k); v = $i; sub(/^[^=]*=/, "", v); f[k] = v }
        if (f["NodeName"] == "") next
        ct = (f["CPUEfctv"] != "" ? f["CPUEfctv"] : f["CPUTot"]) + 0
        printf "SLURM_NODE|%s|%s|%s|%d|%d|%s|%d|%d|%d|%d|%d|%s\n", f["NodeName"], f["Partitions"], f["State"], f["CPUAlloc"]+0, ct, (f["CPULoad"] != "" ? f["CPULoad"] : "0"), f["AllocMem"]+0, f["RealMemory"]+0, f["FreeMem"]+0, gnum(f["GresUsed"]), gnum(f["Gres"]), f["Gres"]
      }'\''
    SJOBS=$(squeue -h -o "%i${SEP}%u${SEP}%P${SEP}%T${SEP}%M${SEP}%l${SEP}%C${SEP}%m${SEP}%b${SEP}%N${SEP}%r${SEP}%j${SEP}%Z" 2>/dev/null | tr "|" " " | tr "$SEP" "|")
    if [ -n "$SJOBS" ]; then
      printf "%s\n" "$SJOBS" | awk -F"|" '\''{if($4=="PENDING")p++; else r++} END{printf "SLURM_JOB_SUM|%d|%d\n", r+0, p+0}'\''
      printf "%s\n" "$SJOBS" | head -n 80 | sed "s/^/SLURM_JOB|/"
    fi
    if [ "$HAS_LOCAL_GPU" -eq 0 ]; then
      GPU_NODES=$(printf "%s\n" "$SNODES" | awk "/Gres=[^ ]*gpu/ { sub(/^NodeName=/, \"\", \$1); print \$1 }" | head -n 8)
      RCMD='\''nvidia-smi --query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed --format=csv,noheader,nounits 2>/dev/null | awk "{print \"G|\" \$0}"; nvidia-smi pmon -c 1 -s m 2>/dev/null | awk "!/^#/ && NF>=5 && \$2~/^[0-9]+$/ {printf \"P|%s|%s|%s|%s|%s\n\", \$1, \$2, \$3, \$4, \$NF}"'\''
      for gn in $GPU_NODES; do
        case "$gn" in
          ""|-*|*[!A-Za-z0-9._-]*) continue ;;
        esac
        (
          GOUT=$(ssh -n -o BatchMode=yes -o ConnectTimeout=2 -o ServerAliveInterval=2 -o ServerAliveCountMax=1 -- "$gn" "$RCMD" 2>/dev/null)
          if [ -n "$GOUT" ]; then
            printf "SLURM_SSH_OK|%s\n" "$gn"
            printf "%s\n" "$GOUT" | awk -v n="$gn" '\''/^G\|/{print "SGPU|" n "|" substr($0,3)} /^P\|/{print "SPMON|" n "|" substr($0,3)}'\''
          fi
        ) &
      done
      wait
    fi
  fi
fi
{
  ps -eo pid=,ppid=,user:16=,stat=,nlwp=,pcpu=,rss=,args= --sort=-rss 2>/dev/null | head -n 90
  ps -eo pid=,ppid=,user:16=,stat=,nlwp=,pcpu=,rss=,args= --sort=-pcpu 2>/dev/null | head -n 40
  if [ -n "$PMON_PIDS" ]; then
    ps -p "$PMON_PIDS" -o pid=,ppid=,user:16=,stat=,nlwp=,pcpu=,rss=,args= 2>/dev/null
  fi
} | awk '\''!seen[$1]++ && $1~/^[0-9]+$/ {
  pid=$1; ppid=$2; usr=$3; st=$4; thr=$5; cpu=$6; rss=$7
  sub(/^[ \t]+/, "")
  for (i=1; i<=7; i++) sub(/^[^ \t]+[ \t]*/, "")
  gsub(/\|/, " ", usr)
  gsub(/\037/, " ")
  printf "%s\037%s\037%s\037%s\037%s\037%s\037%s\037%s\n", pid, ppid, usr, st, thr, cpu, rss, $0
}'\'' | while IFS="$SEP" read -r pid ppid usr st thr cpu rss args; do
  comm=""
  if [ -r "/proc/$pid/comm" ]; then
    { IFS= read -r comm < "/proc/$pid/comm"; } 2>/dev/null || comm=""
  fi
  if [ -z "$comm" ]; then
    comm=${args%% *}
    comm=${comm##*/}
  fi
  cwd=$(readlink "/proc/$pid/cwd" 2>/dev/null || true)
  case "$comm" in *\|*) comm=$(printf "%s" "$comm" | tr "|" " ") ;; esac
  case "$cwd" in *\|*) cwd=$(printf "%s" "$cwd" | tr "|" " ") ;; esac
  printf "PROC2|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s\n" "$pid" "$ppid" "$usr" "$st" "$thr" "$cpu" "$rss" "$comm" "$cwd" "$args"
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

/// Validates a single SSH host/alias token (blocks option injection via leading `-`, spaces, or control chars).
pub fn is_valid_ssh_host(s: &str) -> bool {
    if s.is_empty() || s.len() > 128 || s.starts_with('-') {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':'))
}

/// Validates a direct SSH host alias or ProxyJump `head/compute` target.
pub fn is_valid_probe_target(s: &str) -> bool {
    if let Some((head, compute)) = s.split_once('/') {
        !compute.contains('/') && is_valid_ssh_host(head) && is_valid_ssh_host(compute)
    } else {
        is_valid_ssh_host(s)
    }
}

fn is_ignored_host(alias: &str) -> bool {
    if !is_valid_ssh_host(alias) {
        return true;
    }
    let lower = alias.to_ascii_lowercase();
    if lower == "localhost" || lower == "127.0.0.1" {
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
    let exe = bin.rsplit(['/', '\\']).next().unwrap_or(bin);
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
    snap.slurm = None;
    snap.command_groups.clear();
    snap.processes.clear();
    snap.top_procs.clear();
    snap.storage.clear();

    let mut gpu_pid_usage: HashMap<u32, GpuPidUsage> = HashMap::new();
    let mut raw_pmon: Vec<(u32, u32, String, u64)> = Vec::new();
    let mut raw_spmon: Vec<(String, u32, u32, String, u64, String)> = Vec::new();
    let mut raw_procs: Vec<ProcessInfo> = Vec::new();
    let mut raw_storage: Vec<StorageMount> = Vec::new();
    let mut running_cnt = 0u32;
    let mut slurm_nodes: Vec<SlurmNodeInfo> = Vec::new();
    let mut slurm_jobs: Vec<SlurmJobInfo> = Vec::new();
    let mut slurm_job_sum: Option<(u32, u32)> = None;
    let mut slurm_ssh_ok: HashSet<String> = HashSet::new();
    let mut slurm_gpu_map: HashMap<(String, u32), usize> = HashMap::new();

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
        } else if let Some(rest) = line.strip_prefix("SLURM_SSH_OK|") {
            let name = rest.trim();
            if !name.is_empty() {
                slurm_ssh_ok.insert(name.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("SGPU|") {
            // SGPU|nodename|index, name, util, mem_util, mem_used, mem_total, temp, power, limit, fan
            if let Some((node_name, csv)) = rest.split_once('|') {
                let cols: Vec<&str> = csv.split(',').map(|s| s.trim()).collect();
                if cols.len() >= 10 {
                    let dev_idx = cols[0].parse().unwrap_or(0);
                    let list_idx = snap.gpus.len();
                    slurm_gpu_map.insert((node_name.trim().to_string(), dev_idx), list_idx);
                    snap.gpus.push(GpuInfo {
                        index: list_idx as u32,
                        name: format!("{}:{}", node_name.trim(), cols[1]),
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
                }
            }
        } else if let Some(rest) = line.strip_prefix("SPMON|") {
            // SPMON|nodename|gidx|pid|kind|mem_mib|comm
            let cols: Vec<&str> = rest.split('|').collect();
            if cols.len() >= 6 {
                if let (Ok(gidx), Ok(pid)) = (cols[1].trim().parse::<u32>(), cols[2].trim().parse::<u32>()) {
                    let node_name = cols[0].trim().to_string();
                    let kind = cols[3].trim().to_string();
                    let mem_mib = cols[4].trim().parse::<u64>().unwrap_or(0);
                    let comm = cols[5].trim().to_string();
                    raw_spmon.push((node_name, gidx, pid, kind, mem_mib, comm));
                }
            }
        } else if let Some(rest) = line.strip_prefix("SLURM_NODE|") {
            // SLURM_NODE|name|part|state|cpu_alloc|cpu_tot|load|mem_alloc|mem_tot|mem_free|gpu_used|gpu_tot|gres
            let cols: Vec<&str> = rest.split('|').collect();
            if cols.len() >= 12 {
                let gres = cols.get(11).map(|s| s.trim()).unwrap_or("");
                slurm_nodes.push(SlurmNodeInfo {
                    name: cols[0].trim().to_string(),
                    partitions: cols[1].trim().to_string(),
                    state: cols[2].trim().to_string(),
                    cpu_alloc: cols[3].trim().parse().unwrap_or(0),
                    cpu_total: cols[4].trim().parse().unwrap_or(0),
                    cpu_load: cols[5].trim().parse().unwrap_or(0.0),
                    mem_alloc_mib: cols[6].trim().parse().unwrap_or(0),
                    mem_total_mib: cols[7].trim().parse().unwrap_or(0),
                    mem_free_mib: cols[8].trim().parse().unwrap_or(0),
                    gpu_used: cols[9].trim().parse().unwrap_or(0),
                    gpu_total: cols[10].trim().parse().unwrap_or(0),
                    gres: if gres == "(null)" { String::new() } else { gres.to_string() },
                    ssh_ok: false,
                });
            }
        } else if let Some(rest) = line.strip_prefix("SLURM_JOB_SUM|") {
            let cols: Vec<&str> = rest.split('|').collect();
            if cols.len() >= 2 {
                let run = cols[0].trim().parse::<u32>().unwrap_or(0);
                let pend = cols[1].trim().parse::<u32>().unwrap_or(0);
                slurm_job_sum = Some((run, pend));
            }
        } else if let Some(rest) = line.strip_prefix("SLURM_JOB|") {
            // SLURM_JOB|id|user|part|state|elapsed|limit|cpus|mem|tres|nodelist|reason|name|workdir
            let cols: Vec<&str> = rest.splitn(13, '|').collect();
            if cols.len() >= 12 {
                let raw_state = cols[3].trim();
                let short_st = match raw_state {
                    "RUNNING" => "R",
                    "PENDING" => "PD",
                    "COMPLETING" => "CG",
                    "CONFIGURING" => "CF",
                    "SUSPENDED" => "S",
                    other => &other[..other.len().min(3)],
                }
                .to_string();
                let limit_raw = cols[5].trim();
                let time_limit = if limit_raw == "UNLIMITED" {
                    "UNLIM".to_string()
                } else {
                    limit_raw.to_string()
                };
                let gpus = parse_slurm_gpu_count(cols[8].trim());
                slurm_jobs.push(SlurmJobInfo {
                    job_id: cols[0].trim().to_string(),
                    user: cols[1].trim().to_string(),
                    partition: cols[2].trim().to_string(),
                    state: short_st,
                    elapsed: cols[4].trim().to_string(),
                    time_limit,
                    cpus: cols[6].trim().parse().unwrap_or(0),
                    mem: cols[7].trim().to_string(),
                    gpus,
                    nodelist: cols[9].trim().to_string(),
                    reason: cols[10].trim().to_string(),
                    name: cols[11].trim().to_string(),
                    work_dir: cols.get(12).map(|s| s.trim().to_string()).unwrap_or_default(),
                });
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
        } else if let Some(rest) = line.strip_prefix("DF\x1f") {
            let cols: Vec<&str> = rest.splitn(6, '\x1f').collect();
            if cols.len() == 6 {
                let source = cols[0].trim();
                let fs_type = cols[1].trim();
                let total_kib = cols[2].trim().parse::<u64>().unwrap_or(0);
                let used_kib = cols[3].trim().parse::<u64>().unwrap_or(0);
                let avail_kib = cols[4].trim().parse::<u64>().unwrap_or(0);
                let mount = cols[5].trim_end_matches('\r');
                if total_kib > 0 && !is_ignored_storage_mount(mount, source, fs_type) {
                    raw_storage.push(StorageMount {
                        mount: mount.to_string(),
                        source: source.to_string(),
                        fs_type: fs_type.to_string(),
                        total_kib,
                        used_kib,
                        avail_kib,
                        used_pct: compute_storage_used_pct(used_kib, avail_kib),
                    });
                }
            }
        }
    }

    if !got_meta {
        return Err("unexpected probe output".to_string());
    }

    snap.storage = finalize_storage_mounts(raw_storage);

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
    for (node_name, gidx, pid, kind, mem_mib, comm) in raw_spmon {
        if let Some(&list_idx) = slurm_gpu_map.get(&(node_name.clone(), gidx)) {
            if let Some(gpu) = snap.gpus.get_mut(list_idx) {
                gpu.processes.push(GpuProcess {
                    pid,
                    user: node_name,
                    comm,
                    kind,
                    mem_mib,
                });
            }
        }
    }
    for g in &mut snap.gpus {
        g.processes
            .sort_by(|a, b| b.mem_mib.cmp(&a.mem_mib).then_with(|| a.pid.cmp(&b.pid)));
    }

    if snap.jump_host.is_none() && (!slurm_nodes.is_empty() || !slurm_jobs.is_empty()) {
        let mut info = SlurmClusterInfo::default();
        for n in &mut slurm_nodes {
            n.ssh_ok = slurm_ssh_ok.contains(&n.name);
            info.total_cpus = info.total_cpus.saturating_add(n.cpu_total);
            info.alloc_cpus = info.alloc_cpus.saturating_add(n.cpu_alloc);
            info.total_mem_mib = info.total_mem_mib.saturating_add(n.mem_total_mib);
            info.alloc_mem_mib = info.alloc_mem_mib.saturating_add(n.mem_alloc_mib);
            info.total_gpus = info.total_gpus.saturating_add(n.gpu_total);
            info.used_gpus = info.used_gpus.saturating_add(n.gpu_used);
            let st_up = n.state.to_ascii_uppercase();
            let unavailable = st_up.contains("DOWN")
                || st_up.contains("DRAIN")
                || st_up.contains("FAIL")
                || st_up.contains("NOT_RESP")
                || st_up.contains("MAINT")
                || st_up.contains("RESV")
                || st_up.contains("RESERVED")
                || st_up.contains("POWER_DOWN")
                || st_up.contains("PLANNED")
                || st_up.contains("INVAL");
            if !unavailable {
                info.avail_cpus = info.avail_cpus.saturating_add(n.cpu_total.saturating_sub(n.cpu_alloc));
                info.avail_mem_mib = info
                    .avail_mem_mib
                    .saturating_add(n.mem_total_mib.saturating_sub(n.mem_alloc_mib));
                info.avail_gpus = info.avail_gpus.saturating_add(n.gpu_total.saturating_sub(n.gpu_used));
            }
        }
        if let Some((run_tot, pend_tot)) = slurm_job_sum {
            info.running_jobs = run_tot;
            info.pending_jobs = pend_tot;
        } else {
            for job in &slurm_jobs {
                if job.state == "PD" {
                    info.pending_jobs += 1;
                } else {
                    info.running_jobs += 1;
                }
            }
        }
        info.nodes = slurm_nodes;
        info.jobs = slurm_jobs;
        snap.slurm = Some(info);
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
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let target_token = if existing.jump_host.is_some() {
        existing.target.as_str()
    } else {
        alias
    };
    if !is_valid_ssh_host(target_token)
        || existing
            .jump_host
            .as_deref()
            .is_some_and(|j| !is_valid_ssh_host(j))
    {
        snap.updated_ms = now_ms;
        snap.status = "offline".to_string();
        snap.error = Some("invalid SSH host token".to_string());
        return snap;
    }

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
        "ServerAliveInterval=2",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "LogLevel=ERROR",
    ]);
    if let Some(cfg) = ssh_config {
        cmd.arg("-F").arg(cfg);
    }
    if let Some(ref jump) = existing.jump_host {
        cmd.arg("-J").arg(jump);
    }
    cmd.arg("--").arg(target_token).arg(REMOTE_PROBE_SCRIPT);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match cmd.spawn() {
        Ok(mut child) => {
            let mut out_pipe = child.stdout.take();
            let mut err_pipe = child.stderr.take();
            let out_h = thread::Builder::new()
                .name("ncue-ssh-out".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    let mut buf = Vec::new();
                    if let Some(ref mut p) = out_pipe {
                        let _ = p.read_to_end(&mut buf);
                    }
                    buf
                })
                .ok();
            let err_h = thread::Builder::new()
                .name("ncue-ssh-err".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    let mut buf = Vec::new();
                    if let Some(ref mut p) = err_pipe {
                        let _ = p.read_to_end(&mut buf);
                    }
                    buf
                })
                .ok();

            let deadline = Instant::now() + Duration::from_secs(6);
            let mut timed_out = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            timed_out = true;
                            let _ = child.kill();
                            let _ = child.wait();
                            break None;
                        }
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                }
            };
            let stdout_bytes = out_h.and_then(|h| h.join().ok()).unwrap_or_default();
            let stderr_bytes = err_h.and_then(|h| h.join().ok()).unwrap_or_default();

            snap.latency_ms = started.elapsed().as_millis() as u64;
            snap.updated_ms = now_ms;
            if timed_out {
                snap.status = "offline".to_string();
                snap.error = Some("probe timed out after 6s".to_string());
            } else if let Some(st) = status {
                if st.success() {
                    let stdout = String::from_utf8_lossy(&stdout_bytes);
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
                    let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                    snap.error = Some(if stderr.is_empty() {
                        format!("ssh exited {st}")
                    } else {
                        stderr.chars().take(120).collect()
                    });
                }
            } else {
                snap.status = "offline".to_string();
                snap.error = Some("ssh wait failed".to_string());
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

    /// Ensures an ad-hoc CLI host (`ncue ssh <HOST>`) or ProxyJump target (`<head>/<node>`)
    /// is registered in the node map when valid.
    pub fn ensure_host(&self, target: &str) -> bool {
        if !is_valid_probe_target(target) {
            return false;
        }
        if let Some((jump, compute)) = target.split_once('/') {
            self.ensure_jump_node(jump, compute);
            return true;
        }
        let mut map = self.nodes.lock().unwrap();
        map.entry(target.to_string()).or_insert_with(|| {
            RemoteNodeSnapshot::new_idle(
                &SshHostConfig {
                    alias: target.to_string(),
                    hostname: None,
                    user: None,
                    port: None,
                    source: "cli".to_string(),
                },
                0,
            )
        });
        true
    }

    /// Checks whether a Web `/api/probe` request targets an already-discovered SSH host
    /// or a Slurm compute node belonging to a discovered head host.
    pub fn is_allowed_web_probe(&self, target: &str) -> bool {
        if !is_valid_probe_target(target) {
            return false;
        }
        let map = self.nodes.lock().unwrap();
        if map.contains_key(target) {
            return true;
        }
        if let Some((head, compute)) = target.split_once('/') {
            if let Some(head_snap) = map.get(head) {
                if let Some(ref sl) = head_snap.slurm {
                    if sl.nodes.iter().any(|n| n.name == compute) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Ensures a dynamic ProxyJump node (`<jump_host>/<compute_node>`) exists in the
    /// node map and returns its canonical alias.
    pub fn ensure_jump_node(&self, jump_host: &str, compute_node: &str) -> String {
        let alias = format!("{jump_host}/{compute_node}");
        if !is_valid_ssh_host(jump_host) || !is_valid_ssh_host(compute_node) {
            return alias;
        }
        let mut map = self.nodes.lock().unwrap();
        map.entry(alias.clone())
            .or_insert_with(|| RemoteNodeSnapshot::new_jump(jump_host, compute_node));
        alias
    }

    pub fn probe_one_async(&self, alias: &str) {
        if !is_valid_probe_target(alias) {
            return;
        }
        if let Some((jump, target)) = alias.split_once('/') {
            self.ensure_jump_node(jump, target);
        }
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
            map.values()
                .filter(|n| n.jump_host.is_none())
                .map(|n| n.alias.clone())
                .collect()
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
                .filter(|n| n.jump_host.is_none() && (all || n.active_sessions > 0 || n.source == "cli"))
                .map(|n| n.alias.clone())
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let workers = targets.len().min(8);
        let mut buckets: Vec<Vec<String>> = vec![Vec::new(); workers];
        for (i, t) in targets.into_iter().enumerate() {
            buckets[i % workers].push(t);
        }
        let mut handles = Vec::new();
        for bucket in buckets {
            let nodes = Arc::clone(&self.nodes);
            let in_flight = Arc::clone(&self.in_flight);
            let ssh_config = self.ssh_config.clone();
            if let Ok(h) = thread::Builder::new()
                .name("ncue-ssh-blk".into())
                .stack_size(512 * 1024)
                .spawn(move || {
                    for alias in bucket {
                        let existing = {
                            let map = nodes.lock().unwrap();
                            let Some(v) = map.get(&alias) else { continue };
                            let mut fl = in_flight.lock().unwrap();
                            if !fl.insert(alias.clone()) {
                                continue;
                            }
                            v.clone()
                        };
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

fn parse_slurm_gpu_count(tres: &str) -> u32 {
    let mut total = 0u32;
    for part in tres.split(',') {
        let p = part.trim();
        if p.to_ascii_lowercase().contains("gpu") {
            let clean = p.split('(').next().unwrap_or(p);
            if let Some(last) = clean.rsplit(':').next() {
                if let Ok(n) = last.parse::<u32>() {
                    total = total.saturating_add(n);
                }
            }
        }
    }
    total
}

/// Extracts the first concrete node name from a Slurm nodelist (e.g. `node1`, `node[01-04]`, `a,b`).
pub fn first_slurm_node(nodelist: &str) -> Option<String> {
    let s = nodelist.trim();
    if s.is_empty() || s.starts_with('(') || s == "N/A" {
        return None;
    }
    let first = s.split(',').next()?.trim();
    if let Some((prefix, rest)) = first.split_once('[') {
        let inner = rest.split(']').next()?;
        let item = inner.split(',').next()?.split('-').next()?;
        if !prefix.is_empty() && !item.is_empty() {
            return Some(format!("{prefix}{item}"));
        }
    }
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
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
            "alice@compute01",
            "htop",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(extract_ssh_target(&argv).as_deref(), Some("compute01"));

        let win_argv: Vec<String> = ["C:\\Windows\\System32\\OpenSSH\\ssh.exe", "node-01"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&win_argv).as_deref(), Some("node-01"));

        let git_argv: Vec<String> = ["ssh", "git@github.com", "git-upload-pack", "repo"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(extract_ssh_target(&git_argv), None);

        // Option injection defense
        assert!(!is_valid_ssh_host("-oProxyCommand=id"));
        assert!(!is_valid_probe_target("head/-oProxyCommand=id"));
        assert!(!is_valid_probe_target("head/node;rm"));
        assert!(is_valid_probe_target("head-01/gpu-a"));
    }

    #[test]
    fn parses_remote_probe_v2_with_pmon_and_tree_fields() {
        let cfg = SshHostConfig {
            alias: "node-01".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = "\
META2|worker-01|5.15.0|86400|2.35|1.90|1.50|42.5|16384000|65536000|49152000|8000000|1000|4000000|64
GPU|0, NVIDIA RTX 3090, 91, 80, 24000, 24576, 68, 245.5, 350.0, 50
PMON|0|999|C|23900
PROC2|999|100|alice|Ssl|8|88.2|8192000|infer-srv|/workspace|infer-srv serve --port 8000
PROC2|100|1|alice|Ss|1|0.1|12000|bash|/home/alice|bash
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        assert_eq!(snap.hostname, "worker-01");
        assert_eq!(snap.cpu_pct, 42.5);
        assert_eq!(snap.cpu_count, 64);
        assert_eq!(snap.gpus.len(), 1);
        assert_eq!(snap.gpus[0].processes.len(), 1);
        assert_eq!(snap.gpus[0].processes[0].comm, "infer-srv");
        assert_eq!(snap.command_groups.len(), 2);
        assert_eq!(snap.command_groups[0].name, "infer-srv");
        assert_eq!(snap.command_groups[0].gpu_mem_mib, 23900);
        assert_eq!(snap.command_groups[0].gpu_kind, "C");
        assert_eq!(snap.command_groups[0].sample_cwd, "/workspace");
        assert_eq!(snap.processes[0].ppid, 100);
        assert!(snap.as_local_view().cpu_cores_pct.is_empty());
    }

    #[test]
    fn parses_slurm_cluster_nodes_jobs_and_remote_gpus() {
        let cfg = SshHostConfig {
            alias: "head-01".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = "\
META2|head-01|6.8.0|10000|0.10|0.15|0.20|1.2|4000000|256000000|252000000|1000000|0|0|32
SLURM_NODE|gpu-a|gpu|MIXED|8|40|0.93|98304|118000|51594|1|1|gpu:a6000:1
SLURM_NODE|cpu-a|compute|IDLE|0|48|0.02|0|225000|180000|0|0|(null)
SLURM_JOB|1872|alice|gpu|RUNNING|1:16:40|12:00:00|8|96G|gres/gpu:a6000:1|gpu-a|None|train_srv|/home/alice/proj
SLURM_JOB|1873|bob|compute|PENDING|0:00|UNLIMITED|16|64G|N/A||Resources|eval_run|/home/bob
SLURM_SSH_OK|gpu-a
SGPU|gpu-a|0, NVIDIA RTX A6000, 95, 82, 47800, 49140, 84, 290.5, 300.0, 60
SPMON|gpu-a|0|70083|C|47600|python
PROC2|100|1|root|Ss|1|0.1|12000|sshd|/root|/usr/sbin/sshd
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        let slurm = snap.slurm.as_ref().expect("slurm parsed");
        assert_eq!(slurm.nodes.len(), 2);
        assert_eq!(slurm.nodes[0].name, "gpu-a");
        assert!(slurm.nodes[0].ssh_ok);
        assert!(!slurm.nodes[1].ssh_ok);
        assert_eq!(slurm.total_cpus, 88);
        assert_eq!(slurm.alloc_cpus, 8);
        assert_eq!(slurm.avail_cpus, 80);
        assert_eq!(slurm.total_gpus, 1);
        assert_eq!(slurm.used_gpus, 1);
        assert_eq!(slurm.running_jobs, 1);
        assert_eq!(slurm.pending_jobs, 1);
        assert_eq!(slurm.jobs[0].gpus, 1);
        assert_eq!(slurm.jobs[0].state, "R");
        assert_eq!(slurm.jobs[1].state, "PD");
        assert_eq!(slurm.jobs[1].time_limit, "UNLIM");
        assert_eq!(snap.gpus.len(), 1);
        assert_eq!(snap.gpus[0].name, "gpu-a:NVIDIA RTX A6000");
        assert_eq!(snap.gpus[0].processes.len(), 1);
        assert_eq!(snap.gpus[0].processes[0].pid, 70083);
        assert_eq!(first_slurm_node("node[01-04]").as_deref(), Some("node01"));
        assert_eq!(first_slurm_node("(Resources)"), None);
    }

    #[test]
    fn parses_proc2_with_spaces_in_comm_and_pipes_in_cmdline() {
        let cfg = SshHostConfig {
            alias: "node-02".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 0);
        let payload = "\
META2|worker-02|6.8.0|1200|0.50|0.40|0.30|10.0|4000000|16000000|12000000|1000000|0|0|16
PROC2|4242|100|alice|Sl|12|5.2|512000|Web Content|/home/alice/my dir|/usr/lib/firefox/firefox -contentproc | cat
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        assert_eq!(snap.processes.len(), 1);
        let p = &snap.processes[0];
        assert_eq!(p.pid, 4242);
        assert_eq!(p.ppid, 100);
        assert_eq!(p.user, "alice");
        assert_eq!(p.threads, 12);
        assert_eq!(p.rss_kib, 512000);
        assert_eq!(p.comm, "Web Content");
        assert_eq!(p.cwd, "/home/alice/my dir");
        assert_eq!(p.cmdline, "/usr/lib/firefox/firefox -contentproc | cat");
    }

    #[test]
    fn slurm_job_sum_overrides_truncated_job_list_totals() {
        let cfg = SshHostConfig {
            alias: "head-02".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = "\
META2|head-02|6.8.0|10000|0.10|0.10|0.10|1.0|1000000|64000000|63000000|0|0|0|16
SLURM_NODE|cpu-01|compute|IDLE|0|32|0.01|0|128000|120000|0|0|(null)
SLURM_JOB_SUM|120|45
SLURM_JOB|101|alice|compute|RUNNING|0:10:00|1:00:00|4|8G|N/A|cpu-01|None|job_a|/home/alice
SLURM_JOB|102|bob|compute|PENDING|0:00|1:00:00|8|16G|N/A||Resources|job_b|/home/bob
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        let slurm = snap.slurm.as_ref().expect("slurm parsed");
        assert_eq!(slurm.jobs.len(), 2);
        assert_eq!(slurm.running_jobs, 120);
        assert_eq!(slurm.pending_jobs, 45);
    }

    #[test]
    fn slurm_avail_excludes_maint_resv_power_down_planned_inval() {
        let cfg = SshHostConfig {
            alias: "head-03".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 0);
        let payload = "\
META2|head-03|6.8.0|10000|0.10|0.10|0.10|1.0|1000000|64000000|63000000|0|0|0|16
SLURM_NODE|ok-node|gpu|MIXED|8|32|1.0|32000|128000|96000|1|4|gpu:4
SLURM_NODE|maint-node|gpu|IDLE+MAINT|0|32|0.0|0|128000|128000|0|4|gpu:4
SLURM_NODE|resv-node|gpu|IDLE+RESERVED|0|32|0.0|0|128000|128000|0|4|gpu:4
SLURM_NODE|resv2-node|gpu|RESV|0|16|0.0|0|64000|64000|0|2|gpu:2
SLURM_NODE|pdown-node|gpu|IDLE~POWER_DOWN|0|16|0.0|0|64000|64000|0|2|gpu:2
SLURM_NODE|plan-node|gpu|PLANNED|0|16|0.0|0|64000|64000|0|2|gpu:2
SLURM_NODE|inval-node|gpu|INVAL|0|16|0.0|0|64000|64000|0|2|gpu:2
";
        parse_remote_probe_output(payload, &mut snap).expect("ok");
        let slurm = snap.slurm.as_ref().expect("slurm parsed");
        assert_eq!(slurm.total_cpus, 160);
        assert_eq!(slurm.total_gpus, 20);
        // Only ok-node (32-8=24 CPUs, 128000-32000=96000 MiB, 4-1=3 GPUs) is available
        assert_eq!(slurm.avail_cpus, 24);
        assert_eq!(slurm.avail_mem_mib, 96_000);
        assert_eq!(slurm.avail_gpus, 3);
    }

    #[test]
    fn parses_remote_df_storage_filters_dedups_and_passes_through_local_view() {
        let cfg = SshHostConfig {
            alias: "storage-node".into(),
            hostname: None,
            user: None,
            port: None,
            source: "config".into(),
        };
        let mut snap = RemoteNodeSnapshot::new_idle(&cfg, 1);
        let payload = concat!(
            "META2|storage-01|6.8.0|10000|0.10|0.10|0.10|2.0|1000000|64000000|63000000|0|0|0|16\n",
            "DF\x1ftmpfs\x1ftmpfs\x1f6573856\x1f5220\x1f6568636\x1f/run\n",
            "DF\x1fdemo.AppImage\x1ffuse.demo.AppImage\x1f343808\x1f343808\x1f0\x1f/tmp/.mount_demo-abc\n",
            "DF\x1f/dev/loop0\x1fsquashfs\x1f100000\x1f100000\x1f0\x1f/snap/core22/1\n",
            "DF\x1f/dev/nvme0n1p2\x1fext4\x1f500000000\x1f200000000\x1f275000000\x1f/var/snap/host-bind\n",
            "DF\x1f/dev/nvme0n1p2\x1fext4\x1f500000000\x1f200000000\x1f275000000\x1f/\n",
            "DF\x1f/dev/sda1\x1fxfs\x1f8000000000\x1f4000000000\x1f4000000000\x1f/data\n",
            "DF\x1f10.0.0.5:/shared\x1fnfs4\x1f20000000000\x1f5000000000\x1f15000000000\x1f/mnt/team share\n",
            "DF\x1f/dev/sdb1\x1fext4\x1f0\x1f0\x1f0\x1f/mnt/empty\n",
        );
        parse_remote_probe_output(payload, &mut snap).expect("ok");

        let mounts: Vec<&str> = snap.storage.iter().map(|m| m.mount.as_str()).collect();
        assert_eq!(mounts, vec!["/", "/data", "/mnt/team share"]);
        assert_eq!(snap.storage[0].fs_type, "ext4");
        assert!((snap.storage[0].used_pct - (200_000_000.0 * 100.0 / 475_000_000.0) as f32).abs() < 1e-3);
        assert_eq!(snap.storage[1].total_kib, 8_000_000_000);
        assert_eq!(snap.storage[1].used_pct, 50.0);
        assert_eq!(snap.storage[2].mount, "/mnt/team share");
        assert_eq!(snap.storage[2].source, "10.0.0.5:/shared");

        let local_view = snap.as_local_view();
        assert_eq!(local_view.storage.len(), 3);
        assert_eq!(local_view.storage[2].mount, "/mnt/team share");

        let mut j = Json::with_capacity(512);
        snap.write_json(&mut j);
        let json = j.finish();
        assert!(json.contains("\"storage\":[{"), "json: {json}");
        assert!(json.contains("\"mount\":\"/mnt/team share\""), "json: {json}");
    }
}
