use std::collections::HashMap;
use std::env;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Instant;

use crate::gpu::GpuPidUsage;
use crate::procfs::{
    build_command_groups, clean_cpu_model, compute_storage_used_pct, select_top_processes,
    LocalSnapshot, MemInfo, ProcessInfo, StorageMount,
};

type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;
type NtStatus = i32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const TH32CS_SNAPPROCESS: Dword = 0x0000_0002;
const PROCESS_QUERY_LIMITED_INFORMATION: Dword = 0x1000;
const PROCESS_VM_READ: Dword = 0x0010;
const TOKEN_QUERY: Dword = 0x0008;
const TOKEN_USER_CLASS: Dword = 1;
const MAX_PATH: usize = 260;
const DRIVE_REMOVABLE: Dword = 2;
const DRIVE_FIXED: Dword = 3;
const DRIVE_REMOTE: Dword = 4;
const STORAGE_REFRESH_SECS: u64 = 10;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn as_u64(self) -> u64 {
        ((self.high as u64) << 32) | (self.low as u64)
    }
}

#[repr(C)]
struct MemoryStatusEx {
    dw_length: Dword,
    dw_memory_load: Dword,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[repr(C)]
struct SystemInfo {
    oem_id: Dword,
    page_size: Dword,
    min_app_addr: *mut c_void,
    max_app_addr: *mut c_void,
    active_proc_mask: usize,
    number_of_processors: Dword,
    processor_type: Dword,
    alloc_granularity: Dword,
    processor_level: u16,
    processor_revision: u16,
}

#[repr(C)]
struct ProcessEntry32W {
    dw_size: Dword,
    cnt_usage: Dword,
    th32_process_id: Dword,
    th32_default_heap_id: usize,
    th32_module_id: Dword,
    cnt_threads: Dword,
    th32_parent_process_id: Dword,
    pc_pri_class_base: i32,
    dw_flags: Dword,
    sz_exe_file: [u16; MAX_PATH],
}

#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCounters {
    cb: Dword,
    page_fault_count: Dword,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[repr(C)]
struct ProcessBasicInformation {
    reserved1: *mut c_void,
    peb_base_address: *mut c_void,
    reserved2: [*mut c_void; 2],
    unique_process_id: usize,
    reserved3: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: u64, // 64-bit pointer in target x64 process
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemProcessorPerformanceInformation {
    idle_time: i64,
    kernel_time: i64,
    user_time: i64,
    dpc_time: i64,
    interrupt_time: i64,
    interrupt_count: u32,
}

#[repr(C)]
struct OsVersionInfoW {
    dw_os_version_info_size: Dword,
    dw_major_version: Dword,
    dw_minor_version: Dword,
    dw_build_number: Dword,
    dw_platform_id: Dword,
    sz_csd_version: [u16; 128],
}

#[repr(C)]
struct SidAndAttributes {
    sid: *mut c_void,
    attributes: Dword,
}

#[repr(C)]
struct TokenUser {
    user: SidAndAttributes,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn GetTickCount64() -> u64;
    fn GetSystemInfo(lp_system_info: *mut SystemInfo);
    fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> Bool;
    fn GetSystemTimes(
        lp_idle_time: *mut FileTime,
        lp_kernel_time: *mut FileTime,
        lp_user_time: *mut FileTime,
    ) -> Bool;
    fn CreateToolhelp32Snapshot(dw_flags: Dword, th32_process_id: Dword) -> Handle;
    fn Process32FirstW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> Bool;
    fn Process32NextW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> Bool;
    fn OpenProcess(dw_desired_access: Dword, b_inherit_handle: Bool, dw_process_id: Dword) -> Handle;
    fn CloseHandle(h_object: Handle) -> Bool;
    fn GetProcessTimes(
        h_process: Handle,
        lp_creation_time: *mut FileTime,
        lp_exit_time: *mut FileTime,
        lp_kernel_time: *mut FileTime,
        lp_user_time: *mut FileTime,
    ) -> Bool;
    fn QueryFullProcessImageNameW(
        h_process: Handle,
        dw_flags: Dword,
        lp_exe_name: *mut u16,
        lpdw_size: *mut Dword,
    ) -> Bool;
    fn ReadProcessMemory(
        h_process: Handle,
        lp_base_address: *const c_void,
        lp_buffer: *mut c_void,
        n_size: usize,
        lp_number_of_bytes_read: *mut usize,
    ) -> Bool;
    fn K32GetProcessMemoryInfo(
        h_process: Handle,
        ppsmem_counters: *mut ProcessMemoryCounters,
        cb: Dword,
    ) -> Bool;
    fn GetLogicalDriveStringsW(n_buffer_length: Dword, lp_buffer: *mut u16) -> Dword;
    fn GetDriveTypeW(lp_root_path_name: *const u16) -> Dword;
    fn GetDiskFreeSpaceExW(
        lp_directory_name: *const u16,
        lp_free_bytes_available_to_caller: *mut u64,
        lp_total_number_of_bytes: *mut u64,
        lp_total_number_of_free_bytes: *mut u64,
    ) -> Bool;
    fn GetVolumeInformationW(
        lp_root_path_name: *const u16,
        lp_volume_name_buffer: *mut u16,
        n_volume_name_size: Dword,
        lp_volume_serial_number: *mut Dword,
        lp_maximum_component_length: *mut Dword,
        lp_file_system_flags: *mut Dword,
        lp_file_system_name_buffer: *mut u16,
        n_file_system_name_size: Dword,
    ) -> Bool;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(
        process_handle: Handle,
        desired_access: Dword,
        token_handle: *mut Handle,
    ) -> Bool;
    fn GetTokenInformation(
        token_handle: Handle,
        token_information_class: Dword,
        token_information: *mut c_void,
        token_information_length: Dword,
        return_length: *mut Dword,
    ) -> Bool;
    fn LookupAccountSidW(
        lp_system_name: *const u16,
        sid: *mut c_void,
        name: *mut u16,
        cch_name: *mut Dword,
        referenced_domain_name: *mut u16,
        cch_referenced_domain_name: *mut Dword,
        pe_use: *mut Dword,
    ) -> Bool;
    fn RegGetValueW(
        hkey: Handle,
        lp_sub_key: *const u16,
        lp_value: *const u16,
        dw_flags: Dword,
        pdw_type: *mut Dword,
        pv_data: *mut c_void,
        pcb_data: *mut Dword,
    ) -> i32;
}

fn read_windows_cpu_model() -> String {
    const HKEY_LOCAL_MACHINE: Handle = 0x8000_0002usize as Handle;
    const RRF_RT_REG_SZ: Dword = 0x0000_0002;
    let sub_key: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "ProcessorNameString\0".encode_utf16().collect();
    let mut buf = [0u16; 256];
    let mut cb_data = (buf.len() * 2) as Dword;
    let mut reg_type: Dword = 0;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            sub_key.as_ptr(),
            val_name.as_ptr(),
            RRF_RT_REG_SZ,
            &mut reg_type,
            buf.as_mut_ptr() as *mut c_void,
            &mut cb_data,
        )
    };
    if rc == 0 && cb_data >= 2 {
        let len = (cb_data as usize / 2).min(buf.len());
        let nul = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
        let raw = String::from_utf16_lossy(&buf[..nul]);
        let cleaned = clean_cpu_model(&raw);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    env::var("PROCESSOR_IDENTIFIER")
        .map(|s| clean_cpu_model(&s))
        .unwrap_or_default()
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        process_handle: Handle,
        process_information_class: Dword,
        process_information: *mut c_void,
        process_information_length: Dword,
        return_length: *mut Dword,
    ) -> NtStatus;
    fn NtQuerySystemInformation(
        system_information_class: Dword,
        system_information: *mut c_void,
        system_information_length: Dword,
        return_length: *mut Dword,
    ) -> NtStatus;
    fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> NtStatus;
}

#[derive(Clone, Copy, Default)]
struct SysCpuSample {
    idle: u64,
    total: u64,
}

#[derive(Clone, Copy, Default)]
struct CoreSample {
    idle: u64,
    total: u64,
}

pub struct ProcCollector {
    hostname: String,
    kernel: String,
    cpu_model: String,
    num_cpus: usize,
    prev_sys_cpu: Option<SysCpuSample>,
    prev_cores: Vec<CoreSample>,
    prev_proc_ticks: HashMap<u32, u64>,
    prev_instant: Option<Instant>,
    user_cache: HashMap<u32, String>,
    cached_storage: Vec<StorageMount>,
    storage_refreshed_at: Option<Instant>,
    defer_initial_details: bool,
}

impl ProcCollector {
    pub fn new() -> Self {
        let mut si = SystemInfo {
            oem_id: 0,
            page_size: 4096,
            min_app_addr: std::ptr::null_mut(),
            max_app_addr: std::ptr::null_mut(),
            active_proc_mask: 0,
            number_of_processors: 1,
            processor_type: 0,
            alloc_granularity: 0,
            processor_level: 0,
            processor_revision: 0,
        };
        unsafe { GetSystemInfo(&mut si) };
        let num_cpus = (si.number_of_processors as usize).max(1);

        let hostname = env::var("COMPUTERNAME")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "windows".to_string());

        let mut ver = OsVersionInfoW {
            dw_os_version_info_size: std::mem::size_of::<OsVersionInfoW>() as Dword,
            dw_major_version: 0,
            dw_minor_version: 0,
            dw_build_number: 0,
            dw_platform_id: 0,
            sz_csd_version: [0; 128],
        };
        let kernel = if unsafe { RtlGetVersion(&mut ver) } == 0 {
            let win_label = if ver.dw_major_version == 10 && ver.dw_build_number >= 22000 {
                "Win11"
            } else {
                "Win"
            };
            format!(
                "{win_label} {}.{}.{}",
                ver.dw_major_version, ver.dw_minor_version, ver.dw_build_number
            )
        } else {
            "Windows".to_string()
        };

        Self {
            hostname,
            kernel,
            cpu_model: read_windows_cpu_model(),
            num_cpus,
            prev_sys_cpu: None,
            prev_cores: Vec::new(),
            prev_proc_ticks: HashMap::with_capacity(512),
            prev_instant: None,
            user_cache: HashMap::with_capacity(256),
            cached_storage: Vec::new(),
            storage_refreshed_at: None,
            defer_initial_details: false,
        }
    }

    /// Skips slow per-process PEB/SID lookups on the very next `sample` so the
    /// first GUI or `--embed` frame paints immediately; the follow-up tick fills them in.
    pub fn defer_initial_details(&mut self) {
        self.defer_initial_details = true;
    }

    /// Collects a non-blocking initial snapshot in a single process pass while priming
    /// CPU baselines for the follow-up sample. Skips PEB/SID lookups and volume queries
    /// so the first frame paints immediately without blocking on a prime sleep.
    pub fn sample_fast_initial(&mut self) -> LocalSnapshot {
        let now = Instant::now();
        self.prev_sys_cpu = read_sys_cpu();
        self.prev_cores = read_core_cpu(self.num_cpus);
        let cpu_cores_pct = vec![0.0; self.num_cpus];
        let mem = read_meminfo();
        let uptime_sec = unsafe { GetTickCount64() } / 1000;

        let empty_gpu = HashMap::new();
        let (mut all_procs, new_ticks, proc_total, proc_running) =
            self.scan_processes(1.0, mem.total_kib, &empty_gpu, true);
        self.prev_proc_ticks = new_ticks;
        self.prev_instant = Some(now);

        let command_groups = build_command_groups(&all_procs, mem.total_kib, 20);
        let processes = select_top_processes(&mut all_procs, 180);

        LocalSnapshot {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            cpu_model: self.cpu_model.clone(),
            uptime_sec,
            load_1: 0.0,
            load_5: 0.0,
            load_15: 0.0,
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
        self.prev_sys_cpu = read_sys_cpu();
        self.prev_cores = read_core_cpu(self.num_cpus);
        self.prev_proc_ticks = read_all_proc_ticks();
        self.prev_instant = Some(Instant::now());
    }

    pub fn sample(&mut self, gpu_pid_usage: &HashMap<u32, GpuPidUsage>) -> LocalSnapshot {
        let now = Instant::now();
        let elapsed_sec = self
            .prev_instant
            .map(|p| now.duration_since(p).as_secs_f64().max(0.05))
            .unwrap_or(1.0);

        let curr_sys = read_sys_cpu();
        let cpu_total_pct = match (self.prev_sys_cpu, curr_sys) {
            (Some(p), Some(c)) => sys_delta_pct(p, c),
            _ => 0.0,
        };
        self.prev_sys_cpu = curr_sys;

        let curr_cores = read_core_cpu(self.num_cpus);
        let mut cpu_cores_pct = Vec::with_capacity(self.num_cpus);
        if !curr_cores.is_empty() && curr_cores.len() == self.prev_cores.len() {
            for (p, c) in self.prev_cores.iter().zip(curr_cores.iter()) {
                let dt = c.total.saturating_sub(p.total);
                let di = c.idle.saturating_sub(p.idle);
                let pct = if dt > 0 {
                    ((dt.saturating_sub(di) as f64 / dt as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                cpu_cores_pct.push(pct);
            }
        } else {
            cpu_cores_pct.resize(self.num_cpus, cpu_total_pct);
        }
        self.prev_cores = curr_cores;

        let mem = read_meminfo();
        let uptime_sec = unsafe { GetTickCount64() } / 1000;

        let fast_first = std::mem::replace(&mut self.defer_initial_details, false);
        let (mut all_procs, new_ticks, proc_total, proc_running) =
            self.scan_processes(elapsed_sec, mem.total_kib, gpu_pid_usage, fast_first);
        self.prev_proc_ticks = new_ticks;
        self.prev_instant = Some(now);

        // Synthetic 1m load estimate on Windows (ratio of active CPU * cores)
        let load_est = (cpu_total_pct / 100.0) * (self.num_cpus as f64);

        let command_groups = build_command_groups(&all_procs, mem.total_kib, 20);
        let processes = select_top_processes(&mut all_procs, 180);

        let need_storage = self
            .storage_refreshed_at
            .is_none_or(|t| now.duration_since(t).as_secs() >= STORAGE_REFRESH_SECS);
        if need_storage {
            self.cached_storage = read_windows_storage_mounts();
            self.storage_refreshed_at = Some(now);
        }

        LocalSnapshot {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            cpu_model: self.cpu_model.clone(),
            uptime_sec,
            load_1: load_est,
            load_5: load_est,
            load_15: load_est,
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
        &mut self,
        elapsed_sec: f64,
        mem_total_kib: u64,
        gpu_pid_usage: &HashMap<u32, GpuPidUsage>,
        fast_first: bool,
    ) -> (Vec<ProcessInfo>, HashMap<u32, u64>, u32, u32) {
        let mut procs = Vec::with_capacity(384);
        let mut new_ticks = HashMap::with_capacity(512);
        let mut proc_total: u32 = 0;
        let mut proc_running: u32 = 0;

        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return (procs, new_ticks, 0, 0);
        }

        let mut pe = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as Dword,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; MAX_PATH],
        };

        // 100ns ticks per second = 10_000_000
        let denom_ticks = elapsed_sec * 10_000_000.0;
        let max_cpu = (self.num_cpus as f64) * 100.0;

        if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
            loop {
                let pid = pe.th32_process_id;
                let ppid = pe.th32_parent_process_id;
                let threads = pe.cnt_threads;
                proc_total += 1;

                if pid > 0 {
                    let raw_exe = utf16z_to_string(&pe.sz_exe_file);
                    let comm = strip_exe_suffix(&raw_exe);

                    let mut rss_kib = 0u64;
                    let mut swap_kib = 0u64;
                    let mut cpu_pct = 0.0f64;
                    let mut cmdline = String::new();
                    let mut cwd = String::new();
                    let mut user = self.user_cache.get(&pid).cloned();

                    // Try query + VM_READ first (for cmdline & cwd), fallback to query-only.
                    // On the quick first paint, skip VM_READ and SID lookup to keep startup fast.
                    let mut has_vm_read = !fast_first;
                    let mut h = if has_vm_read {
                        unsafe {
                            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid)
                        }
                    } else {
                        std::ptr::null_mut()
                    };
                    if h.is_null() {
                        has_vm_read = false;
                        h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                    }

                    if !h.is_null() {
                        let mut pmc = ProcessMemoryCounters {
                            cb: std::mem::size_of::<ProcessMemoryCounters>() as Dword,
                            ..Default::default()
                        };
                        if unsafe { K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) } != 0 {
                            rss_kib = (pmc.working_set_size as u64) / 1024;
                            swap_kib = (pmc.pagefile_usage as u64)
                                .saturating_sub(pmc.working_set_size as u64)
                                / 1024;
                        }

                        let mut ct = FileTime::default();
                        let mut et = FileTime::default();
                        let mut kt = FileTime::default();
                        let mut ut = FileTime::default();
                        if unsafe { GetProcessTimes(h, &mut ct, &mut et, &mut kt, &mut ut) } != 0 {
                            let total_ticks = kt.as_u64().saturating_add(ut.as_u64());
                            new_ticks.insert(pid, total_ticks);
                            if let Some(&prev) = self.prev_proc_ticks.get(&pid) {
                                if total_ticks >= prev && denom_ticks > 0.0 {
                                    cpu_pct = (((total_ticks - prev) as f64 / denom_ticks) * 100.0)
                                        .min(max_cpu);
                                }
                            }
                        }

                        if has_vm_read {
                            let (peb_cmd, peb_cwd) = read_peb_cmd_and_cwd(h);
                            if !peb_cmd.is_empty() {
                                cmdline = peb_cmd;
                            }
                            if !peb_cwd.is_empty() {
                                cwd = peb_cwd;
                            }
                        }

                        if cmdline.is_empty() {
                            cmdline = if fast_first {
                                raw_exe.clone()
                            } else {
                                query_image_path(h).unwrap_or_else(|| raw_exe.clone())
                            };
                        }
                        if user.is_none() && !fast_first {
                            let u = lookup_process_user(h).unwrap_or_else(|| "SYSTEM".to_string());
                            self.user_cache.insert(pid, u.clone());
                            user = Some(u);
                        }

                        unsafe {
                            CloseHandle(h);
                        }
                    } else {
                        cmdline = raw_exe.clone();
                    }

                    if cpu_pct >= 0.5 {
                        proc_running += 1;
                    }

                    let (gpu_mem_mib, gpu_kind, gpu_devs) = match gpu_pid_usage.get(&pid) {
                        Some(u) => (u.mem_mib, u.kind_str().to_string(), u.gpus_label()),
                        None => (0, String::new(), String::new()),
                    };

                    if rss_kib > 0 || cpu_pct >= 0.05 || gpu_mem_mib > 0 {
                        let mem_pct = if mem_total_kib > 0 {
                            (rss_kib as f64 / mem_total_kib as f64) * 100.0
                        } else {
                            0.0
                        };
                        procs.push(ProcessInfo {
                            pid,
                            ppid,
                            user: user.unwrap_or_else(|| "SYSTEM".to_string()),
                            comm,
                            cmdline: truncate_str(&cmdline, 220),
                            cwd: truncate_tail(&cwd, 200),
                            state: if cpu_pct >= 0.5 { 'R' } else { 'S' },
                            threads,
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
                }

                if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                    break;
                }
            }
        }

        unsafe {
            CloseHandle(snap);
        }

        // Prevent user_cache unbounded growth on long-running sessions
        if self.user_cache.len() > 2048 {
            let live: std::collections::HashSet<u32> = procs.iter().map(|p| p.pid).collect();
            self.user_cache.retain(|pid, _| live.contains(pid));
        }

        (procs, new_ticks, proc_total, proc_running)
    }
}

impl Default for ProcCollector {
    fn default() -> Self {
        Self::new()
    }
}

pub fn self_rss_kib() -> u64 {
    let mut pmc = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as Dword,
        ..Default::default()
    };
    let h = unsafe { GetCurrentProcess() };
    if unsafe { K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) } != 0 {
        (pmc.working_set_size as u64) / 1024
    } else {
        0
    }
}

pub fn resolve_real_home() -> Option<PathBuf> {
    if let Some(p) = env::var_os("USERPROFILE") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
        let mut s = drive;
        s.push(path);
        return Some(PathBuf::from(s));
    }
    env::var_os("HOME").map(PathBuf::from)
}

pub fn load_uid_map() -> HashMap<u32, String> {
    HashMap::new()
}

pub fn lookup_pid_meta(pid: u32, _uid_map: &HashMap<u32, String>) -> (String, String) {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return (format!("pid-{pid}"), "SYSTEM".to_string());
    }
    let comm = query_image_path(h)
        .and_then(|p| {
            std::path::Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(strip_exe_suffix)
        })
        .unwrap_or_else(|| format!("pid-{pid}"));
    let user = lookup_process_user(h).unwrap_or_else(|| "SYSTEM".to_string());
    unsafe {
        CloseHandle(h);
    }
    (comm, user)
}

/// Scans active `ssh.exe` client processes on Windows and returns their command lines.
pub fn scan_windows_ssh_cmdlines() -> Vec<String> {
    let mut out = Vec::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut pe = ProcessEntry32W {
        dw_size: std::mem::size_of::<ProcessEntry32W>() as Dword,
        cnt_usage: 0,
        th32_process_id: 0,
        th32_default_heap_id: 0,
        th32_module_id: 0,
        cnt_threads: 0,
        th32_parent_process_id: 0,
        pc_pri_class_base: 0,
        dw_flags: 0,
        sz_exe_file: [0; MAX_PATH],
    };
    let my_pid = std::process::id();
    if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
        loop {
            if pe.th32_process_id != my_pid {
                let exe = utf16z_to_string(&pe.sz_exe_file);
                if exe.eq_ignore_ascii_case("ssh.exe") {
                    let h = unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                            0,
                            pe.th32_process_id,
                        )
                    };
                    if !h.is_null() {
                        let (cmd, _) = read_peb_cmd_and_cwd(h);
                        if !cmd.is_empty() {
                            out.push(cmd);
                        }
                        unsafe {
                            CloseHandle(h);
                        }
                    }
                }
            }
            if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snap);
    }
    out
}

fn read_sys_cpu() -> Option<SysCpuSample> {
    let mut idle = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let i = idle.as_u64();
    let k = kernel.as_u64();
    let u = user.as_u64();
    Some(SysCpuSample {
        idle: i,
        total: k.saturating_add(u),
    })
}

fn sys_delta_pct(prev: SysCpuSample, cur: SysCpuSample) -> f64 {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let di = cur.idle.saturating_sub(prev.idle);
    let active = dt.saturating_sub(di);
    ((active as f64 / dt as f64) * 100.0).clamp(0.0, 100.0)
}

fn read_core_cpu(num_cpus: usize) -> Vec<CoreSample> {
    let mut buf = vec![SystemProcessorPerformanceInformation::default(); num_cpus.max(1)];
    let mut ret_len: Dword = 0;
    let status = unsafe {
        NtQuerySystemInformation(
            8, // SystemProcessorPerformanceInformation
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * std::mem::size_of::<SystemProcessorPerformanceInformation>()) as Dword,
            &mut ret_len,
        )
    };
    if status != 0 {
        return Vec::new();
    }
    let count = (ret_len as usize) / std::mem::size_of::<SystemProcessorPerformanceInformation>();
    buf.into_iter()
        .take(count)
        .map(|s| CoreSample {
            idle: s.idle_time.max(0) as u64,
            total: (s.kernel_time.max(0) as u64).saturating_add(s.user_time.max(0) as u64),
        })
        .collect()
}

fn read_meminfo() -> MemInfo {
    let mut ms = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as Dword,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut ms) } == 0 {
        return MemInfo {
            total_kib: 0,
            used_kib: 0,
            available_kib: 0,
            cached_kib: 0,
            buffers_kib: 0,
            swap_total_kib: 0,
            swap_used_kib: 0,
        };
    }
    let total_kib = ms.ull_total_phys / 1024;
    let available_kib = ms.ull_avail_phys / 1024;
    let used_kib = total_kib.saturating_sub(available_kib);
    let swap_total_kib = ms.ull_total_page_file.saturating_sub(ms.ull_total_phys) / 1024;
    let commit_used_kib = ms.ull_total_page_file.saturating_sub(ms.ull_avail_page_file) / 1024;
    let swap_used_kib = commit_used_kib.saturating_sub(used_kib).min(swap_total_kib);
    MemInfo {
        total_kib,
        used_kib,
        available_kib,
        cached_kib: 0,
        buffers_kib: 0,
        swap_total_kib,
        swap_used_kib,
    }
}

fn read_all_proc_ticks() -> HashMap<u32, u64> {
    let mut map = HashMap::with_capacity(512);
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return map;
    }
    let mut pe = ProcessEntry32W {
        dw_size: std::mem::size_of::<ProcessEntry32W>() as Dword,
        cnt_usage: 0,
        th32_process_id: 0,
        th32_default_heap_id: 0,
        th32_module_id: 0,
        cnt_threads: 0,
        th32_parent_process_id: 0,
        pc_pri_class_base: 0,
        dw_flags: 0,
        sz_exe_file: [0; MAX_PATH],
    };
    if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
        loop {
            let pid = pe.th32_process_id;
            if pid > 0 {
                let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if !h.is_null() {
                    let mut ct = FileTime::default();
                    let mut et = FileTime::default();
                    let mut kt = FileTime::default();
                    let mut ut = FileTime::default();
                    if unsafe { GetProcessTimes(h, &mut ct, &mut et, &mut kt, &mut ut) } != 0 {
                        map.insert(pid, kt.as_u64().saturating_add(ut.as_u64()));
                    }
                    unsafe {
                        CloseHandle(h);
                    }
                }
            }
            if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snap);
    }
    map
}

fn query_image_path(h: Handle) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = buf.len() as Dword;
    if unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size) } != 0 && size > 0 {
        Some(OsString::from_wide(&buf[..size as usize]).to_string_lossy().into_owned())
    } else {
        None
    }
}

fn read_peb_cmd_and_cwd(h: Handle) -> (String, String) {
    let mut pbi = ProcessBasicInformation {
        reserved1: std::ptr::null_mut(),
        peb_base_address: std::ptr::null_mut(),
        reserved2: [std::ptr::null_mut(); 2],
        unique_process_id: 0,
        reserved3: std::ptr::null_mut(),
    };
    let mut ret_len: Dword = 0;
    let st = unsafe {
        NtQueryInformationProcess(
            h,
            0, // ProcessBasicInformation
            &mut pbi as *mut _ as *mut c_void,
            std::mem::size_of::<ProcessBasicInformation>() as Dword,
            &mut ret_len,
        )
    };
    if st != 0 || pbi.peb_base_address.is_null() {
        return (String::new(), String::new());
    }

    // x64 PEB: ProcessParameters pointer is at offset 0x20
    let mut params_ptr: u64 = 0;
    let mut read_n: usize = 0;
    let peb_addr = pbi.peb_base_address as usize;
    let ok = unsafe {
        ReadProcessMemory(
            h,
            (peb_addr + 0x20) as *const c_void,
            &mut params_ptr as *mut u64 as *mut c_void,
            std::mem::size_of::<u64>(),
            &mut read_n,
        )
    };
    if ok == 0 || params_ptr == 0 {
        return (String::new(), String::new());
    }

    // x64 RTL_USER_PROCESS_PARAMETERS:
    //   CurrentDirectory.DosPath (UNICODE_STRING) at offset 0x38
    //   CommandLine (UNICODE_STRING) at offset 0x70
    let cwd = read_remote_unicode_string(h, (params_ptr as usize) + 0x38)
        .trim_end_matches('\\')
        .to_string();
    let cmd = read_remote_unicode_string(h, (params_ptr as usize) + 0x70);
    (cmd, cwd)
}

fn read_remote_unicode_string(h: Handle, addr: usize) -> String {
    let mut us = UnicodeString::default();
    let mut read_n: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            h,
            addr as *const c_void,
            &mut us as *mut UnicodeString as *mut c_void,
            std::mem::size_of::<UnicodeString>(),
            &mut read_n,
        )
    };
    if ok == 0 || us.length == 0 || us.buffer == 0 {
        return String::new();
    }
    let byte_len = (us.length as usize).min(1024);
    let u16_len = byte_len / 2;
    let mut buf = vec![0u16; u16_len];
    let ok2 = unsafe {
        ReadProcessMemory(
            h,
            us.buffer as usize as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            u16_len * 2,
            &mut read_n,
        )
    };
    if ok2 == 0 || read_n < 2 {
        return String::new();
    }
    let got = (read_n / 2).min(u16_len);
    OsString::from_wide(&buf[..got])
        .to_string_lossy()
        .trim()
        .to_string()
}

fn lookup_process_user(h: Handle) -> Option<String> {
    let mut tok: Handle = std::ptr::null_mut();
    if unsafe { OpenProcessToken(h, TOKEN_QUERY, &mut tok) } == 0 || tok.is_null() {
        return None;
    }
    let mut buf = [0u8; 256];
    let mut ret_len: Dword = 0;
    let ok = unsafe {
        GetTokenInformation(
            tok,
            TOKEN_USER_CLASS,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as Dword,
            &mut ret_len,
        )
    };
    unsafe {
        CloseHandle(tok);
    }
    if ok == 0 {
        return None;
    }
    let tu = unsafe { &*(buf.as_ptr() as *const TokenUser) };
    let mut name = [0u16; 128];
    let mut name_len = name.len() as Dword;
    let mut dom = [0u16; 128];
    let mut dom_len = dom.len() as Dword;
    let mut sid_use: Dword = 0;
    let ok2 = unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            tu.user.sid,
            name.as_mut_ptr(),
            &mut name_len,
            dom.as_mut_ptr(),
            &mut dom_len,
            &mut sid_use,
        )
    };
    if ok2 != 0 && name_len > 0 {
        Some(
            OsString::from_wide(&name[..name_len as usize])
                .to_string_lossy()
                .into_owned(),
        )
    } else {
        None
    }
}

fn win_drive_rank(mount: &str, drive_type: Dword) -> u8 {
    if mount.eq_ignore_ascii_case("C:\\") {
        0
    } else if drive_type == DRIVE_FIXED {
        1
    } else if drive_type == DRIVE_REMOVABLE {
        2
    } else {
        3
    }
}

fn read_windows_storage_mounts() -> Vec<StorageMount> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(buf.len() as Dword, buf.as_mut_ptr()) } as usize;
    if len == 0 {
        return Vec::new();
    }
    let slice = &buf[..len.min(buf.len())];
    let mut items: Vec<(Dword, StorageMount)> = Vec::new();
    let mut start = 0usize;

    while start < slice.len() {
        let end = slice[start..]
            .iter()
            .position(|&c| c == 0)
            .map(|rel| start + rel)
            .unwrap_or(slice.len());
        if end == start {
            break;
        }

        let mut root_w = Vec::with_capacity(end - start + 1);
        root_w.extend_from_slice(&slice[start..end]);
        root_w.push(0);
        start = end + 1;

        let drive_type = unsafe { GetDriveTypeW(root_w.as_ptr()) };
        if !matches!(drive_type, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_REMOTE) {
            continue;
        }

        let mut avail_bytes: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut free_bytes: u64 = 0;
        let ok_space = unsafe {
            GetDiskFreeSpaceExW(
                root_w.as_ptr(),
                &mut avail_bytes,
                &mut total_bytes,
                &mut free_bytes,
            )
        };
        if ok_space == 0 {
            continue;
        }
        let total_kib = total_bytes / 1024;
        if total_kib == 0 {
            continue;
        }
        let avail_kib = avail_bytes / 1024;
        let free_kib = free_bytes / 1024;
        let used_kib = total_kib.saturating_sub(free_kib);
        let used_pct = compute_storage_used_pct(used_kib, avail_kib);

        let mut vol_name = [0u16; 256];
        let mut fs_name = [0u16; 64];
        let ok_vol = unsafe {
            GetVolumeInformationW(
                root_w.as_ptr(),
                vol_name.as_mut_ptr(),
                vol_name.len() as Dword,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as Dword,
            )
        };

        let mount = OsString::from_wide(&root_w[..root_w.len() - 1])
            .to_string_lossy()
            .into_owned();
        let label = if ok_vol != 0 {
            utf16z_to_string(&vol_name)
        } else {
            String::new()
        };
        let fs_type = if ok_vol != 0 {
            let fs = utf16z_to_string(&fs_name);
            if fs.is_empty() {
                "unknown".to_string()
            } else {
                fs
            }
        } else if drive_type == DRIVE_REMOTE {
            "remote".to_string()
        } else {
            "unknown".to_string()
        };
        let source = if !label.is_empty() {
            label
        } else {
            match drive_type {
                DRIVE_FIXED => "Local Disk".to_string(),
                DRIVE_REMOVABLE => "Removable".to_string(),
                DRIVE_REMOTE => "Network".to_string(),
                _ => mount.trim_end_matches('\\').to_string(),
            }
        };

        items.push((
            drive_type,
            StorageMount {
                mount,
                source,
                fs_type,
                total_kib,
                used_kib,
                avail_kib,
                used_pct,
            },
        ));
    }

    items.sort_by(|(ta, a), (tb, b)| {
        let ra = win_drive_rank(&a.mount, *ta);
        let rb = win_drive_rank(&b.mount, *tb);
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

    items.into_iter().map(|(_, m)| m).collect()
}

fn utf16z_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len])
        .to_string_lossy()
        .into_owned()
}

fn strip_exe_suffix(name: &str) -> String {
    if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
        name[..name.len() - 4].to_string()
    } else {
        name.to_string()
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn truncate_tail(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let tail: String = s
            .chars()
            .rev()
            .take(max_chars.saturating_sub(3))
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        format!("...{tail}")
    }
}
