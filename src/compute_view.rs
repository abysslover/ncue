//! What the GUI shows and toggles about reservations and leases. It reads the
//! same files as the broker, so it needs no socket.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::broker::lease_path;
use crate::policy::{self, policy_path, Policy};
use crate::schedule::{load_leases, Lease};

/// The default value is disabled: nothing is read, shown or written.
#[derive(Default)]
pub struct ComputeView {
    paths: Option<(PathBuf, PathBuf)>,
    policy: Policy,
    invalid: bool,
    leases: Vec<Lease>,
    checked: Option<Instant>,
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl ComputeView {
    pub fn system() -> Self {
        policy_path().map_or_else(Self::default, |p| Self::with_paths(p, lease_path()))
    }

    pub fn with_paths(policy: PathBuf, leases: PathBuf) -> Self {
        Self {
            paths: Some((policy, leases)),
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.paths.is_some()
    }

    /// Re-reads the files, at most once a second.
    pub fn refresh(&mut self) {
        let Some((policy, leases)) = &self.paths else {
            return;
        };
        if self
            .checked
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let loaded = Policy::load(policy);
        self.invalid = loaded.is_err();
        self.policy = loaded.unwrap_or_default();
        self.leases = load_leases(leases, unix_secs()).unwrap_or_default();
        self.checked = Some(Instant::now());
    }

    /// An unreadable policy shows everything as reserved, as the broker treats it.
    pub fn reserved(&self, host: &str, machine: &str, gpu: Option<u32>) -> bool {
        self.invalid || self.policy.find(&[host], machine, gpu).is_some()
    }

    /// `(owner, minutes left)` of the lease on one GPU.
    pub fn lease(&self, host: &str, machine: &str, gpu: u32) -> Option<(&str, u64)> {
        let machine = if machine.is_empty() { host } else { machine };
        self.leases
            .iter()
            .find(|l| l.on_machine(machine) && l.gpu_index == Some(gpu))
            .map(|l| {
                let left = l.expires_at.saturating_sub(unix_secs());
                (l.owner.as_str(), left.div_ceil(60))
            })
    }

    pub fn toggle(&mut self, host: &str, machine: &str, gpu: Option<u32>) {
        let Some((path, _)) = &self.paths else {
            return;
        };
        match policy::update(path, |p| {
            let reserved = p.find(&[host], machine, gpu).is_none();
            p.set(host, machine, gpu, reserved, "set in ncue GUI");
        }) {
            Ok(p) => {
                self.policy = p;
                self.invalid = false;
            }
            // A corrupt policy is kept for the owner to repair.
            Err(e) => eprintln!("ncue: {e}"),
        }
    }
}
