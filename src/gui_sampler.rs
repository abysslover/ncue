//! Background telemetry sampler shared by the native X11 window and `--embed`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::gpu::GpuCollector;
use crate::gui::common::now_ms;
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
use crate::DashboardSnapshot;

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
    handle: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Collects one snapshot synchronously, then keeps refreshing it every
    /// `interval_ms`, calling `on_update` after each change. Dropping stops it.
    pub fn start(
        interval_ms: u64,
        ssh: Arc<SshManager>,
        probe_ssh: bool,
        on_update: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let mut proc = ProcCollector::new();
        let mut gpu = GpuCollector::new();
        proc.prime();
        if probe_ssh {
            ssh.probe_all_async();
        } else {
            ssh.probe_active_async();
        }
        thread::sleep(Duration::from_millis(90));
        let mut collect = move |ssh: &SshManager| {
            let (gpus, gpu_pids) = gpu.sample();
            let local = proc.sample(&gpu_pids);
            DashboardSnapshot {
                timestamp_ms: now_ms(),
                interval_ms,
                self_rss_kib: self_rss_kib(),
                local,
                gpus,
                nodes: ssh.snapshot_list(),
            }
        };
        let snapshot = Arc::new(Mutex::new(collect(&ssh)));
        let shared = Arc::new(Shared::default());
        let thread_snapshot = Arc::clone(&snapshot);
        let state = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("ncue-gui-poll".into())
            .stack_size(512 * 1024)
            .spawn(move || {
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
                                    .wait_timeout(wake, Duration::from_millis(interval_ms))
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
                    let next = collect(&ssh);
                    *thread_snapshot.lock().unwrap() = next;
                    on_update();
                }
            })
            .map_err(|e| format!("failed to spawn sampler: {e}"))?;
        Ok(Self {
            snapshot,
            shared,
            handle: Some(handle),
        })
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
        self.shared.notify();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
