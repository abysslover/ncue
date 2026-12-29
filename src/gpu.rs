use std::collections::HashMap;
use std::process::Command;

use crate::json::Json;
use crate::procfs::{load_uid_map, lookup_pid_meta};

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
pub struct GpuCollector {
    available: bool,
    uid_map: HashMap<u32, String>,
}

impl GpuCollector {
    pub fn new() -> Self {
        Self {
            available: true,
            uid_map: load_uid_map(),
        }
    }

    pub fn sample(&mut self) -> (Vec<GpuInfo>, HashMap<u32, GpuPidUsage>) {
        if !self.available {
            return (Vec::new(), HashMap::new());
        }

        let Ok(gpu_out) = Command::new("nvidia-smi")
            .args([
                "--query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed,uuid",
                "--format=csv,noheader,nounits",
            ])
            .output()
        else {
            self.available = false;
            return (Vec::new(), HashMap::new());
        };

        if !gpu_out.status.success() {
            self.available = false;
            return (Vec::new(), HashMap::new());
        }

        let (mut gpus, uuid_to_idx) = parse_gpu_csv(&String::from_utf8_lossy(&gpu_out.stdout));
        if gpus.is_empty() {
            return (gpus, HashMap::new());
        }

        let mut pid_usage: HashMap<u32, GpuPidUsage> = HashMap::new();
        let mut pmon_ok = false;

        // `nvidia-smi pmon -c 1 -s m` captures BOTH Compute (C) and Graphics (G) VRAM usage
        if let Ok(pmon_out) = Command::new("nvidia-smi")
            .args(["pmon", "-c", "1", "-s", "m"])
            .output()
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
                    if let Some(gpu) = gpus.iter_mut().find(|g| g.index == gpu_idx) {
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

        // Fallback to `--query-compute-apps` if `pmon` is unavailable on older drivers
        if !pmon_ok {
            if let Ok(apps) = Command::new("nvidia-smi")
                .args([
                    "--query-compute-apps=pid,gpu_uuid,used_memory",
                    "--format=csv,noheader,nounits",
                ])
                .output()
            {
                if apps.status.success() {
                    for line in String::from_utf8_lossy(&apps.stdout).lines() {
                        let cols: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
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
            g.processes
                .sort_by(|a, b| b.mem_mib.cmp(&a.mem_mib).then_with(|| a.pid.cmp(&b.pid)));
        }

        (gpus, pid_usage)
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
