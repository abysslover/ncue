pub mod gpu;
pub mod gui;
pub mod json;
pub mod procfs;
pub mod server;
pub mod ssh;
pub mod tree;
pub mod tui;
#[cfg(windows)]
pub mod win_gui;
#[cfg(windows)]
pub mod win_proc;
#[cfg(unix)]
pub mod x11_gui;

use crate::gpu::GpuInfo;
use crate::json::Json;
use crate::procfs::LocalSnapshot;
use crate::ssh::RemoteNodeSnapshot;

pub struct DashboardSnapshot {
    pub timestamp_ms: u64,
    pub interval_ms: u64,
    pub self_rss_kib: u64,
    pub local: LocalSnapshot,
    pub gpus: Vec<GpuInfo>,
    pub nodes: Vec<RemoteNodeSnapshot>,
}

impl DashboardSnapshot {
    pub fn to_json(&self) -> String {
        let mut j = Json::with_capacity(24 * 1024);
        j.obj_begin();
        j.field_u64("ts", self.timestamp_ms);
        j.field_u64("interval_ms", self.interval_ms);
        j.field_u64("self_rss_kib", self.self_rss_kib);

        j.key("local");
        self.local.write_json(&mut j);

        j.key("gpus");
        j.arr_begin();
        for g in &self.gpus {
            g.write_json(&mut j);
        }
        j.arr_end();

        j.key("nodes");
        j.arr_begin();
        for n in &self.nodes {
            n.write_json(&mut j);
        }
        j.arr_end();

        j.obj_end();
        j.finish()
    }
}
