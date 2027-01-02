//! Placement decisions, load balancing and TTL leases. Pure functions over what
//! the broker has already collected.

use std::path::Path;

use crate::json::{parse, Json, Value};
use crate::policy::{write_atomic, Policy};

pub const DEFAULT_TTL_SECS: u64 = 1800;
pub const MAX_TTL_SECS: u64 = 14_400;
/// Cores given to a request that names no number.
const DEFAULT_CORES: u32 = 8;
const MIN_FREE_VRAM_MIB: u64 = 2048;
const BUSY_GPU_UTIL_PCT: u32 = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gpu,
    Cpu,
}

impl Kind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "gpu" => Some(Kind::Gpu),
            "cpu" => Some(Kind::Cpu),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Gpu => "gpu",
            Kind::Cpu => "cpu",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strategy {
    #[default]
    Spread,
    Pack,
    BestFit,
}

impl Strategy {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "spread" => Some(Strategy::Spread),
            "pack" => Some(Strategy::Pack),
            "best-fit" | "best_fit" | "bestfit" => Some(Strategy::BestFit),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Strategy::Spread => "spread",
            Strategy::Pack => "pack",
            Strategy::BestFit => "best-fit",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageSpec {
    pub mount: String,
    pub fs_type: String,
    pub total_mib: u64,
    pub avail_mib: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlurmNodeSpec {
    pub name: String,
    pub partitions: String,
    pub state: String,
    pub cpu_total: u32,
    pub cpu_free: u32,
    pub mem_total_mib: u64,
    pub mem_free_mib: u64,
    pub gpu_total: u32,
    pub gpu_free: u32,
    pub gres: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlurmRecommendation {
    pub head: String,
    pub node: String,
    pub partition: String,
    pub state: String,
    pub cpu_free: u32,
    pub cpu_total: u32,
    pub mem_free_mib: u64,
    pub mem_total_mib: u64,
    pub gpu_free: u32,
    pub gpu_total: u32,
    pub gres: String,
    pub load_bps: u32,
    pub submit_hint: String,
}

#[derive(Clone, Debug)]
pub struct GpuState {
    pub index: u32,
    pub name: String,
    pub vram_total_mib: u64,
    pub vram_free_mib: u64,
    pub util_pct: u32,
    pub temp_c: u32,
    pub power_w: f64,
    pub power_limit_w: f64,
}

#[derive(Clone, Debug)]
pub struct HostState {
    /// `local` or the SSH alias.
    pub host: String,
    /// Reported hostname; aliases of one machine share it.
    pub machine: String,
    pub os: String,
    pub arch: String,
    pub kernel: String,
    pub cpu_model: String,
    /// Inferred default role (e.g. `workstation`, `gpu-server`, `slurm-head`).
    /// Overridden by an explicit role in `Policy`.
    pub role: String,
    pub reachable: bool,
    pub age_ms: u64,
    pub cpu_total: u32,
    pub cpu_busy_pct: f64,
    pub mem_total_mib: u64,
    pub mem_avail_mib: u64,
    pub storage: Vec<StorageSpec>,
    pub gpus: Vec<GpuState>,
    pub slurm_nodes: Vec<SlurmNodeSpec>,
    /// Why this host is never picked (for example, Slurm manages it).
    pub unschedulable: Option<&'static str>,
}

impl HostState {
    pub fn machine_key(&self) -> &str {
        if self.machine.is_empty() {
            &self.host
        } else {
            &self.machine
        }
    }

    /// Largest single-mount available storage in MiB.
    pub fn max_storage_avail_mib(&self) -> u64 {
        self.storage.iter().map(|s| s.avail_mib).max().unwrap_or(0)
    }

    /// Effective role: explicit policy role wins, else host role, else derived
    /// from hardware capability.
    pub fn effective_role<'a>(&'a self, policy: &'a Policy, all: &'a [HostState]) -> &'a str {
        let names = aliases(self, all);
        if let Some(explicit) = policy.role(&names, &self.machine) {
            return explicit;
        }
        if !self.role.is_empty() {
            return &self.role;
        }
        if self.gpus.len() >= 2 {
            "gpu-server"
        } else if self.gpus.len() == 1 {
            "gpu-node"
        } else if self.host == "local" {
            "workstation"
        } else {
            "cpu-node"
        }
    }
}

/// All aliases under which `host`'s machine is known.
pub fn aliases<'a>(host: &'a HostState, all: &'a [HostState]) -> Vec<&'a str> {
    let mut names = vec![host.host.as_str()];
    if !host.machine.is_empty() {
        names.extend(
            all.iter()
                .filter(|h| h.machine == host.machine && h.host != host.host)
                .map(|h| h.host.as_str()),
        );
    }
    names
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lease {
    pub lease_id: String,
    pub owner: String,
    pub host: String,
    pub machine: String,
    pub kind: Kind,
    pub gpu_index: Option<u32>,
    pub cores: u32,
    pub vram_gb: f64,
    pub ram_gb: f64,
    pub purpose: String,
    /// Unix seconds.
    pub created_at: u64,
    pub expires_at: u64,
}

impl Lease {
    pub fn on_machine(&self, machine: &str) -> bool {
        self.machine == machine
    }

    pub fn write_json(&self, j: &mut Json) {
        j.obj_begin();
        j.field_str("lease_id", &self.lease_id);
        j.field_str("owner", &self.owner);
        j.field_str("host", &self.host);
        j.field_str("machine", &self.machine);
        j.field_str("kind", self.kind.name());
        j.field_opt_u64("gpu_index", self.gpu_index.map(u64::from));
        j.field_u64("cores", u64::from(self.cores));
        j.field_f64("vram_gb", self.vram_gb);
        j.field_f64("ram_gb", self.ram_gb);
        j.field_str("purpose", &self.purpose);
        j.field_u64("created_at", self.created_at);
        j.field_u64("expires_at", self.expires_at);
        j.obj_end();
    }

    fn from_value(v: &Value) -> Option<Self> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let num = |k: &str| v.get(k).and_then(Value::as_u64);
        Some(Lease {
            lease_id: text("lease_id")?,
            owner: text("owner")?,
            host: text("host")?,
            machine: text("machine")?,
            kind: Kind::parse(&text("kind")?)?,
            gpu_index: num("gpu_index").and_then(|n| u32::try_from(n).ok()),
            cores: u32::try_from(num("cores")?).ok()?,
            vram_gb: v.get("vram_gb").and_then(Value::as_f64)?,
            ram_gb: v.get("ram_gb").and_then(Value::as_f64).unwrap_or(0.0),
            purpose: text("purpose")?,
            created_at: num("created_at")?,
            expires_at: num("expires_at")?,
        })
    }
}

/// Unexpired leases on disk. A missing file is an empty table; an unreadable
/// or malformed one is an error so that nothing is double-booked.
pub fn load_leases(path: &Path, now: u64) -> Result<Vec<Lease>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let Some(Value::Arr(items)) = parse(&text) else {
        return Err(format!("{}: not a lease list", path.display()));
    };
    let leases: Option<Vec<Lease>> = items.iter().map(Lease::from_value).collect();
    let mut leases = leases.ok_or_else(|| format!("{}: malformed lease", path.display()))?;
    leases.retain(|l| l.expires_at > now);
    Ok(leases)
}

pub fn save_leases(path: &Path, leases: &[Lease]) -> Result<(), String> {
    let mut j = Json::with_capacity(256 + leases.len() * 256);
    j.arr_begin();
    for lease in leases {
        lease.write_json(&mut j);
    }
    j.arr_end();
    write_atomic(path, &j.finish()).map_err(|e| format!("{}: {e}", path.display()))
}

#[derive(Clone, Debug)]
pub struct Request {
    pub kind: Kind,
    /// Required free VRAM in GiB; `0` means any usable GPU.
    pub vram_gb: f64,
    /// Required free RAM in GiB; `0` means no RAM minimum.
    pub ram_gb: f64,
    /// Required available storage in GiB on at least one mount; `0` means none.
    pub storage_gb: f64,
    pub cores: Option<u32>,
    pub host: Option<String>,
    /// Optional exact host role filter (case-insensitive).
    pub role: Option<String>,
    /// Optional GPU model substring filter (case-insensitive).
    pub gpu_model: Option<String>,
    pub strategy: Strategy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skip {
    pub host: String,
    pub gpu: Option<u32>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub host: String,
    pub machine: String,
    pub os: String,
    pub arch: String,
    pub role: String,
    pub cpu_model: String,
    pub cpu_total: u32,
    pub gpu_index: Option<u32>,
    pub gpu_name: Option<String>,
    pub gpu_vram_total_mib: Option<u64>,
    pub gpu_vram_free_mib: Option<u64>,
    pub gpu_util_pct: Option<u32>,
    pub usable_cores: u32,
    pub free_cores_before: u32,
    pub assigned_cores: u32,
    pub mem_total_mib: u64,
    pub mem_avail_mib: u64,
    pub mem_free_mib: u64,
    pub storage_avail_mib: u64,
    pub active_leases: u32,
    pub load_bps: u32,
    pub eligible_candidates: u32,
    pub strategy: Strategy,
    pub age_ms: u64,
}

/// Cores still free: the larger of what leases claim and what is measurably
/// busy, so a running leased job is not counted twice.
pub fn free_cores(host: &HostState, policy: &Policy, leases: &[Lease]) -> u32 {
    let leased: u32 = leases
        .iter()
        .filter(|l| l.on_machine(host.machine_key()))
        .map(|l| l.cores)
        .sum();
    let busy = (host.cpu_busy_pct.clamp(0.0, 100.0) / 100.0 * f64::from(host.cpu_total)).round();
    policy
        .usable_cores(host.cpu_total)
        .saturating_sub(leased.max(busy as u32))
}

/// Available RAM in MiB after subtracting active leases with explicit `ram_gb`.
pub fn free_mem_mib(host: &HostState, leases: &[Lease]) -> u64 {
    let leased_mib: u64 = leases
        .iter()
        .filter(|l| l.on_machine(host.machine_key()) && l.ram_gb > 0.0)
        .map(|l| (l.ram_gb * 1024.0).ceil() as u64)
        .fold(0u64, u64::saturating_add);
    host.mem_avail_mib.saturating_sub(leased_mib)
}

/// Count of active leases currently placed on `host`'s machine.
pub fn active_lease_count(host: &HostState, leases: &[Lease]) -> u32 {
    leases
        .iter()
        .filter(|l| l.on_machine(host.machine_key()))
        .count() as u32
}

fn cpu_load_bps(host: &HostState, policy: &Policy, free_c: u32, mem_free: u64) -> u32 {
    let usable = policy.usable_cores(host.cpu_total).max(1);
    let cpu_used_bps = u64::from(usable.saturating_sub(free_c)) * 10_000 / u64::from(usable);
    let ram_used_bps = (host.mem_total_mib.saturating_sub(mem_free) * 10_000)
        .checked_div(host.mem_total_mib)
        .unwrap_or(0);
    ((cpu_used_bps * 7 + ram_used_bps * 3) / 10).min(10_000) as u32
}

/// Chooses an eligible GPU or host using the requested load-balancing strategy,
/// or reports why each candidate was skipped.
pub fn select(
    all: &[HostState],
    policy: &Policy,
    leases: &[Lease],
    req: &Request,
) -> Result<Choice, Vec<Skip>> {
    let mut skipped = Vec::new();
    let mut found: Vec<([u64; 6], Choice)> = Vec::new();
    let mut requested_seen = false;
    let need_ram_mib = if req.ram_gb > 0.0 {
        (req.ram_gb * 1024.0).ceil() as u64
    } else {
        0
    };
    let need_storage_mib = if req.storage_gb > 0.0 {
        (req.storage_gb * 1024.0).ceil() as u64
    } else {
        0
    };
    let want_model_lower = req.gpu_model.as_deref().map(str::to_ascii_lowercase);

    for host in all {
        if req.host.as_deref().is_some_and(|h| h != host.host) {
            continue;
        }
        requested_seen = true;
        let mut skip = |gpu: Option<u32>, reason: String| {
            skipped.push(Skip {
                host: host.host.clone(),
                gpu,
                reason,
            });
        };
        let names = aliases(host, all);
        if let Some(r) = policy.find(&names, &host.machine, None) {
            skip(None, format!("reserved: {}", r.reason));
            continue;
        }
        if let Some(reason) = host.unschedulable {
            skip(None, reason.to_string());
            continue;
        }
        if !host.reachable {
            skip(None, "unreachable or stale".to_string());
            continue;
        }
        let role = host.effective_role(policy, all);
        if let Some(want_role) = req.role.as_deref() {
            if !role.eq_ignore_ascii_case(want_role) {
                skip(None, format!("role {role} != {want_role}"));
                continue;
            }
        }
        let free = free_cores(host, policy, leases);
        let wanted = req.cores.unwrap_or(DEFAULT_CORES.min(free)).max(1);
        if free < wanted {
            skip(None, format!("{free} free cores, {wanted} needed"));
            continue;
        }
        let mem_free = free_mem_mib(host, leases);
        if need_ram_mib > 0 && mem_free < need_ram_mib {
            skip(
                None,
                format!("{mem_free} MiB RAM free, {need_ram_mib} needed"),
            );
            continue;
        }
        let storage_avail = host.max_storage_avail_mib();
        if need_storage_mib > 0 && storage_avail < need_storage_mib {
            skip(
                None,
                format!("{storage_avail} MiB storage free, {need_storage_mib} needed"),
            );
            continue;
        }

        let active_leases = active_lease_count(host, leases);
        let host_cpu_bps = cpu_load_bps(host, policy, free, mem_free);
        let usable = policy.usable_cores(host.cpu_total);

        let build_choice = |gpu: Option<&GpuState>, load_bps: u32| Choice {
            host: host.host.clone(),
            machine: host.machine_key().to_string(),
            os: host.os.clone(),
            arch: host.arch.clone(),
            role: role.to_string(),
            cpu_model: host.cpu_model.clone(),
            cpu_total: host.cpu_total,
            gpu_index: gpu.map(|g| g.index),
            gpu_name: gpu.map(|g| g.name.clone()),
            gpu_vram_total_mib: gpu.map(|g| g.vram_total_mib),
            gpu_vram_free_mib: gpu.map(|g| g.vram_free_mib),
            gpu_util_pct: gpu.map(|g| g.util_pct),
            usable_cores: usable,
            free_cores_before: free,
            assigned_cores: wanted,
            mem_total_mib: host.mem_total_mib,
            mem_avail_mib: host.mem_avail_mib,
            mem_free_mib: mem_free,
            storage_avail_mib: storage_avail,
            active_leases,
            load_bps,
            eligible_candidates: 0,
            strategy: req.strategy,
            age_ms: host.age_ms,
        };

        if req.kind == Kind::Cpu {
            let key = match req.strategy {
                Strategy::Spread => [
                    u64::from(host_cpu_bps),
                    u64::from(active_leases),
                    u64::MAX - u64::from(free),
                    u64::MAX - mem_free,
                    0,
                    0,
                ],
                Strategy::Pack => [
                    u64::from(host_cpu_bps == 0 && active_leases == 0),
                    u64::from(10_000u32.saturating_sub(host_cpu_bps)),
                    u64::from(free),
                    mem_free,
                    0,
                    0,
                ],
                Strategy::BestFit => [
                    u64::from(free.saturating_sub(wanted)),
                    mem_free.saturating_sub(need_ram_mib),
                    u64::from(host_cpu_bps),
                    u64::from(active_leases),
                    0,
                    0,
                ],
            };
            found.push((key, build_choice(None, host_cpu_bps)));
            continue;
        }

        if host.gpus.is_empty() {
            skip(None, "no GPU".to_string());
            continue;
        }

        let schedulable_gpus = host
            .gpus
            .iter()
            .filter(|g| policy.find(&names, &host.machine, Some(g.index)).is_none())
            .count()
            .max(1) as u64;
        let leased_gpus = leases
            .iter()
            .filter(|l| l.on_machine(host.machine_key()) && l.gpu_index.is_some())
            .count() as u64;
        let host_gpu_bps = ((leased_gpus * 10_000) / schedulable_gpus).min(10_000) as u32;
        let need_vram_mib = ((req.vram_gb * 1024.0).ceil() as u64).max(MIN_FREE_VRAM_MIB);

        for gpu in &host.gpus {
            if let Some(r) = policy.find(&names, &host.machine, Some(gpu.index)) {
                skip(Some(gpu.index), format!("reserved: {}", r.reason));
            } else if let Some(l) = leases
                .iter()
                .find(|l| l.on_machine(host.machine_key()) && l.gpu_index == Some(gpu.index))
            {
                skip(Some(gpu.index), format!("leased by {}", l.owner));
            } else if want_model_lower
                .as_deref()
                .is_some_and(|m| !gpu.name.to_ascii_lowercase().contains(m))
            {
                skip(
                    Some(gpu.index),
                    format!(
                        "GPU model {} does not match {}",
                        gpu.name,
                        req.gpu_model.as_deref().unwrap_or_default()
                    ),
                );
            } else if gpu.vram_free_mib < need_vram_mib {
                skip(
                    Some(gpu.index),
                    format!("{} MiB free, {need_vram_mib} needed", gpu.vram_free_mib),
                );
            } else if gpu.util_pct >= BUSY_GPU_UTIL_PCT {
                skip(Some(gpu.index), format!("busy ({}%)", gpu.util_pct));
            } else {
                let util_bucket = u64::from(gpu.util_pct / 10);
                let key = match req.strategy {
                    Strategy::Spread => [
                        util_bucket,
                        u64::from(host_gpu_bps),
                        u64::from(active_leases),
                        u64::from(host_cpu_bps),
                        u64::MAX - gpu.vram_free_mib,
                        u64::MAX - u64::from(free),
                    ],
                    Strategy::Pack => [
                        u64::from(host_gpu_bps == 0 && active_leases == 0),
                        u64::from(10_000u32.saturating_sub(host_gpu_bps)),
                        util_bucket,
                        gpu.vram_free_mib,
                        u64::from(free),
                        0,
                    ],
                    Strategy::BestFit => [
                        gpu.vram_free_mib.saturating_sub(need_vram_mib),
                        util_bucket,
                        u64::from(host_gpu_bps),
                        u64::from(active_leases),
                        u64::from(free.saturating_sub(wanted)),
                        0,
                    ],
                };
                found.push((key, build_choice(Some(gpu), host_gpu_bps)));
            }
        }
    }

    if !requested_seen {
        skipped.push(Skip {
            host: req.host.clone().unwrap_or_default(),
            gpu: None,
            reason: "unknown host".to_string(),
        });
    }

    let eligible_count = found.len() as u32;
    found
        .into_iter()
        .min_by(|(ka, ca), (kb, cb)| {
            ka.cmp(kb)
                .then_with(|| ca.host.cmp(&cb.host))
                .then_with(|| ca.gpu_index.cmp(&cb.gpu_index))
        })
        .map(|(_, mut choice)| {
            choice.eligible_candidates = eligible_count;
            choice
        })
        .ok_or(skipped)
}

pub fn slurm_primary_partition(partitions: &str) -> &str {
    partitions
        .split(',')
        .next()
        .map(|p| p.trim().trim_end_matches('*'))
        .filter(|p| !p.is_empty())
        .unwrap_or("default")
}

pub fn slurm_node_usable(state: &str) -> bool {
    let up = state.to_ascii_uppercase();
    !up.contains("DOWN")
        && !up.contains("DRAIN")
        && !up.contains("MAINT")
        && !up.contains("RESV")
        && !up.contains("POWER")
        && !up.contains("PLANNED")
        && !up.contains("INVAL")
}

/// Picks the least-loaded usable, non-reserved Slurm compute node across all
/// reachable Slurm head hosts.
pub fn select_slurm(
    all: &[HostState],
    policy: &Policy,
    kind: Kind,
    min_cores: u32,
    min_ram_mib: u64,
    only_head: Option<&str>,
) -> Option<SlurmRecommendation> {
    let need_cores = min_cores.max(1);
    let mut candidates: Vec<([u64; 4], SlurmRecommendation)> = Vec::new();
    for host in all {
        if host.slurm_nodes.is_empty() || !host.reachable {
            continue;
        }
        if only_head.is_some_and(|h| h != host.host) {
            continue;
        }
        let head_names = aliases(host, all);
        if policy.find(&head_names, &host.machine, None).is_some() {
            continue;
        }
        for node in &host.slurm_nodes {
            let scoped = format!("{}/{}", host.host, node.name);
            if policy
                .find(&[scoped.as_str(), node.name.as_str()], &node.name, None)
                .is_some()
            {
                continue;
            }
            if !slurm_node_usable(&node.state) {
                continue;
            }
            if node.cpu_free < need_cores || node.mem_free_mib < min_ram_mib {
                continue;
            }
            if kind == Kind::Gpu && node.gpu_free == 0 {
                continue;
            }
            let cpu_used_bps = (u64::from(node.cpu_total.saturating_sub(node.cpu_free)) * 10_000)
                .checked_div(u64::from(node.cpu_total))
                .unwrap_or(10_000);
            let ram_used_bps = (node.mem_total_mib.saturating_sub(node.mem_free_mib) * 10_000)
                .checked_div(node.mem_total_mib)
                .unwrap_or(0);
            let gpu_used_bps = (u64::from(node.gpu_total.saturating_sub(node.gpu_free)) * 10_000)
                .checked_div(u64::from(node.gpu_total))
                .unwrap_or(0);
            let load_bps = match kind {
                Kind::Gpu => gpu_used_bps.min(10_000) as u32,
                Kind::Cpu => ((cpu_used_bps * 7 + ram_used_bps * 3) / 10).min(10_000) as u32,
            };
            let part = slurm_primary_partition(&node.partitions).to_string();
            let submit_hint = match kind {
                Kind::Gpu => format!(
                    "ssh {} 'srun -p {} --nodelist={} --gres=gpu:1 ...'",
                    host.host, part, node.name
                ),
                Kind::Cpu => format!(
                    "ssh {} 'srun -p {} --nodelist={} ...'",
                    host.host, part, node.name
                ),
            };
            let key = match kind {
                Kind::Gpu => [
                    u64::from(load_bps),
                    cpu_used_bps,
                    u64::MAX - u64::from(node.gpu_free),
                    u64::MAX - node.mem_free_mib,
                ],
                Kind::Cpu => [
                    u64::from(load_bps),
                    u64::MAX - u64::from(node.cpu_free),
                    u64::MAX - node.mem_free_mib,
                    0,
                ],
            };
            candidates.push((
                key,
                SlurmRecommendation {
                    head: host.host.clone(),
                    node: node.name.clone(),
                    partition: part,
                    state: node.state.clone(),
                    cpu_free: node.cpu_free,
                    cpu_total: node.cpu_total,
                    mem_free_mib: node.mem_free_mib,
                    mem_total_mib: node.mem_total_mib,
                    gpu_free: node.gpu_free,
                    gpu_total: node.gpu_total,
                    gres: node.gres.clone(),
                    load_bps,
                    submit_hint,
                },
            ));
        }
    }
    candidates
        .into_iter()
        .min_by(|(ka, a), (kb, b)| {
            ka.cmp(kb)
                .then_with(|| a.head.cmp(&b.head))
                .then_with(|| a.node.cmp(&b.node))
        })
        .map(|(_, rec)| rec)
}
