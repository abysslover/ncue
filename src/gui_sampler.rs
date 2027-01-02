//! Background telemetry sampler shared by the native X11 window and `--embed`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::gpu::{GpuCollector, GpuInfo, GpuPidUsage};
use crate::gui::common::now_ms;
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
use crate::DashboardSnapshot;

/// Async delta window before the first complete collection (CPU% + GPU + SSH + storage).
const FOLLOW_UP_MS: u64 = 120;

type GpuSample = (Vec<GpuInfo>, HashMap<u32, GpuPidUsage>);

#[derive(Default)]
struct Shared {
    paused: AtomicBool,
    parked: AtomicBool,
    stop: AtomicBool,
    focused_remote: Mutex<Option<String>>,
    wake: Mutex<bool>,
    signal: Condvar,
}

impl Shared {
    fn notify(&self) {
        let mut wake = self.wake.lock().unwrap();
        *wake = true;
        self.signal.notify_one();
    }
}

pub struct Sampler {
    snapshot: Arc<Mutex<DashboardSnapshot>>,
    shared: Arc<Shared>,
}

impl Sampler {
    /// Collects one fast, non-blocking snapshot synchronously (no sleep, no `nvidia-smi`,
    /// no SSH `/proc` walk, no PSS pass), then fills in CPU%, GPU, storage, and SSH nodes
    /// on the background thread after a short async delta window (`FOLLOW_UP_MS`).
    /// Dropping stops the background thread without blocking.
    pub fn start(
        interval_ms: u64,
        ssh: Arc<SshManager>,
        probe_ssh: bool,
        on_update: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let mut proc = ProcCollector::new();
        let initial = DashboardSnapshot {
            timestamp_ms: now_ms(),
            interval_ms,
            self_rss_kib: self_rss_kib(),
            local: proc.sample_fast_initial(),
            gpus: Vec::new(),
            nodes: ssh.snapshot_list(),
        };
        let snapshot = Arc::new(Mutex::new(initial));
        let shared = Arc::new(Shared::default());
        let mut next_wait_ms = interval_ms.min(FOLLOW_UP_MS);
        let thread_snapshot = Arc::clone(&snapshot);
        let state = Arc::clone(&shared);
        thread::Builder::new()
            .name("ncue-gui-poll".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut gpu: Option<GpuCollector> = None;
                let mut ssh_started = false;
                let mut last_disc = Instant::now();
                let mut last_active_probe = Instant::now();
                let mut last_focused_probe = Instant::now() - Duration::from_secs(10);
                while !state.stop.load(Ordering::Relaxed) {
                    let forced = {
                        let mut wake = state.wake.lock().unwrap();
                        if !*wake {
                            // A parked sampler sleeps with no timeout: zero wakeups.
                            wake = if state.parked.load(Ordering::Relaxed) {
                                state.signal.wait(wake).unwrap()
                            } else {
                                state
                                    .signal
                                    .wait_timeout(
                                        wake,
                                        Duration::from_millis(std::mem::replace(
                                            &mut next_wait_ms,
                                            interval_ms,
                                        )),
                                    )
                                    .unwrap()
                                    .0
                            };
                        }
                        std::mem::replace(&mut *wake, false)
                    };
                    if state.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if state.parked.load(Ordering::Relaxed) {
                        continue;
                    }
                    if !ssh_started {
                        ssh.refresh_discovery();
                        if probe_ssh {
                            ssh.probe_all_async();
                        } else {
                            ssh.probe_active_async();
                        }
                        ssh_started = true;
                        last_disc = Instant::now();
                        last_active_probe = Instant::now();
                    }
                    if state.paused.load(Ordering::Relaxed) {
                        if forced {
                            thread_snapshot.lock().unwrap().nodes = ssh.snapshot_list();
                            on_update();
                        }
                        continue;
                    }
                    if last_disc.elapsed() >= Duration::from_secs(5) {
                        ssh.refresh_discovery();
                        last_disc = Instant::now();
                    }
                    if last_active_probe.elapsed() >= Duration::from_secs(12) {
                        ssh.probe_active_async();
                        last_active_probe = Instant::now();
                    }
                    if last_focused_probe.elapsed() >= Duration::from_secs(3) {
                        if let Some(ref alias) = *state.focused_remote.lock().unwrap() {
                            ssh.probe_viewed_async(alias);
                        }
                        last_focused_probe = Instant::now();
                    }
                    let (gpus, gpu_pids): GpuSample =
                        gpu.get_or_insert_with(GpuCollector::new).sample();
                    if state.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let local = proc.sample(&gpu_pids);
                    if state.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let next = DashboardSnapshot {
                        timestamp_ms: now_ms(),
                        interval_ms,
                        self_rss_kib: self_rss_kib(),
                        local,
                        gpus,
                        nodes: ssh.snapshot_list(),
                    };
                    *thread_snapshot.lock().unwrap() = next;
                    on_update();
                }
            })
            .map_err(|e| format!("failed to spawn sampler: {e}"))?;
        Ok(Self { snapshot, shared })
    }

    pub fn snapshot(&self) -> MutexGuard<'_, DashboardSnapshot> {
        self.snapshot.lock().unwrap()
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    /// Parking stops all collection until unparked; unparking samples at once.
    pub fn set_parked(&self, parked: bool) {
        self.shared.parked.store(parked, Ordering::Relaxed);
        self.shared.notify();
    }

    pub fn set_focused_remote(&self, alias: Option<String>) {
        *self.shared.focused_remote.lock().unwrap() = alias;
    }

    pub fn refresh_now(&self) {
        self.shared.notify();
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Not joined: a collection in progress can take over a second, and a
        // closing window or tab must not wait for it. The thread then exits.
        self.shared.notify();
    }
}
