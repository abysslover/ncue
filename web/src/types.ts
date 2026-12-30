export interface MemInfo {
  total_kib: number;
  used_kib: number;
  available_kib: number;
  cached_kib: number;
  buffers_kib: number;
  swap_total_kib: number;
  swap_used_kib: number;
}

export interface CommandGroup {
  name: string;
  count: number;
  rss_kib: number;
  swap_kib: number;
  mem_pct: number;
  cpu_pct: number;
  gpu_mem_mib: number;
  gpu_kind: string;
  gpu_devs: string;
  top_pid: number;
  sample_cmd: string;
  sample_cwd: string;
}

export interface ProcessInfo {
  pid: number;
  ppid: number;
  user: string;
  comm: string;
  cmdline: string;
  cwd: string;
  state: string;
  threads: number;
  rss_kib: number;
  swap_kib: number;
  mem_pct: number;
  cpu_pct: number;
  gpu_mem_mib: number;
  gpu_kind: string;
  gpu_devs: string;
}

export interface StorageMount {
  mount: string;
  source: string;
  fs_type: string;
  total_kib: number;
  used_kib: number;
  avail_kib: number;
  used_pct: number;
}

export interface LocalSnapshot {
  hostname: string;
  kernel: string;
  cpu_model?: string;
  uptime_sec: number;
  load_1: number;
  load_5: number;
  load_15: number;
  cpu_total_pct: number;
  cpu_cores_pct: number[];
  mem: MemInfo;
  proc_total: number;
  proc_running: number;
  command_groups: CommandGroup[];
  processes: ProcessInfo[];
  storage?: StorageMount[];
}

export interface GpuProcess {
  pid: number;
  user: string;
  comm: string;
  kind: string;
  mem_mib: number;
}

export interface GpuInfo {
  index: number;
  name: string;
  util_pct: number;
  mem_util_pct: number;
  mem_used_mib: number;
  mem_total_mib: number;
  temp_c: number;
  power_w: number;
  power_limit_w: number;
  fan_pct: number | null;
  processes: GpuProcess[];
}

export interface RemoteGpuInfo {
  index: number;
  name: string;
  util_pct: number;
  mem_used_mib: number;
  mem_total_mib: number;
  temp_c: number;
  power_w: number;
  power_limit_w: number;
}

export interface RemoteProcInfo {
  pid: number;
  user: string;
  cpu_pct: number;
  rss_kib: number;
  comm: string;
  cmdline: string;
}

export interface SlurmNodeInfo {
  name: string;
  partitions: string;
  state: string;
  cpu_alloc: number;
  cpu_total: number;
  cpu_load: number;
  mem_alloc_mib: number;
  mem_total_mib: number;
  mem_free_mib: number;
  gpu_used: number;
  gpu_total: number;
  gres: string;
  ssh_ok: boolean;
}

export interface SlurmJobInfo {
  job_id: string;
  name: string;
  user: string;
  partition: string;
  state: string;
  elapsed: string;
  time_limit: string;
  cpus: number;
  mem: string;
  gpus: number;
  nodelist: string;
  reason: string;
  work_dir: string;
}

export interface SlurmClusterInfo {
  total_cpus: number;
  alloc_cpus: number;
  avail_cpus: number;
  total_mem_mib: number;
  alloc_mem_mib: number;
  avail_mem_mib: number;
  total_gpus: number;
  used_gpus: number;
  avail_gpus: number;
  running_jobs: number;
  pending_jobs: number;
  nodes: SlurmNodeInfo[];
  jobs: SlurmJobInfo[];
}

export interface RemoteNodeSnapshot {
  alias: string;
  target: string;
  jump_host: string | null;
  user: string | null;
  source: string;
  active_sessions: number;
  status: "idle" | "probing" | "online" | "offline" | string;
  latency_ms: number;
  hostname: string;
  kernel: string;
  cpu_model?: string;
  uptime_sec: number;
  load_1: number;
  load_5: number;
  load_15: number;
  cpu_pct: number;
  cpu_count: number;
  mem_used_kib: number;
  mem_total_kib: number;
  mem_available_kib: number;
  mem_cached_kib: number;
  swap_used_kib: number;
  swap_total_kib: number;
  proc_total: number;
  proc_running: number;
  gpus: GpuInfo[];
  slurm: SlurmClusterInfo | null;
  command_groups: CommandGroup[];
  processes: ProcessInfo[];
  top_procs: RemoteProcInfo[];
  storage?: StorageMount[];
  error: string | null;
  updated_ms: number;
}

export interface DashboardSnapshot {
  ts: number;
  interval_ms: number;
  self_rss_kib: number;
  local: LocalSnapshot;
  gpus: GpuInfo[];
  nodes: RemoteNodeSnapshot[];
}

export type SortKey = "mem" | "cpu" | "gpu" | "pid";
export type ProcViewMode = "tree" | "flat" | "storage";
