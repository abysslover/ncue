//! Placement decisions and TTL leases. Pure functions over what the broker
//! has already collected.

use std::cmp::Reverse;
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

#[derive(Clone, Debug)]
pub struct GpuState {
    pub index: u32,
    pub name: String,
    pub vram_total_mib: u64,
    pub vram_free_mib: u64,
    pub util_pct: u32,
}

#[derive(Clone, Debug)]
pub struct HostState {
    /// `local` or the SSH alias.
    pub host: String,
    /// Reported hostname; aliases of one machine share it.
    pub machine: String,
    pub reachable: bool,
    pub age_ms: u64,
    pub cpu_total: u32,
    pub cpu_busy_pct: f64,
    pub mem_avail_mib: u64,
    pub gpus: Vec<GpuState>,
    /// Why this host is never picked (for example, Slurm manages it).
    pub unschedulable: Option<&'static str>,
}

impl HostState {
    fn machine_key(&self) -> &str {
        if self.machine.is_empty() {
            &self.host
        } else {
            &self.machine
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
    /// Required free VRAM; `0` means any usable GPU.
    pub vram_gb: f64,
    pub cores: Option<u32>,
    pub host: Option<String>,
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
    pub gpu_index: Option<u32>,
    pub usable_cores: u32,
    pub assigned_cores: u32,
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

/// Chooses the least loaded eligible GPU or host, or says why each was refused.
/// `all` is every known host, used to apply reservations across aliases.
pub fn select(
    all: &[HostState],
    policy: &Policy,
    leases: &[Lease],
    req: &Request,
) -> Result<Choice, Vec<Skip>> {
    let mut skipped = Vec::new();
    let mut found: Vec<(u32, Reverse<u64>, Choice)> = Vec::new();
    let mut requested_seen = false;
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
        let free = free_cores(host, policy, leases);
        let wanted = req.cores.unwrap_or(DEFAULT_CORES.min(free)).max(1);
        if free < wanted {
            skip(None, format!("{free} free cores, {wanted} needed"));
            continue;
        }
        let choice = |gpu_index| Choice {
            host: host.host.clone(),
            machine: host.machine_key().to_string(),
            gpu_index,
            usable_cores: policy.usable_cores(host.cpu_total),
            assigned_cores: wanted,
            age_ms: host.age_ms,
        };
        if req.kind == Kind::Cpu {
            found.push((0, Reverse(u64::from(free)), choice(None)));
            continue;
        }
        if host.gpus.is_empty() {
            skip(None, "no GPU".to_string());
        }
        let need_mib = ((req.vram_gb * 1024.0).ceil() as u64).max(MIN_FREE_VRAM_MIB);
        for gpu in &host.gpus {
            if let Some(r) = policy.find(&names, &host.machine, Some(gpu.index)) {
                skip(Some(gpu.index), format!("reserved: {}", r.reason));
            } else if let Some(l) = leases
                .iter()
                .find(|l| l.on_machine(host.machine_key()) && l.gpu_index == Some(gpu.index))
            {
                skip(Some(gpu.index), format!("leased by {}", l.owner));
            } else if gpu.vram_free_mib < need_mib {
                skip(
                    Some(gpu.index),
                    format!("{} MiB free, {need_mib} needed", gpu.vram_free_mib),
                );
            } else if gpu.util_pct >= BUSY_GPU_UTIL_PCT {
                skip(Some(gpu.index), format!("busy ({}%)", gpu.util_pct));
            } else {
                found.push((
                    gpu.util_pct / 10,
                    Reverse(gpu.vram_free_mib),
                    choice(Some(gpu.index)),
                ));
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
    found
        .into_iter()
        .min_by_key(|(load, free, _)| (*load, *free))
        .map(|(_, _, choice)| choice)
        .ok_or(skipped)
}
