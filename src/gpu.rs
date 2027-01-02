use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::json::Json;
use crate::procfs::{load_uid_map, lookup_pid_meta};

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

#[derive(Clone, Debug, Default)]
pub struct GpuPidUsage {
    pub mem_mib: u64,
    pub compute: bool,
    pub graphics: bool,
    pub gpu_indices: Vec<u32>,
}

impl GpuPidUsage {
    pub fn kind_str(&self) -> &'static str {
        match (self.compute, self.graphics) {
            (true, true) => "C+G",
            (true, false) => "C",
            (false, true) => "G",
            (false, false) => "",
        }
    }

    pub fn gpus_label(&self) -> String {
        if self.gpu_indices.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for (i, idx) in self.gpu_indices.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('G');
            out.push_str(&idx.to_string());
        }
        out
    }

    pub fn merge_kind(&mut self, kind: &str, gpu_idx: u32, mem_mib: u64) {
        self.mem_mib = self.mem_mib.saturating_add(mem_mib);
        if kind.contains('C') {
            self.compute = true;
        }
        if kind.contains('G') {
            self.graphics = true;
        }
        if !self.gpu_indices.contains(&gpu_idx) {
            self.gpu_indices.push(gpu_idx);
            self.gpu_indices.sort_unstable();
        }
    }
}

#[derive(Clone, Debug)]
pub struct GpuProcess {
    pub pid: u32,
    pub user: String,
    pub comm: String,
    pub kind: String, // "C", "G", "C+G"
    pub mem_mib: u64,
}

#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub index: u32,
    pub name: String,
    pub util_pct: u32,
    pub mem_util_pct: u32,
    pub mem_used_mib: u64,
    pub mem_total_mib: u64,
    pub temp_c: u32,
    pub power_w: f64,
    pub power_limit_w: f64,
    pub fan_pct: Option<u32>,
    pub processes: Vec<GpuProcess>,
}

impl GpuInfo {
    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_u64("index", self.index as u64);
        j.field_str("name", &self.name);
        j.field_u64("util_pct", self.util_pct as u64);
        j.field_u64("mem_util_pct", self.mem_util_pct as u64);
        j.field_u64("mem_used_mib", self.mem_used_mib);
        j.field_u64("mem_total_mib", self.mem_total_mib);
        j.field_u64("temp_c", self.temp_c as u64);
        j.field_f64("power_w", self.power_w);
        j.field_f64("power_limit_w", self.power_limit_w);
        j.field_opt_u64("fan_pct", self.fan_pct.map(|v| v as u64));

        j.field_arr_begin("processes");
        for p in &self.processes {
            j.obj_begin();
            j.field_u64("pid", p.pid as u64);
            j.field_str("user", &p.user);
            j.field_str("comm", &p.comm);
            j.field_str("kind", &p.kind);
            j.field_u64("mem_mib", p.mem_mib);
            j.obj_end();
        }
        j.arr_end();

        j.obj_end();
    }
}

/// Out-of-process NVIDIA GPU collector.
///
/// Queries `nvidia-smi` as a short-lived child instead of `dlopen("libnvidia-ml.so.1")`
/// in-process because NVML maps `libcuda.so` + ~25 MiB of driver memory into the caller's
/// address space, which would violate `ncue`'s <= 5 MiB resident RSS budget.
fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout_pipe = child.stdout.take()?;
    let stdout_handle = thread::Builder::new()
        .name("ncue-gpu-out".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout_pipe.read_to_end(&mut buf);
            buf
        })
        .ok()?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    return None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                return None;
            }
        }
    };
    let stdout = stdout_handle.join().unwrap_or_default();
    Some(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

pub struct GpuCollector {
    nvidia_backoff_until: Option<Instant>,
    uid_map: HashMap<u32, String>,
}

impl GpuCollector {
    pub fn new() -> Self {
        Self {
            nvidia_backoff_until: None,
            uid_map: load_uid_map(),
        }
    }

    pub fn sample(&mut self) -> (Vec<GpuInfo>, HashMap<u32, GpuPidUsage>) {
        self.collect(true)
    }

    /// GPU cards without their process lists: skips the second, slower
    /// `nvidia-smi` call so a first frame is not held back by it.
    pub fn sample_cards(&mut self) -> (Vec<GpuInfo>, HashMap<u32, GpuPidUsage>) {
        self.collect(false)
    }

    fn collect(&mut self, with_processes: bool) -> (Vec<GpuInfo>, HashMap<u32, GpuPidUsage>) {
        let can_try_nvidia = self
            .nvidia_backoff_until
            .map(|until| Instant::now() >= until)
            .unwrap_or(true);
        if can_try_nvidia {
            let mut cmd = Command::new("nvidia-smi");
            hide_console(&mut cmd);
            cmd.args([
                "--query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed,uuid",
                "--format=csv,noheader,nounits",
            ]);
            let out = run_with_timeout(cmd, Duration::from_secs(2));

            if let Some(gpu_out) = out {
                if gpu_out.status.success() {
                    let (mut gpus, uuid_to_idx) =
                        parse_gpu_csv(&String::from_utf8_lossy(&gpu_out.stdout));
                    if !gpus.is_empty() {
                        self.nvidia_backoff_until = None;
                        if !with_processes {
                            return (gpus, HashMap::new());
                        }
                        let mut pid_usage: HashMap<u32, GpuPidUsage> = HashMap::new();
                        let mut pmon_ok = false;

                        let mut pmon_cmd = Command::new("nvidia-smi");
                        hide_console(&mut pmon_cmd);
                        pmon_cmd.args(["pmon", "-c", "1", "-s", "m"]);
                        if let Some(pmon_out) = run_with_timeout(pmon_cmd, Duration::from_secs(2))
                        {
                            if pmon_out.status.success() {
                                pmon_ok = true;
                                for (gpu_idx, pid, kind, mem_mib) in
                                    parse_pmon_output(&String::from_utf8_lossy(&pmon_out.stdout))
                                {
                                    pid_usage
                                        .entry(pid)
                                        .or_default()
                                        .merge_kind(&kind, gpu_idx, mem_mib);
                                    if let Some(gpu) = gpus.iter_mut().find(|g| g.index == gpu_idx)
                                    {
                                        let (comm, user) = lookup_pid_meta(pid, &self.uid_map);
                                        gpu.processes.push(GpuProcess {
                                            pid,
                                            user,
                                            comm,
                                            kind,
                                            mem_mib,
                                        });
                                    }
                                }
                            }
                        }

                        if !pmon_ok {
                            let mut apps_cmd = Command::new("nvidia-smi");
                            hide_console(&mut apps_cmd);
                            apps_cmd.args([
                                "--query-compute-apps=pid,gpu_uuid,used_memory",
                                "--format=csv,noheader,nounits",
                            ]);
                            if let Some(apps) = run_with_timeout(apps_cmd, Duration::from_secs(2))
                            {
                                if apps.status.success() {
                                    for line in String::from_utf8_lossy(&apps.stdout).lines() {
                                        let cols: Vec<&str> =
                                            line.split(',').map(|s| s.trim()).collect();
                                        if cols.len() < 3 {
                                            continue;
                                        }
                                        let Ok(pid) = cols[0].parse::<u32>() else {
                                            continue;
                                        };
                                        let mem_mib = cols[2].parse::<u64>().unwrap_or(0);
                                        if let Some(&idx) = uuid_to_idx.get(cols[1]) {
                                            let gpu_idx = gpus[idx].index;
                                            pid_usage
                                                .entry(pid)
                                                .or_default()
                                                .merge_kind("C", gpu_idx, mem_mib);
                                            let (comm, user) = lookup_pid_meta(pid, &self.uid_map);
                                            gpus[idx].processes.push(GpuProcess {
                                                pid,
                                                user,
                                                comm,
                                                kind: "C".to_string(),
                                                mem_mib,
                                            });
                                        }
                                    }
                                }
                            }
                        }

                        for g in &mut gpus {
                            g.processes.sort_by(|a, b| {
                                b.mem_mib.cmp(&a.mem_mib).then_with(|| a.pid.cmp(&b.pid))
                            });
                        }
                        return (gpus, pid_usage);
                    }
                }
            }
            // Retry nvidia-smi after 15s cooldown instead of disabling permanently
            self.nvidia_backoff_until = Some(Instant::now() + Duration::from_secs(15));
        }

        #[cfg(windows)]
        {
            (sample_dxgi_gpus(), HashMap::new())
        }

        #[cfg(not(windows))]
        (Vec::new(), HashMap::new())
    }
}

#[cfg(windows)]
fn sample_dxgi_gpus() -> Vec<GpuInfo> {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    #[repr(C)]
    struct Luid {
        low: u32,
        high: i32,
    }

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: Luid,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct DxgiQueryVideoMemoryInfo {
        budget: u64,
        current_usage: u64,
        available_for_reservation: u64,
        current_reservation: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *mut c_void;
    }

    type FnCreateDxgiFactory1 = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
    type FnQueryInterface =
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
    type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnEnumAdapters1 = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type FnGetDesc1 = unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> i32;
    type FnQueryVideoMemoryInfo =
        unsafe extern "system" fn(*mut c_void, u32, u32, *mut DxgiQueryVideoMemoryInfo) -> i32;

    const IID_IDXGIFACTORY1: Guid = Guid {
        d1: 0x770aae78,
        d2: 0xf26f,
        d3: 0x4dba,
        d4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };
    const IID_IDXGIADAPTER3: Guid = Guid {
        d1: 0x645967a4,
        d2: 0x1392,
        d3: 0x4310,
        d4: [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd],
    };

    struct DllGuard(*mut c_void);
    impl Drop for DllGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
            }
        }
    }

    unsafe {
        let dll = LoadLibraryA(c"dxgi.dll".as_ptr().cast::<u8>());
        if dll.is_null() {
            return Vec::new();
        }
        let _dll_guard = DllGuard(dll);
        let proc = GetProcAddress(dll, c"CreateDXGIFactory1".as_ptr().cast::<u8>());
        if proc.is_null() {
            return Vec::new();
        }
        let create_factory: FnCreateDxgiFactory1 = std::mem::transmute(proc);
        let mut factory: *mut c_void = std::ptr::null_mut();
        if create_factory(&IID_IDXGIFACTORY1, &mut factory) < 0 || factory.is_null() {
            return Vec::new();
        }

        let f_vtable = *(factory as *const *const usize);
        let f_release: FnRelease = std::mem::transmute(*f_vtable.add(2));
        let f_enum: FnEnumAdapters1 = std::mem::transmute(*f_vtable.add(12));

        let mut gpus = Vec::new();
        let mut idx = 0u32;
        while idx < 8 {
            let mut adapter: *mut c_void = std::ptr::null_mut();
            if f_enum(factory, idx, &mut adapter) < 0 || adapter.is_null() {
                break;
            }
            let a_vtable = *(adapter as *const *const usize);
            let a_qi: FnQueryInterface = std::mem::transmute(*a_vtable.add(0));
            let a_release: FnRelease = std::mem::transmute(*a_vtable.add(2));
            let a_get_desc1: FnGetDesc1 = std::mem::transmute(*a_vtable.add(10));

            let mut desc: DxgiAdapterDesc1 = std::mem::zeroed();
            if a_get_desc1(adapter, &mut desc) >= 0 {
                // Skip software renderer (DXGI_ADAPTER_FLAG_SOFTWARE = 2)
                if (desc.flags & 2) == 0 {
                    let nlen = desc
                        .description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.description.len());
                    let name = OsString::from_wide(&desc.description[..nlen])
                        .to_string_lossy()
                        .trim()
                        .to_string();

                    let mut total_bytes = desc.dedicated_video_memory as u64;
                    let mut used_bytes = 0u64;

                    // Query live VRAM usage via IDXGIAdapter3::QueryVideoMemoryInfo (vtable slot 14)
                    let mut adapter3: *mut c_void = std::ptr::null_mut();
                    if a_qi(adapter, &IID_IDXGIADAPTER3, &mut adapter3) >= 0 && !adapter3.is_null()
                    {
                        let a3_vtable = *(adapter3 as *const *const usize);
                        let a3_release: FnRelease = std::mem::transmute(*a3_vtable.add(2));
                        let a3_qmem: FnQueryVideoMemoryInfo =
                            std::mem::transmute(*a3_vtable.add(14));
                        let mut local_info = DxgiQueryVideoMemoryInfo::default();
                        if a3_qmem(adapter3, 0, 0, &mut local_info) >= 0 {
                            used_bytes = local_info.current_usage;
                            if local_info.budget > total_bytes {
                                total_bytes = local_info.budget;
                            }
                        }
                        a3_release(adapter3);
                    }
                    if total_bytes == 0 {
                        total_bytes = desc.shared_system_memory as u64;
                    }
                    let mem_total_mib = total_bytes / (1024 * 1024);
                    let mem_used_mib = used_bytes / (1024 * 1024);
                    let mem_util_pct = mem_used_mib
                        .saturating_mul(100)
                        .checked_div(mem_total_mib)
                        .unwrap_or(0)
                        .min(100) as u32;
                    gpus.push(GpuInfo {
                        index: gpus.len() as u32,
                        name,
                        util_pct: 0,
                        mem_util_pct,
                        mem_used_mib,
                        mem_total_mib,
                        temp_c: 0,
                        power_w: 0.0,
                        power_limit_w: 0.0,
                        fan_pct: None,
                        processes: Vec::new(),
                    });
                }
            }
            a_release(adapter);
            idx += 1;
        }
        f_release(factory);
        gpus
    }
}

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn parse_gpu_csv(text: &str) -> (Vec<GpuInfo>, HashMap<String, usize>) {
    let mut gpus = Vec::new();
    let mut uuid_to_idx = HashMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if cols.len() < 11 {
            continue;
        }
        let pos = gpus.len();
        uuid_to_idx.insert(cols[10].to_string(), pos);
        gpus.push(GpuInfo {
            index: cols[0].parse().unwrap_or(pos as u32),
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
    }
    (gpus, uuid_to_idx)
}

pub(crate) fn parse_pmon_output(text: &str) -> Vec<(u32, u32, String, u64)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let Ok(gpu_idx) = cols[0].parse::<u32>() else {
            continue;
        };
        let Ok(pid) = cols[1].parse::<u32>() else {
            continue;
        };
        let kind = cols[2].to_string();
        let mem_mib = cols[3].parse::<u64>().unwrap_or(0);
        out.push((gpu_idx, pid, kind, mem_mib));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gpu_csv_and_pmon() {
        let csv = "0, NVIDIA RTX A6000, 12, 8, 45859, 49140, 45, 33.87, 300.00, 30, GPU-abc\n";
        let (gpus, uuids) = parse_gpu_csv(csv);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "NVIDIA RTX A6000");
        assert_eq!(gpus[0].mem_used_mib, 45859);
        assert_eq!(uuids.get("GPU-abc"), Some(&0));

        let pmon = "\
# gpu         pid   type     fb   ccpm    command
# Idx           #    C/G     MB     MB    name
    0     2421134     C  36866      0    python
    0     4045634   C+G   1163      0    chrome
";
        let procs = parse_pmon_output(pmon);
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[0], (0, 2421134, "C".to_string(), 36866));
        assert_eq!(procs[1], (0, 4045634, "C+G".to_string(), 1163));
    }

    #[test]
    fn merges_gpu_pid_usage_kinds() {
        let mut u = GpuPidUsage::default();
        u.merge_kind("C", 0, 2048);
        u.merge_kind("G", 1, 512);
        assert_eq!(u.mem_mib, 2560);
        assert_eq!(u.kind_str(), "C+G");
        assert_eq!(u.gpus_label(), "G0,G1");
    }
}
