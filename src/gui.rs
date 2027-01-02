use std::process::{Command, Stdio};

#[cfg(unix)]
use std::env;

/// Checks if a graphical X11 display is actually available for the native X11 GUI.
/// Never returns `true` for pure Wayland sessions without XWayland (`DISPLAY`).
#[cfg(unix)]
pub fn has_x11_display() -> bool {
    if env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        // Pure Wayland session without XWayland DISPLAY cannot open X11 windows.
        return false;
    }
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
        return false;
    }
    if let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if matches!(k, "DISPLAY" | "XAUTHORITY") && !v.is_empty() {
                        env::set_var(k, v);
                    }
                }
            }
        }
    }
    env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(windows)]
pub fn has_x11_display() -> bool {
    true
}

/// Checks if any graphical desktop display (X11 or Wayland) is available (e.g., for opening a browser).
#[cfg(unix)]
pub fn has_display() -> bool {
    if env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    {
        return true;
    }
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
        return false;
    }
    if let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if matches!(k, "DISPLAY" | "WAYLAND_DISPLAY" | "XAUTHORITY") && !v.is_empty() {
                        env::set_var(k, v);
                    }
                }
            }
        }
    }
    env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(windows)]
pub fn has_display() -> bool {
    true
}

/// Opens the URL in the user's normal web browser (`web` mode).
#[cfg(unix)]
pub fn open_in_browser(url: &str) -> Result<String, String> {
    if !has_display() {
        return Err("no DISPLAY/WAYLAND_DISPLAY available".to_string());
    }
    for bin in ["xdg-open", "google-chrome", "firefox"] {
        if command_exists(bin) {
            let res = Command::new(bin)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if res.is_ok() {
                return Ok(bin.to_string());
            }
        }
    }
    Err("no browser opener (xdg-open / chrome / firefox) found in PATH".to_string())
}

#[cfg(windows)]
pub fn open_in_browser(url: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| "cmd-start".to_string())
        .map_err(|e| format!("failed to open browser: {e}"))
}

#[cfg(unix)]
fn command_exists(name: &str) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

/// Active display monitor geometry in virtual desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

impl MonitorRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && px < self.x.saturating_add(self.w)
            && py >= self.y
            && py < self.y.saturating_add(self.h)
    }

    pub fn area(&self) -> i64 {
        (self.w.max(0) as i64) * (self.h.max(0) as i64)
    }

    pub fn dist2_to(&self, px: i32, py: i32) -> i64 {
        let clamped_x = px.clamp(self.x, self.x.saturating_add(self.w.saturating_sub(1)));
        let clamped_y = py.clamp(self.y, self.y.saturating_add(self.h.saturating_sub(1)));
        let dx = (px as i64) - (clamped_x as i64);
        let dy = (py as i64) - (clamped_y as i64);
        dx * dx + dy * dy
    }
}

/// Parse `"<x>,<y>"` caller window center coordinates (e.g. from `NCUE_CALLER_XY`).
pub fn parse_caller_xy(raw: &str) -> Option<(i32, i32)> {
    let (xs, ys) = raw.trim().split_once(',')?;
    let x = xs.trim().parse::<i32>().ok()?;
    let y = ys.trim().parse::<i32>().ok()?;
    Some((x, y))
}

/// Read `NCUE_CALLER_XY="<x>,<y>"` from the environment if set and valid.
pub fn caller_xy_from_env() -> Option<(i32, i32)> {
    std::env::var("NCUE_CALLER_XY")
        .ok()
        .and_then(|s| parse_caller_xy(&s))
}

/// Choose which monitor `ncue` should open maximized on:
/// - 0 monitors -> `None` (caller falls back to screen dimensions).
/// - 1 monitor  -> that single monitor.
/// - 2+ monitors -> a monitor **other than** the one containing `caller_xy` (so launching `ncue`
///   from a caller window like Lico does not cover it). Among remaining monitors, prefers the
///   primary monitor (if not the caller monitor), then largest area, then earliest index.
pub fn select_target_monitor(
    monitors: &[MonitorRect],
    caller_xy: Option<(i32, i32)>,
) -> Option<MonitorRect> {
    if monitors.is_empty() {
        return None;
    }
    if monitors.len() == 1 {
        return Some(monitors[0]);
    }
    let caller_idx = match caller_xy {
        Some((cx, cy)) => monitors
            .iter()
            .position(|m| m.contains(cx, cy))
            .unwrap_or_else(|| {
                monitors
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, m)| m.dist2_to(cx, cy))
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            }),
        None => monitors.iter().position(|m| m.primary).unwrap_or(0),
    };
    monitors
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != caller_idx)
        .max_by(|(ia, a), (ib, b)| {
            a.primary
                .cmp(&b.primary)
                .then_with(|| a.area().cmp(&b.area()))
                .then_with(|| ib.cmp(ia))
        })
        .map(|(_, m)| *m)
}

/// Platform-agnostic native GUI engine shared by Linux X11 (`x11_gui`) and Windows Win32 (`win_gui`).
///
/// All coordinates passed through `DrawSurface` and `Canvas` are logical 96-DPI pixels:
/// - `win_gui` scales logical pixels by `dpi / 96` inside its `DrawSurface` implementation.
/// - `x11_gui` renders 1:1 while reporting its loaded font's `char_w()`.
pub mod common {
    use std::collections::HashSet;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::broker::LOCAL_HOST;
    use crate::compute_view::ComputeView;
    use crate::gpu::GpuInfo;
    use crate::procfs::{LocalSnapshot, StorageMount};
    use crate::ssh::{first_slurm_node, RemoteNodeSnapshot, SlurmClusterInfo, SshManager};
    use crate::tree::{build_process_tree_picked, process_matches_query, ProcPick, TreeSort};
    use crate::DashboardSnapshot;

    // -------------------------------------------------------------------------
    // Shared 24-bit RGB Theme Palette (0xRRGGBB)
    // -------------------------------------------------------------------------

    pub const BG: u32 = 0x0b0f14;
    pub const STRIP_BG: u32 = 0x0e131b;
    pub const PANEL: u32 = 0x121821;
    pub const PANEL2: u32 = 0x171f2b;
    pub const HOVER_BG: u32 = 0x161f2c;
    pub const BTN_HOVER_BG: u32 = 0x1c2736;
    pub const ROW_DIV: u32 = 0x18202c;
    pub const ROW_ALT: u32 = 0x0f151d;
    pub const MODAL_BG: u32 = 0x0d1520;
    pub const SHADOW: u32 = 0x05080c;
    pub const BORDER: u32 = 0x232f40;
    pub const CTRL_BORDER: u32 = 0x5b708c;
    pub const SUBCARD_BORDER: u32 = 0x1e293b;
    pub const BORDER_SUBTLE: u32 = 0x1b2432;
    pub const TEXT: u32 = 0xe6edf5;
    pub const TEXT_DARK: u32 = 0x04131c;
    pub const MUTED: u32 = 0x8b9bb0;
    pub const ACCENT: u32 = 0x38bdf8;
    pub const ACCENT_BG: u32 = 0x102638;
    pub const HOST_VAL: u32 = 0x7dd3fc;
    pub const GREEN: u32 = 0x22c55e;
    pub const OK: u32 = GREEN;
    pub const OK_BG: u32 = 0x0f291c;
    pub const OK_BORDER: u32 = 0x1e4d32;
    pub const OK_TEXT: u32 = 0x86efac;
    pub const TAG_OK_BG: u32 = 0x173322;
    pub const AMBER: u32 = 0xf59e0b;
    pub const WARN: u32 = AMBER;
    pub const WARN_BG: u32 = 0x2c1c09;
    pub const WARN_BORDER: u32 = 0x78350f;
    pub const WARN_TEXT: u32 = 0xfcd34d;
    pub const WARN_DARK: u32 = 0x1a1204;
    pub const RED: u32 = 0xef4444;
    pub const HOT: u32 = RED;
    pub const HOT_BG: u32 = 0x2c1215;
    pub const HOT_BORDER: u32 = 0x7f1d1d;
    pub const HOT_TEXT: u32 = 0xfecaca;
    pub const HOT_ROW: u32 = 0xfca5a5;
    pub const PURPLE: u32 = 0xa855f7;
    pub const GPU: u32 = PURPLE;
    pub const GPU_TEXT: u32 = 0xd8b4fe;
    pub const GPU_CHIP_BG: u32 = 0x1f1430;
    pub const GPU_CHIP_TEXT: u32 = 0xe9d5ff;
    pub const KIND_BG: u32 = 0x26163b;
    pub const KIND_BORDER: u32 = 0x581c87;
    pub const FS_PILL_BG: u32 = 0x102436;
    pub const FS_PILL_BORDER: u32 = 0x3c6082;
    pub const FS_PILL_TEXT: u32 = 0xbae6fd;
    pub const CACHED: u32 = 0x2563eb;
    pub const TRACK: u32 = 0x17202e;

    // -------------------------------------------------------------------------
    // Zero-Crate Surface Abstraction
    // -------------------------------------------------------------------------

    /// Minimal 2D drawing surface implemented by each native platform backend (X11 / Win32 / mock).
    ///
    /// Coordinates are logical 96-DPI pixels; text `y` coordinates follow baseline alignment.
    pub trait DrawSurface {
        fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32);
        fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32);
        fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32);
        fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32);
        fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32);

        /// Optional bold variant; falls back to `text` for minimal surfaces.
        fn text_bold(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            self.text(x, y, s, rgb);
        }

        fn char_w(&self) -> i32 {
            8
        }

        fn big_char_w(&self) -> i32 {
            12
        }

        fn is_windows(&self) -> bool {
            false
        }

        /// Inside a host tab there is no companion web server to open.
        fn is_embedded(&self) -> bool {
            false
        }
    }

    // -------------------------------------------------------------------------
    // Color, Unit Format & Scroll Range Helpers
    // -------------------------------------------------------------------------

    pub fn fmt_scroll_range(scroll: usize, visible: usize, total: usize) -> Option<String> {
        if visible == 0 || total <= visible {
            return None;
        }
        let max_scroll = total.saturating_sub(visible);
        let start_idx = scroll.min(max_scroll);
        let start = start_idx + 1;
        let end = (start_idx + visible).min(total);
        Some(format!("[{start}-{end}/{total}]"))
    }

    fn compose_panel_right(panel_w: i32, cw: i32, hint: &str, range: Option<&str>) -> String {
        match range {
            Some(r) => {
                if !hint.is_empty() {
                    let combined = format!("{hint} {r}");
                    let combined_w = (combined.chars().count() as i32) * cw + 16;
                    if panel_w > combined_w + 110 {
                        return combined;
                    }
                }
                r.to_string()
            }
            None => hint.to_string(),
        }
    }

    pub fn pct_color(pct: f64) -> u32 {
        if pct >= 85.0 {
            HOT
        } else if pct >= 60.0 {
            WARN
        } else if pct >= 30.0 {
            ACCENT
        } else {
            OK
        }
    }

    pub fn status_color(status: &str) -> u32 {
        match status {
            "online" => OK,
            "probing" => WARN,
            "offline" => HOT,
            _ => MUTED,
        }
    }

    pub fn slurm_state_color(st: &str) -> u32 {
        let up = st.to_ascii_uppercase();
        if up.contains("DOWN")
            || up.contains("DRAIN")
            || up.contains("FAIL")
            || up.contains("NOT_RESP")
        {
            HOT
        } else if up.contains("MIX") || up.contains("RESV") || up.contains("MAINT") {
            WARN
        } else if up.contains("ALLOC") {
            GPU_TEXT
        } else {
            OK
        }
    }

    pub fn trunc_chars(s: &str, max: usize) -> String {
        s.chars().take(max).collect()
    }

    pub fn wrap_chars(s: &str, width: usize, max_lines: usize) -> Vec<String> {
        let chars: Vec<char> = s.chars().collect();
        if chars.len() <= width {
            return vec![s.to_string()];
        }
        let mut out = Vec::with_capacity(max_lines);
        let mut pos = 0;
        for line_idx in 0..max_lines {
            let rem = chars.len().saturating_sub(pos);
            if rem <= width {
                out.push(chars[pos..].iter().collect());
                break;
            }
            if line_idx + 1 == max_lines {
                let cut = width.saturating_sub(2);
                let mut l: String = chars[pos..pos + cut].iter().collect();
                l.push_str("..");
                out.push(l);
                break;
            }
            out.push(chars[pos..pos + width].iter().collect());
            pos += width;
        }
        out
    }

    pub fn fmt_mib(mib: u64) -> String {
        if mib >= 1024 {
            format!("{:.1}G", mib as f64 / 1024.0)
        } else {
            format!("{mib}M")
        }
    }

    pub fn fmt_kib(kib: u64) -> String {
        const KIB_PER_TIB: u64 = 1024 * 1024 * 1024;
        const KIB_PER_GIB: u64 = 1024 * 1024;
        if kib >= KIB_PER_TIB {
            format!("{:.1}T", kib as f64 / KIB_PER_TIB as f64)
        } else if kib >= KIB_PER_GIB {
            format!("{:.1}G", kib as f64 / KIB_PER_GIB as f64)
        } else if kib >= 1024 {
            format!("{:.0}M", kib as f64 / 1024.0)
        } else {
            format!("{kib}K")
        }
    }

    fn storage_pct_color(pct: f64) -> u32 {
        if pct >= 85.0 {
            HOT
        } else if pct >= 70.0 {
            WARN
        } else {
            OK
        }
    }

    fn is_local_storage_mount(m: &StorageMount) -> bool {
        let fs = m.fs_type.to_ascii_lowercase();
        if fs.starts_with("fuse.")
            || matches!(
                fs.as_str(),
                "nfs" | "nfs4" | "cifs" | "smb" | "smb3" | "sshfs" | "davfs" | "rclone" | "9p"
            )
        {
            return false;
        }
        !m.source.starts_with("//") && !m.source.contains(":/")
    }

    pub fn fmt_uptime(sec: u64) -> String {
        let d = sec / 86400;
        let h = (sec % 86400) / 3600;
        let m = (sec % 3600) / 60;
        if d > 0 {
            format!("{d}d {h:02}h{m:02}m")
        } else {
            format!("{h:02}h{m:02}m")
        }
    }

    pub fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    #[cfg(unix)]
    pub fn launch_web_companion() {
        if let Ok(exe) = std::env::current_exe() {
            if let Ok(mut child) = Command::new(exe)
                .arg("web")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let _ = std::thread::Builder::new()
                    .name("ncue-web-reap".into())
                    .stack_size(128 * 1024)
                    .spawn(move || {
                        let _ = child.wait();
                    });
            }
        }
    }

    #[cfg(windows)]
    pub fn launch_web_companion() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe)
                .arg("web")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }

    // -------------------------------------------------------------------------
    // Shared State, Hit/Hover/Scroll Geometry, and Action Types
    // -------------------------------------------------------------------------

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ViewTab {
        Local,
        Ssh,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SortKey {
        Mem,
        Cpu,
        Gpu,
        Pid,
    }

    impl SortKey {
        pub fn to_tree_sort(self) -> TreeSort {
            match self {
                Self::Mem => TreeSort::Mem,
                Self::Cpu => TreeSort::Cpu,
                Self::Gpu => TreeSort::Gpu,
                Self::Pid => TreeSort::Pid,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ProcMode {
        Tree,
        Flat,
        Storage,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum HostFocus {
        Local,
        Remote(String),
    }

    impl HostFocus {
        pub fn is_local(&self) -> bool {
            matches!(self, Self::Local)
        }

        pub fn remote_alias(&self) -> Option<&str> {
            match self {
                Self::Local => None,
                Self::Remote(alias) => Some(alias.as_str()),
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum HitAction {
        Tab(ViewTab),
        Sort(SortKey),
        ProbeAll,
        ProbeOne(String),
        TogglePause,
        OpenWeb,
        SelectGroup(String),
        ClearFilter,
        SelectGpu(u32),
        /// Reserves or frees a host (`gpu == None`) or one of its GPUs.
        ToggleReserve {
            host: String,
            machine: String,
            gpu: Option<u32>,
        },
        ToggleTreeNode(u32),
        ToggleTreeMode,
        SetProcMode(ProcMode),
        ToggleExpandAll,
        FocusLocal,
        FocusRemote(String),
        FocusJump(String, String),
        ToggleHelp,
        StartSearch,
    }

    #[derive(Clone, Debug)]
    pub struct HitRect {
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
        pub action: HitAction,
    }

    impl HitRect {
        pub fn contains(&self, px: i32, py: i32) -> bool {
            self.w > 0
                && self.h > 0
                && px >= self.x
                && px <= self.x + self.w
                && py >= self.y
                && py <= self.y + self.h
        }
    }

    #[derive(Clone, Debug)]
    pub struct NodeSpecBar {
        pub tag: String,
        pub spec: String,
        pub value: String,
        pub pct: f64,
        pub secondary_pct: f64,
        pub color: u32,
        pub secondary_color: u32,
        pub tag_color: u32,
    }

    #[derive(Clone, Debug)]
    pub struct NodeGpuChip {
        pub label: String,
        pub vram_pct: f64,
        pub bar_color: u32,
    }

    #[derive(Clone, Debug)]
    pub struct NodeSpecCard {
        pub header: String,
        pub badge: String,
        pub badge_color: u32,
        pub meta: String,
        pub bars: Vec<NodeSpecBar>,
        pub gpu_chips: Vec<NodeGpuChip>,
        pub footer: Vec<(String, u32)>,
    }

    #[derive(Clone, Debug)]
    pub struct HoverZone {
        pub id: u64,
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
        pub title: String,
        pub stats: String,
        pub cwd: String,
        pub cmdline: String,
        pub card: Option<NodeSpecCard>,
    }

    impl HoverZone {
        pub fn contains(&self, px: i32, py: i32) -> bool {
            self.w > 0
                && self.h > 0
                && px >= self.x
                && px <= self.x + self.w
                && py >= self.y
                && py <= self.y + self.h
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ScrollTarget {
        Groups,
        Processes,
        SlurmNodes,
        SlurmJobs,
        SshNodes,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ScrollZone {
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
        pub target: ScrollTarget,
    }

    impl ScrollZone {
        pub fn contains(&self, px: i32, py: i32) -> bool {
            self.w > 0
                && self.h > 0
                && px >= self.x
                && px <= self.x + self.w
                && py >= self.y
                && py <= self.y + self.h
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NavKey {
        Escape,
        Return,
        Backspace,
        Up,
        Down,
        PageUp,
        PageDown,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct ActionEffect {
        pub redraw: bool,
        pub quit: bool,
        pub launch_web: bool,
        pub force_refresh: bool,
        pub paused_changed: Option<bool>,
        pub focused_remote_changed: bool,
    }

    pub struct HostView<'a> {
        pub local: &'a LocalSnapshot,
        pub gpus: &'a [GpuInfo],
        pub nodes: &'a [RemoteNodeSnapshot],
        pub remote_meta: Option<&'a RemoteNodeSnapshot>,
        pub host_local: &'a LocalSnapshot,
        pub host_local_gpus: &'a [GpuInfo],
    }

    pub struct UiState {
        pub tab: ViewTab,
        pub host_focus: HostFocus,
        pub sort: SortKey,
        pub proc_mode: ProcMode,
        pub paused: bool,
        pub probe_ssh: bool,
        pub group_filter: Option<String>,
        pub gpu_filter: Option<u32>,
        /// Reservations and leases; disabled unless a frontend turns it on.
        pub compute: ComputeView,
        pub search_active: bool,
        pub search_query: String,
        pub show_help: bool,
        pub expand_all: bool,
        pub expanded_pids: HashSet<u32>,
        pub proc_scroll: usize,
        pub group_scroll: usize,
        pub slurm_node_scroll: usize,
        pub slurm_job_scroll: usize,
        pub node_scroll: usize,
        pub mouse_x: i32,
        pub mouse_y: i32,
        pub hovered_id: Option<u64>,
        pub hovered_hit: Option<usize>,
    }

    impl UiState {
        pub fn new(probe_ssh: bool) -> Self {
            Self {
                tab: ViewTab::Local,
                host_focus: HostFocus::Local,
                sort: SortKey::Mem,
                proc_mode: ProcMode::Tree,
                paused: false,
                probe_ssh,
                group_filter: None,
                gpu_filter: None,
                compute: ComputeView::default(),
                search_active: false,
                search_query: String::new(),
                show_help: false,
                expand_all: false,
                expanded_pids: HashSet::new(),
                proc_scroll: 0,
                group_scroll: 0,
                slurm_node_scroll: 0,
                slurm_job_scroll: 0,
                node_scroll: 0,
                mouse_x: -1,
                mouse_y: -1,
                hovered_id: None,
                hovered_hit: None,
            }
        }

        pub fn active_remote(&self) -> Option<&str> {
            self.host_focus.remote_alias()
        }

        pub fn active_remote_owned(&self) -> Option<String> {
            self.host_focus.remote_alias().map(str::to_string)
        }

        pub fn reset_host_view_state(&mut self) {
            self.group_filter = None;
            self.gpu_filter = None;
            self.search_query.clear();
            self.search_active = false;
            self.expanded_pids.clear();
            self.proc_scroll = 0;
            self.group_scroll = 0;
            self.slurm_node_scroll = 0;
            self.slurm_job_scroll = 0;
            self.hovered_id = None;
        }

        pub fn update_hover(
            &mut self,
            mx: i32,
            my: i32,
            hits: &[HitRect],
            hovers: &[HoverZone],
        ) -> bool {
            self.mouse_x = mx;
            self.mouse_y = my;
            let next_hover = hover_id_at(hovers, mx, my);
            let next_hit = hit_index_at(hits, mx, my);
            if next_hover != self.hovered_id || next_hit != self.hovered_hit {
                self.hovered_id = next_hover;
                self.hovered_hit = next_hit;
                true
            } else {
                false
            }
        }

        pub fn clear_hover(&mut self) -> bool {
            self.mouse_x = -1;
            self.mouse_y = -1;
            if self.hovered_id.is_some() || self.hovered_hit.is_some() {
                self.hovered_id = None;
                self.hovered_hit = None;
                true
            } else {
                false
            }
        }

        pub fn apply_hit_action(
            &mut self,
            action: &HitAction,
            ssh: &Arc<SshManager>,
        ) -> ActionEffect {
            let mut eff = ActionEffect {
                redraw: true,
                ..ActionEffect::default()
            };
            match action {
                HitAction::Tab(t) => self.tab = *t,
                HitAction::FocusLocal => {
                    self.tab = ViewTab::Local;
                    self.host_focus = HostFocus::Local;
                    self.reset_host_view_state();
                    eff.focused_remote_changed = true;
                }
                HitAction::FocusRemote(alias) => {
                    self.tab = ViewTab::Local;
                    let changed = self.active_remote() != Some(alias.as_str());
                    self.host_focus = HostFocus::Remote(alias.clone());
                    if changed {
                        self.reset_host_view_state();
                    }
                    eff.focused_remote_changed = true;
                    eff.force_refresh = true;
                    ssh.probe_viewed_async(alias);
                }
                HitAction::FocusJump(jump, node) => {
                    let alias = ssh.ensure_jump_node(jump, node);
                    self.tab = ViewTab::Local;
                    let changed = self.active_remote() != Some(alias.as_str());
                    self.host_focus = HostFocus::Remote(alias.clone());
                    if changed {
                        self.reset_host_view_state();
                    }
                    eff.focused_remote_changed = true;
                    eff.force_refresh = true;
                    ssh.probe_viewed_async(&alias);
                }
                HitAction::Sort(s) => {
                    self.sort = *s;
                    self.proc_scroll = 0;
                }
                HitAction::ProbeAll => {
                    ssh.refresh_discovery();
                    ssh.probe_all_async();
                    eff.force_refresh = true;
                }
                HitAction::ProbeOne(alias) => {
                    ssh.probe_one_async(alias);
                    eff.force_refresh = true;
                }
                HitAction::TogglePause => {
                    self.paused = !self.paused;
                    eff.paused_changed = Some(self.paused);
                }
                HitAction::OpenWeb => {
                    eff.launch_web = true;
                }
                HitAction::SelectGroup(name) => {
                    if self.group_filter.as_deref() == Some(name.as_str()) {
                        self.group_filter = None;
                    } else {
                        self.group_filter = Some(name.clone());
                    }
                    self.proc_scroll = 0;
                }
                HitAction::SelectGpu(idx) => {
                    self.gpu_filter = (self.gpu_filter != Some(*idx)).then_some(*idx);
                    if self.proc_mode == ProcMode::Storage {
                        self.proc_mode = ProcMode::Tree;
                    }
                    self.proc_scroll = 0;
                }
                HitAction::ToggleReserve { host, machine, gpu } => {
                    self.compute.toggle(host, machine, *gpu);
                }
                HitAction::ClearFilter => {
                    self.group_filter = None;
                    self.gpu_filter = None;
                    self.search_query.clear();
                    self.search_active = false;
                    self.proc_scroll = 0;
                }
                HitAction::ToggleHelp => {
                    self.show_help = !self.show_help;
                    self.hovered_id = None;
                    self.hovered_hit = None;
                }
                HitAction::StartSearch => {
                    self.show_help = false;
                    self.search_active = !self.search_active;
                }
                HitAction::ToggleTreeNode(pid) => {
                    if self.expand_all {
                        self.expand_all = false;
                        self.expanded_pids.clear();
                    } else if !self.expanded_pids.remove(pid) {
                        self.expanded_pids.insert(*pid);
                    }
                }
                HitAction::ToggleTreeMode => {
                    self.proc_mode = match self.proc_mode {
                        ProcMode::Tree => ProcMode::Flat,
                        ProcMode::Flat | ProcMode::Storage => ProcMode::Tree,
                    };
                    self.proc_scroll = 0;
                }
                HitAction::SetProcMode(mode) => {
                    self.proc_mode = *mode;
                    self.proc_scroll = 0;
                }
                HitAction::ToggleExpandAll => {
                    self.expand_all = !self.expand_all;
                    if !self.expand_all {
                        self.expanded_pids.clear();
                    }
                    self.proc_scroll = 0;
                }
            }
            eff
        }

        /// Handles a primary mouse click at logical `(x, y)`.
        /// While the help modal is open, any click dismisses it without clicking through.
        pub fn apply_click(
            &mut self,
            x: i32,
            y: i32,
            hits: &[HitRect],
            ssh: &Arc<SshManager>,
        ) -> ActionEffect {
            if self.show_help {
                self.show_help = false;
                self.hovered_id = None;
                self.hovered_hit = None;
                return ActionEffect {
                    redraw: true,
                    ..ActionEffect::default()
                };
            }
            if let Some(idx) = hit_index_at(hits, x, y) {
                let act = hits[idx].action.clone();
                return self.apply_hit_action(&act, ssh);
            }
            ActionEffect::default()
        }

        /// Applies mouse-wheel scrolling routed by hovered `ScrollZone`.
        ///
        /// Sign convention: `delta_rows < 0` scrolls UP (toward row 0), `delta_rows > 0` scrolls DOWN.
        /// Returns `false` (and consumes the event) when `show_help` is open or `delta_rows == 0`.
        pub fn apply_wheel(
            &mut self,
            x: i32,
            y: i32,
            delta_rows: i32,
            scroll_zones: &[ScrollZone],
        ) -> bool {
            if self.show_help || delta_rows == 0 {
                return false;
            }
            let target = scroll_target_at(scroll_zones, x, y).unwrap_or(match self.tab {
                ViewTab::Local => ScrollTarget::Processes,
                ViewTab::Ssh => ScrollTarget::SshNodes,
            });
            let counter = match target {
                ScrollTarget::Groups => &mut self.group_scroll,
                ScrollTarget::Processes => &mut self.proc_scroll,
                ScrollTarget::SlurmNodes => &mut self.slurm_node_scroll,
                ScrollTarget::SlurmJobs => &mut self.slurm_job_scroll,
                ScrollTarget::SshNodes => &mut self.node_scroll,
            };
            if delta_rows < 0 {
                *counter = counter.saturating_sub(delta_rows.unsigned_abs() as usize);
            } else {
                *counter = counter.saturating_add(delta_rows as usize);
            }
            true
        }

        /// Handles printable character input identically across X11 and Win32.
        pub fn apply_char(&mut self, ch: char, ssh: &Arc<SshManager>) -> ActionEffect {
            if self.search_active {
                if !ch.is_control() && self.search_query.chars().count() < 48 {
                    self.search_query.push(ch);
                    self.proc_scroll = 0;
                    return ActionEffect {
                        redraw: true,
                        ..ActionEffect::default()
                    };
                }
                return ActionEffect::default();
            }
            if !ch.is_ascii() {
                return ActionEffect::default();
            }
            match ch {
                'q' | 'Q' => ActionEffect {
                    quit: true,
                    ..ActionEffect::default()
                },
                '?' | 'h' | 'H' => self.apply_hit_action(&HitAction::ToggleHelp, ssh),
                '/' => {
                    self.show_help = false;
                    self.search_active = true;
                    self.tab = ViewTab::Local;
                    ActionEffect {
                        redraw: true,
                        ..ActionEffect::default()
                    }
                }
                '1' => self.apply_hit_action(&HitAction::FocusLocal, ssh),
                '2' => self.apply_hit_action(&HitAction::Tab(ViewTab::Ssh), ssh),
                'm' | 'M' => self.apply_hit_action(&HitAction::Sort(SortKey::Mem), ssh),
                'c' | 'C' => self.apply_hit_action(&HitAction::Sort(SortKey::Cpu), ssh),
                'g' | 'G' => self.apply_hit_action(&HitAction::Sort(SortKey::Gpu), ssh),
                'p' | 'P' => self.apply_hit_action(&HitAction::Sort(SortKey::Pid), ssh),
                's' | 'S' => self.apply_hit_action(&HitAction::ProbeAll, ssh),
                ' ' => self.apply_hit_action(&HitAction::TogglePause, ssh),
                'w' | 'W' => self.apply_hit_action(&HitAction::OpenWeb, ssh),
                't' | 'T' => self.apply_hit_action(&HitAction::ToggleTreeMode, ssh),
                'd' | 'D' => {
                    let next = if self.proc_mode == ProcMode::Storage {
                        ProcMode::Tree
                    } else {
                        ProcMode::Storage
                    };
                    self.apply_hit_action(&HitAction::SetProcMode(next), ssh)
                }
                'e' | 'E' => self.apply_hit_action(&HitAction::ToggleExpandAll, ssh),
                _ => ActionEffect::default(),
            }
        }

        /// Handles navigation / control keys identically across X11 and Win32.
        pub fn apply_nav_key(&mut self, key: NavKey, ssh: &Arc<SshManager>) -> ActionEffect {
            match key {
                NavKey::Escape => {
                    if self.search_active {
                        self.search_active = false;
                        self.search_query.clear();
                        self.proc_scroll = 0;
                        return ActionEffect {
                            redraw: true,
                            ..ActionEffect::default()
                        };
                    }
                    if self.show_help {
                        self.show_help = false;
                        self.hovered_id = None;
                        self.hovered_hit = None;
                        return ActionEffect {
                            redraw: true,
                            ..ActionEffect::default()
                        };
                    }
                    ActionEffect {
                        quit: true,
                        ..ActionEffect::default()
                    }
                }
                NavKey::Return => {
                    if self.search_active {
                        self.search_active = false;
                        ActionEffect {
                            redraw: true,
                            ..ActionEffect::default()
                        }
                    } else {
                        ActionEffect::default()
                    }
                }
                NavKey::Backspace => {
                    if self.search_active {
                        self.search_query.pop();
                        self.proc_scroll = 0;
                        ActionEffect {
                            redraw: true,
                            ..ActionEffect::default()
                        }
                    } else if self.group_filter.is_some()
                        || self.gpu_filter.is_some()
                        || !self.search_query.is_empty()
                    {
                        self.group_filter = None;
                        self.gpu_filter = None;
                        self.search_query.clear();
                        self.proc_scroll = 0;
                        ActionEffect {
                            redraw: true,
                            ..ActionEffect::default()
                        }
                    } else if let Some(cur) = self.active_remote_owned() {
                        if let Some((head, _)) = cur.split_once('/') {
                            self.apply_hit_action(&HitAction::FocusRemote(head.to_string()), ssh)
                        } else {
                            self.apply_hit_action(&HitAction::FocusLocal, ssh)
                        }
                    } else {
                        ActionEffect::default()
                    }
                }
                NavKey::Up | NavKey::Down | NavKey::PageUp | NavKey::PageDown => {
                    if self.show_help {
                        return ActionEffect::default();
                    }
                    let delta: isize = match key {
                        NavKey::Up => -1,
                        NavKey::Down => 1,
                        NavKey::PageUp => -10,
                        NavKey::PageDown => 10,
                        _ => 0,
                    };
                    let counter = match self.tab {
                        ViewTab::Local => &mut self.proc_scroll,
                        ViewTab::Ssh => &mut self.node_scroll,
                    };
                    if delta < 0 {
                        *counter = counter.saturating_sub(delta.unsigned_abs());
                    } else {
                        *counter = counter.saturating_add(delta as usize);
                    }
                    ActionEffect {
                        redraw: true,
                        ..ActionEffect::default()
                    }
                }
            }
        }
    }

    pub fn reset_host_view_state(ui: &mut UiState) {
        ui.reset_host_view_state();
    }

    pub fn hit_index_at(hits: &[HitRect], mx: i32, my: i32) -> Option<usize> {
        if mx < 0 || my < 0 {
            return None;
        }
        hits.iter().position(|h| h.contains(mx, my))
    }

    pub fn hover_id_at(hovers: &[HoverZone], mx: i32, my: i32) -> Option<u64> {
        if mx < 0 || my < 0 {
            return None;
        }
        hovers.iter().find(|z| z.contains(mx, my)).map(|z| z.id)
    }

    pub fn scroll_target_at(zones: &[ScrollZone], mx: i32, my: i32) -> Option<ScrollTarget> {
        if mx < 0 || my < 0 {
            return None;
        }
        zones.iter().find(|z| z.contains(mx, my)).map(|z| z.target)
    }

    // -------------------------------------------------------------------------
    // Shared Canvas
    // -------------------------------------------------------------------------

    pub struct Canvas<'a, D: DrawSurface> {
        pub surf: &'a mut D,
        pub w: i32,
        pub h: i32,
        pub hits: Vec<HitRect>,
        pub hovers: Vec<HoverZone>,
        pub scroll_zones: Vec<ScrollZone>,
        pub hovered_hit: Option<usize>,
        pub mouse_x: i32,
        pub mouse_y: i32,
    }

    impl<'a, D: DrawSurface> Canvas<'a, D> {
        pub fn new(surf: &'a mut D, w: i32, h: i32, mouse_x: i32, mouse_y: i32) -> Self {
            Self {
                surf,
                w,
                h,
                hits: Vec::with_capacity(96),
                hovers: Vec::with_capacity(96),
                scroll_zones: Vec::with_capacity(8),
                hovered_hit: None,
                mouse_x,
                mouse_y,
            }
        }

        pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
            if w <= 0 || h <= 0 {
                return;
            }
            self.surf.fill(x, y, w, h, rgb);
        }

        pub fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
            if w <= 1 || h <= 1 {
                return;
            }
            self.surf.stroke(x, y, w, h, rgb);
        }

        pub fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32) {
            if w <= 0 {
                return;
            }
            self.surf.hline(x, y, w, rgb);
        }

        pub fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            if !s.is_empty() {
                self.surf.text(x, y, s, rgb);
            }
        }

        pub fn text_bold(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            if !s.is_empty() {
                self.surf.text_bold(x, y, s, rgb);
            }
        }

        pub fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            if !s.is_empty() {
                self.surf.text_big(x, y, s, rgb);
            }
        }

        pub fn is_hovered(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
            self.mouse_x >= x
                && self.mouse_x <= x + w
                && self.mouse_y >= y
                && self.mouse_y <= y + h
        }

        pub fn text_trunc(&mut self, x: i32, y: i32, s: &str, max_px: i32, rgb: u32, bold: bool) {
            let cw = self.surf.char_w().max(1);
            if max_px < cw {
                return;
            }
            let max_chars = (max_px / cw) as usize;
            let chars: Vec<char> = s.chars().collect();
            if chars.len() <= max_chars {
                if bold {
                    self.text_bold(x, y, s, rgb);
                } else {
                    self.text(x, y, s, rgb);
                }
            } else if max_chars > 2 {
                let mut cut: String = chars[..max_chars - 2].iter().collect();
                cut.push_str("..");
                if bold {
                    self.text_bold(x, y, &cut, rgb);
                } else {
                    self.text(x, y, &cut, rgb);
                }
            } else {
                let cut: String = chars[..max_chars].iter().collect();
                if bold {
                    self.text_bold(x, y, &cut, rgb);
                } else {
                    self.text(x, y, &cut, rgb);
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        pub fn round_box(
            &mut self,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            fill_rgb: u32,
            border_rgb: u32,
            outer_bg: u32,
        ) {
            if w <= 0 || h <= 0 {
                return;
            }
            self.fill(x, y, w, h, fill_rgb);
            if w > 1 && h > 1 {
                self.stroke(x, y, w, h, border_rgb);
                if w >= 6 && h >= 6 {
                    // Trim single-pixel corners for a crisp subtle rounded look (zero-dep X11 + Win32)
                    self.fill(x, y, 1, 1, outer_bg);
                    self.fill(x + w - 1, y, 1, 1, outer_bg);
                    self.fill(x, y + h - 1, 1, 1, outer_bg);
                    self.fill(x + w - 1, y + h - 1, 1, 1, outer_bg);
                    self.fill(x + 1, y + 1, 1, 1, border_rgb);
                    self.fill(x + w - 2, y + 1, 1, 1, border_rgb);
                    self.fill(x + 1, y + h - 2, 1, 1, border_rgb);
                    self.fill(x + w - 2, y + h - 2, 1, 1, border_rgb);
                }
            }
        }

        pub fn dot(&mut self, x: i32, y: i32, size: i32, rgb: u32, outer_bg: u32) {
            if size <= 0 {
                return;
            }
            self.fill(x, y, size, size, rgb);
            if size >= 6 {
                self.fill(x, y, 1, 1, outer_bg);
                self.fill(x + size - 1, y, 1, 1, outer_bg);
                self.fill(x, y + size - 1, 1, 1, outer_bg);
                self.fill(x + size - 1, y + size - 1, 1, 1, outer_bg);
            }
        }

        #[allow(clippy::too_many_arguments)]
        pub fn pill(
            &mut self,
            x: i32,
            y: i32,
            h: i32,
            label: &str,
            bg: u32,
            border: u32,
            fg: u32,
            outer_bg: u32,
            bold: bool,
        ) -> i32 {
            let cw = self.surf.char_w().max(1);
            let pad_x = if h <= 18 { 6 } else { 8 };
            let w = (label.chars().count() as i32) * cw + pad_x * 2;
            self.round_box(x, y, w, h, bg, border, outer_bg);
            let text_y = y + (h + 10) / 2;
            if bold {
                self.text_bold(x + pad_x, text_y, label, fg);
            } else {
                self.text(x + pad_x, text_y, label, fg);
            }
            w
        }

        #[allow(clippy::too_many_arguments)]
        pub fn bordered_bar(
            &mut self,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            pct: f64,
            fill_rgb: u32,
            outer_bg: u32,
        ) {
            if w <= 2 || h <= 2 {
                return;
            }
            self.round_box(x, y, w, h, BG, CTRL_BORDER, outer_bg);
            let inner_w = w - 2;
            let fw = ((pct.clamp(0.0, 100.0) / 100.0) * inner_w as f64).round() as i32;
            if fw > 0 {
                self.fill(x + 1, y + 1, fw.min(inner_w), h - 2, fill_rgb);
            }
        }

        #[allow(clippy::too_many_arguments)]
        pub fn button(
            &mut self,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            label: &str,
            active: bool,
            action: HitAction,
        ) {
            self.button_on(x, y, w, h, label, active, false, PANEL, action);
        }

        #[allow(clippy::too_many_arguments)]
        pub fn button_on(
            &mut self,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            label: &str,
            active: bool,
            warn_active: bool,
            outer_bg: u32,
            action: HitAction,
        ) {
            let hovered = self.is_hovered(x, y, w, h);
            let bg = if active {
                if warn_active { WARN } else { ACCENT }
            } else if hovered {
                BTN_HOVER_BG
            } else {
                PANEL2
            };
            let fg = if active {
                if warn_active { WARN_DARK } else { TEXT_DARK }
            } else {
                TEXT
            };
            let brd = if active {
                if hovered {
                    TEXT
                } else if warn_active {
                    WARN
                } else {
                    ACCENT
                }
            } else if hovered {
                ACCENT
            } else {
                CTRL_BORDER
            };
            self.round_box(x, y, w, h, bg, brd, outer_bg);
            let cw = self.surf.char_w().max(1);
            let tw = (label.chars().count() as i32) * cw;
            let tx = x + ((w - tw) / 2).max(4);
            let text_y = if self.surf.is_windows() {
                y + h - 6
            } else {
                y + h - 7
            };
            self.text_trunc(tx, text_y, label, (w - 4).max(cw), fg, active || hovered);
            self.hits.push(HitRect {
                x,
                y,
                w,
                h,
                action,
            });
        }

        #[allow(clippy::too_many_arguments)]
        pub fn tab_button(
            &mut self,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            label: &str,
            active: bool,
            action: HitAction,
        ) {
            let hovered = self.is_hovered(x, y, w, h);
            let bg = if active {
                ACCENT
            } else if hovered {
                BTN_HOVER_BG
            } else {
                PANEL2
            };
            let fg = if active {
                TEXT_DARK
            } else if hovered {
                TEXT
            } else {
                MUTED
            };
            let brd = if active {
                if hovered { TEXT } else { ACCENT }
            } else if hovered {
                ACCENT
            } else {
                CTRL_BORDER
            };
            self.round_box(x, y, w, h, bg, brd, PANEL);
            let cw = self.surf.char_w().max(1);
            let tw = (label.chars().count() as i32) * cw;
            let tx = x + ((w - tw) / 2).max(3);
            let text_y = if self.surf.is_windows() {
                y + h - 6
            } else {
                y + h - 7
            };
            self.text_trunc(tx, text_y, label, (w - 4).max(cw), fg, true);
            self.hits.push(HitRect {
                x,
                y,
                w,
                h,
                action,
            });
        }

        /// Renders a Web-UI `.seg` segmented control (one `#0b0f14` + `#5b708c` container,
        /// with `#38bdf8` cyan highlight and dark text on the active segment).
        #[allow(clippy::too_many_arguments)]
        pub fn seg_group(
            &mut self,
            x: i32,
            y: i32,
            h: i32,
            items: &[(&str, i32, bool, HitAction)],
            outer_bg: u32,
        ) -> i32 {
            let pad = 2;
            let inner_w: i32 = items.iter().map(|(_, w, _, _)| *w).sum();
            let total_w = inner_w + pad * 2;
            self.round_box(x, y, total_w, h, BG, CTRL_BORDER, outer_bg);
            let cw = self.surf.char_w().max(1);
            let mut sx = x + pad;
            let seg_h = (h - pad * 2).max(12);
            let text_y = y + (h + 10) / 2;
            for (lbl, sw, active, action) in items {
                let hovered = self.is_hovered(sx, y + pad, *sw, seg_h);
                if *active {
                    self.round_box(sx, y + pad, *sw, seg_h, ACCENT, ACCENT, BG);
                } else if hovered {
                    self.fill(sx, y + pad, *sw, seg_h, BTN_HOVER_BG);
                }
                let fg = if *active {
                    TEXT_DARK
                } else if hovered {
                    TEXT
                } else {
                    MUTED
                };
                let tw = (lbl.chars().count() as i32) * cw;
                let tx = sx + ((*sw - tw) / 2).max(2);
                self.text_trunc(tx, text_y, lbl, (*sw - 4).max(cw), fg, true);
                self.hits.push(HitRect {
                    x: sx,
                    y: y + pad,
                    w: *sw,
                    h: seg_h,
                    action: action.clone(),
                });
                sx += *sw;
            }
            total_w
        }

        pub fn bar(&mut self, x: i32, y: i32, w: i32, h: i32, pct: f64, fill_rgb: u32) {
            self.fill(x, y, w, h, TRACK);
            let fw = ((pct.clamp(0.0, 100.0) / 100.0) * w as f64).round() as i32;
            if fw > 0 {
                self.fill(x, y, fw.min(w), h, fill_rgb);
            }
        }

        pub fn panel(&mut self, x: i32, y: i32, w: i32, h: i32, title: &str, right_label: &str) {
            self.round_box(x, y, w, h, PANEL, BORDER, BG);
            let cw = self.surf.char_w().max(1);
            let rw = if right_label.is_empty() {
                0
            } else {
                (right_label.chars().count() as i32) * cw + 16
            };
            let show_right = !right_label.is_empty() && w > rw + 48;
            let title_max = if show_right {
                (w - rw - 20).max(24)
            } else {
                (w - 24).max(24)
            };
            self.text_trunc(x + 12, y + 20, title, title_max, MUTED, true);
            if show_right {
                let rx = x + w - (right_label.chars().count() as i32) * cw - 12;
                self.text(rx, y + 20, right_label, MUTED);
            }
        }

        pub fn scrollbar(
            &mut self,
            x: i32,
            y: i32,
            h: i32,
            scroll: usize,
            visible: usize,
            total: usize,
        ) {
            if h <= 16 || total <= visible || visible == 0 {
                return;
            }
            self.fill(x, y, 4, h, TRACK);
            let thumb_h = ((visible as f64 / total as f64) * h as f64)
                .round()
                .clamp(14.0, h as f64) as i32;
            let max_scroll = total.saturating_sub(visible).max(1);
            let ratio = (scroll.min(max_scroll) as f64) / (max_scroll as f64);
            let thumb_y = y + ((h - thumb_h) as f64 * ratio).round() as i32;
            self.fill(x, thumb_y, 4, thumb_h, ACCENT);
        }

        pub fn hit_index_at(&self, mx: i32, my: i32) -> Option<usize> {
            hit_index_at(&self.hits, mx, my)
        }

        pub fn hover_at(&self, mx: i32, my: i32) -> Option<&HoverZone> {
            if mx < 0 || my < 0 {
                return None;
            }
            self.hovers.iter().find(|z| z.contains(mx, my))
        }

        pub fn scroll_target_at(&self, mx: i32, my: i32) -> Option<ScrollTarget> {
            scroll_target_at(&self.scroll_zones, mx, my)
        }
    }

    // -------------------------------------------------------------------------
    // Main Frame Renderer, Header, KPI Cards, Groups & Footer
    // -------------------------------------------------------------------------

    /// Renders a complete frame (header, dashboard/SSH view, help modal or hover tooltip)
    /// and synchronizes `c.hovered_hit` / `ui.hovered_hit`.
    pub fn render_frame<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        snap: &DashboardSnapshot,
        ui: &mut UiState,
    ) {
        ui.compute.refresh();
        let orig_mx = ui.mouse_x;
        let orig_my = ui.mouse_y;
        if ui.show_help {
            c.mouse_x = -1;
            c.mouse_y = -1;
        } else {
            c.mouse_x = orig_mx;
            c.mouse_y = orig_my;
        }

        let w = c.w;
        let h = c.h;
        c.fill(0, 0, w, h, BG);

        let active_remote_node: Option<&RemoteNodeSnapshot> = ui
            .active_remote()
            .and_then(|alias| snap.nodes.iter().find(|n| n.alias == alias));

        render_header(c, snap, active_remote_node, ui);
        render_node_strip(c, snap, ui);

        match ui.tab {
            ViewTab::Local => {
                if let Some(rn) = active_remote_node {
                    let view = rn.as_local_view();
                    let host = HostView {
                        local: &view,
                        gpus: &rn.gpus,
                        nodes: &snap.nodes,
                        remote_meta: Some(rn),
                        host_local: &snap.local,
                        host_local_gpus: &snap.gpus,
                    };
                    render_host_dashboard(c, &host, ui);
                } else {
                    let host = HostView {
                        local: &snap.local,
                        gpus: &snap.gpus,
                        nodes: &snap.nodes,
                        remote_meta: None,
                        host_local: &snap.local,
                        host_local_gpus: &snap.gpus,
                    };
                    render_host_dashboard(c, &host, ui);
                }
            }
            ViewTab::Ssh => render_ssh_view(c, snap, ui),
        }

        if ui.show_help {
            c.hits.clear();
            c.hovers.clear();
            c.scroll_zones.clear();
            c.mouse_x = orig_mx;
            c.mouse_y = orig_my;
            draw_help_overlay(c);
        } else if let Some(hid) = ui.hovered_id {
            if let Some(zone) = c.hovers.iter().find(|z| z.id == hid).cloned() {
                draw_tooltip(c, &zone, orig_mx, orig_my);
            }
        }

        c.hovered_hit = hit_index_at(&c.hits, orig_mx, orig_my);
        ui.hovered_hit = c.hovered_hit;
    }

    pub fn render_header<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        snap: &DashboardSnapshot,
        active_remote_node: Option<&RemoteNodeSnapshot>,
        ui: &UiState,
    ) {
        let w = c.w;
        let cw = c.surf.char_w().max(1);

        c.fill(0, 0, w, 44, PANEL);
        c.hline(0, 44, w, BORDER);

        // Right action buttons (Web UI `.top-actions`: [Probe SSH] [Pause] [Web] [?])
        let mut rx = w - 14;
        rx -= 28;
        c.button(rx, 10, 28, 24, "?", ui.show_help, HitAction::ToggleHelp);
        if !c.surf.is_embedded() {
            rx -= 52;
            c.button(rx, 10, 46, 24, "Web", false, HitAction::OpenWeb);
        }
        let pause_lbl = if ui.paused { "Resume" } else { "Pause" };
        let pause_w = if ui.paused { 66 } else { 58 };
        rx -= pause_w + 6;
        c.button_on(
            rx,
            10,
            pause_w,
            24,
            pause_lbl,
            ui.paused,
            true,
            PANEL,
            HitAction::TogglePause,
        );
        let probe_w = 84;
        rx -= probe_w + 6;
        c.button(rx, 10, probe_w, 24, "Probe SSH", false, HitAction::ProbeAll);
        if ui.compute.enabled() && ui.tab == ViewTab::Local {
            let (host, machine) = match active_remote_node {
                Some(n) => (n.alias.as_str(), n.hostname.as_str()),
                None => (LOCAL_HOST, snap.local.hostname.as_str()),
            };
            let reserved = ui.compute.reserved(host, machine, None);
            let label = if reserved { "Reserved" } else { "Reserve" };
            rx -= 72 + 6;
            c.button(
                rx,
                10,
                72,
                24,
                label,
                reserved,
                HitAction::ToggleReserve {
                    host: host.to_string(),
                    machine: machine.to_string(),
                    gpu: None,
                },
            );
        }

        let left_limit = (rx - 10).max(120);

        // Left brand + status + pills (Web UI `.brand`: dot, ncue, LIVE, host·kernel, uptime, self RSS)
        let dot_clr = if ui.paused { WARN } else { OK };
        c.dot(16, 18, 8, dot_clr, PANEL);
        c.text_bold(32, 27, "ncue", TEXT);
        let mut lx = 32 + 4 * cw + 10;

        let (st_lbl, st_bg, st_brd, st_fg) = if ui.paused {
            ("PAUSED", WARN_BG, WARN_BORDER, WARN_TEXT)
        } else {
            ("LIVE", OK_BG, OK_BORDER, OK_TEXT)
        };
        let st_w = (st_lbl.chars().count() as i32) * cw + 14;
        if lx + st_w <= left_limit {
            c.pill(lx, 12, 20, st_lbl, st_bg, st_brd, st_fg, PANEL, true);
            lx += st_w + 8;
        }

        let (host_pill, up_sec) = if let Some(rn) = active_remote_node {
            let h = if rn.hostname.is_empty() {
                rn.target.as_str()
            } else {
                rn.hostname.as_str()
            };
            let label = if rn.kernel.is_empty() {
                format!("{h} ({})", rn.alias)
            } else {
                format!("{h} ({}) | {}", rn.alias, rn.kernel)
            };
            (label, rn.uptime_sec)
        } else {
            let l = &snap.local;
            let label = if l.kernel.is_empty() {
                l.hostname.clone()
            } else {
                format!("{} | {}", l.hostname, l.kernel)
            };
            (label, l.uptime_sec)
        };

        let rss_lbl = format!("ncue {:.2} MiB", snap.self_rss_kib as f64 / 1024.0);
        let rss_w = (rss_lbl.chars().count() as i32) * cw + 16;
        let up_lbl = format!("up {}", fmt_uptime(up_sec));
        let up_w = (up_lbl.chars().count() as i32) * cw + 16;

        // Reserve room for uptime and rss pills when width permits
        let reserve_after_host = if left_limit - lx >= 380 {
            up_w + rss_w + 20
        } else if left_limit - lx >= 260 {
            rss_w + 12
        } else {
            0
        };
        let avail_host = (left_limit - lx - reserve_after_host).max(0);
        if avail_host >= 60 {
            let max_chars = ((avail_host - 16) / cw).max(6) as usize;
            let disp = trunc_chars(&host_pill, max_chars);
            let pw = c.pill(lx, 11, 22, &disp, PANEL2, BORDER, TEXT, PANEL, false);
            lx += pw + 8;
        }
        if lx + up_w <= left_limit - rss_w - 8 {
            let pw = c.pill(lx, 11, 22, &up_lbl, PANEL2, BORDER, MUTED, PANEL, false);
            lx += pw + 8;
        }
        if lx + rss_w <= left_limit {
            c.pill(lx, 11, 22, &rss_lbl, OK_BG, OK_BORDER, OK_TEXT, PANEL, false);
        }
    }

    /// Top node tab strip (`#0e131b`) right below the header bar — matches Web UI `.node-strip`.
    pub fn render_node_strip<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        snap: &DashboardSnapshot,
        ui: &UiState,
    ) {
        let w = c.w;
        let cw = c.surf.char_w().max(1);
        let sy = 45;
        let sh = 38;
        c.fill(0, sy, w, sh, STRIP_BG);
        c.hline(0, sy + sh, w, BORDER);

        let right_edge = w - 14;
        let py = sy + 6;
        let ph = 26;
        let text_y = py + 18;
        let mut nx = 14;

        // 1) Local workstation pill
        let is_local_active = ui.tab == ViewTab::Local && ui.host_focus.is_local();
        let l = &snap.local;
        let mem_pct = if l.mem.total_kib > 0 {
            (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
        } else {
            0.0
        };
        let local_name = trunc_chars(&l.hostname, if w < 900 { 12 } else { 18 });
        let local_sub = if w >= 920 {
            format!("  CPU {:.0}%  MEM {:.0}%", l.cpu_total_pct, mem_pct)
        } else {
            String::new()
        };
        let local_pw = 22
            + (local_name.chars().count() as i32) * cw
            + (local_sub.chars().count() as i32) * cw
            + 10;
        let local_hov = c.is_hovered(nx, py, local_pw, ph);
        let local_bg = if is_local_active {
            ACCENT_BG
        } else if local_hov {
            BTN_HOVER_BG
        } else {
            PANEL
        };
        let local_brd = if is_local_active || local_hov {
            ACCENT
        } else {
            CTRL_BORDER
        };
        c.round_box(nx, py, local_pw, ph, local_bg, local_brd, STRIP_BG);
        c.dot(nx + 9, py + 9, 8, OK, local_bg);
        c.text_bold(nx + 21, text_y, &local_name, TEXT);
        if !local_sub.is_empty() {
            let sub_x = nx + 21 + (local_name.chars().count() as i32) * cw;
            c.text(sub_x, text_y, &local_sub, MUTED);
        }
        c.hits.push(HitRect {
            x: nx,
            y: py,
            w: local_pw,
            h: ph,
            action: HitAction::FocusLocal,
        });
        c.hovers.push(HoverZone {
            id: 0x0600_0000,
            x: nx,
            y: py,
            w: local_pw,
            h: ph,
            title: String::new(),
            stats: String::new(),
            cwd: String::new(),
            cmdline: String::new(),
            card: Some(build_local_node_card(&snap.local, &snap.gpus)),
        });
        nx += local_pw + 7;

        // 2) Cluster overview pill (`Cluster online/total`)
        let online_cnt = snap.nodes.iter().filter(|n| n.status == "online").count();
        let is_cluster_active = ui.tab == ViewTab::Ssh;
        let cl_head = "Cluster";
        let cl_sub = format!(" {}/{}", online_cnt, snap.nodes.len());
        let cl_pw = 18 + ((cl_head.len() + cl_sub.len()) as i32) * cw;
        let cl_hov = c.is_hovered(nx, py, cl_pw, ph);
        let cl_bg = if is_cluster_active {
            ACCENT_BG
        } else if cl_hov {
            BTN_HOVER_BG
        } else {
            PANEL
        };
        let cl_brd = if is_cluster_active || cl_hov {
            ACCENT
        } else {
            CTRL_BORDER
        };
        c.round_box(nx, py, cl_pw, ph, cl_bg, cl_brd, STRIP_BG);
        c.text_bold(nx + 9, text_y, cl_head, TEXT);
        c.text(nx + 9 + (cl_head.len() as i32) * cw, text_y, &cl_sub, MUTED);
        c.hits.push(HitRect {
            x: nx,
            y: py,
            w: cl_pw,
            h: ph,
            action: HitAction::Tab(ViewTab::Ssh),
        });
        nx += cl_pw + 7;

        // 3) SSH Node pills
        if snap.nodes.is_empty() {
            c.text_trunc(
                nx + 4,
                text_y,
                "No SSH hosts - add ~/.ssh/config or --nodes user@host",
                (right_edge - nx - 4).max(0),
                MUTED,
                false,
            );
            return;
        }

        let mut shown = 0usize;
        for (idx, n) in snap.nodes.iter().enumerate() {
            let dot_clr = status_color(&n.status);
            let is_sel = ui.tab == ViewTab::Local && ui.active_remote() == Some(n.alias.as_str());
            let alias_s = trunc_chars(&n.alias, 18);
            let ssh_tag = if n.active_sessions > 0 {
                Some(format!("SSHx{}", n.active_sessions))
            } else {
                None
            };
            let metric_s = if n.status == "online" {
                let g = n.gpus.iter().map(|g| g.mem_used_mib).sum::<u64>();
                if let Some(ref sl) = n.slurm {
                    format!("{}N {}R/{}PD", sl.nodes.len(), sl.running_jobs, sl.pending_jobs)
                } else if g > 0 {
                    format!("CPU {:.0}% | {}", n.cpu_pct, fmt_mib(g))
                } else {
                    format!("CPU {:.0}% | {}", n.cpu_pct, fmt_kib(n.mem_used_kib))
                }
            } else {
                n.status.clone()
            };

            let alias_w = (alias_s.chars().count() as i32) * cw;
            let tag_w = ssh_tag
                .as_ref()
                .map(|t| (t.chars().count() as i32) * cw + 10 + 6)
                .unwrap_or(0);
            let metric_w = if !metric_s.is_empty() {
                (metric_s.chars().count() as i32) * cw + 6
            } else {
                0
            };
            let pw = 22 + alias_w + tag_w + metric_w + 10;

            let remaining_after = snap.nodes.len().saturating_sub(idx + 1);
            let reserve = if remaining_after > 0 { 78 } else { 0 };
            if nx + pw > right_edge - reserve {
                break;
            }

            let is_hov = c.is_hovered(nx, py, pw, ph);
            let pill_bg = if is_sel {
                ACCENT_BG
            } else if is_hov {
                BTN_HOVER_BG
            } else {
                PANEL
            };
            let pill_brd = if is_sel || is_hov {
                ACCENT
            } else {
                CTRL_BORDER
            };
            c.round_box(nx, py, pw, ph, pill_bg, pill_brd, STRIP_BG);
            c.dot(nx + 9, py + 9, 8, dot_clr, pill_bg);
            let mut tx = nx + 21;
            if is_sel {
                c.text_bold(tx, text_y, &alias_s, TEXT);
            } else {
                c.text(tx, text_y, &alias_s, TEXT);
            }
            tx += alias_w + 6;
            if let Some(ref tag) = ssh_tag {
                let tw = (tag.chars().count() as i32) * cw + 10;
                c.round_box(tx, py + 4, tw, 18, TAG_OK_BG, OK_BORDER, pill_bg);
                c.text_bold(tx + 5, py + 17, tag, OK_TEXT);
                tx += tw + 6;
            }
            if !metric_s.is_empty() {
                c.text(tx, text_y, &metric_s, MUTED);
            }

            c.hits.push(HitRect {
                x: nx,
                y: py,
                w: pw,
                h: ph,
                action: HitAction::FocusRemote(n.alias.clone()),
            });
            c.hovers.push(HoverZone {
                id: 0x0600_0001_u64 + (idx as u64),
                x: nx,
                y: py,
                w: pw,
                h: ph,
                title: String::new(),
                stats: String::new(),
                cwd: String::new(),
                cmdline: String::new(),
                card: Some(build_remote_node_card(n)),
            });
            nx += pw + 7;
            shown += 1;
        }

        if shown < snap.nodes.len() {
            let more_lbl = format!("+{} SSH", snap.nodes.len() - shown);
            let max_mw = (right_edge - nx).max(24);
            let mw = ((more_lbl.chars().count() as i32) * cw + 16).min(max_mw);
            let mx_pos = (right_edge - mw).max(nx);
            c.button_on(
                mx_pos,
                py + 1,
                mw,
                ph - 2,
                &more_lbl,
                false,
                false,
                STRIP_BG,
                HitAction::Tab(ViewTab::Ssh),
            );
        }
    }

    fn render_remote_banner<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        rn: &RemoteNodeSnapshot,
    ) {
        let cw = c.surf.char_w().max(1);
        c.round_box(x, y, w, h, PANEL, BORDER, BG);

        // Right buttons: [Back to Local] [Re-Probe] [< jump]
        let mut rx = x + w - 10;
        let back_w = if w < 860 { 66 } else { 120 };
        let back_lbl = if w < 860 { "Local" } else { "Back to Local" };
        rx -= back_w;
        c.button(rx, y + 6, back_w, 24, back_lbl, false, HitAction::FocusLocal);

        let rp_w = 78;
        rx -= rp_w + 6;
        c.button(
            rx,
            y + 6,
            rp_w,
            24,
            "Re-Probe",
            false,
            HitAction::ProbeOne(rn.alias.clone()),
        );

        if let Some(ref jump) = rn.jump_host {
            let j_lbl = format!("< {}", trunc_chars(jump, 12));
            let jw = (j_lbl.chars().count() as i32) * cw + 14;
            rx -= jw + 6;
            c.button(
                rx,
                y + 6,
                jw,
                24,
                &j_lbl,
                false,
                HitAction::FocusRemote(jump.clone()),
            );
        }

        let left_limit = (rx - 10).max(x + 80);
        let mut lx = x + 12;
        let title = format!("SSH: {}", rn.alias);
        let max_t = (left_limit - lx).clamp(40, 240);
        let t_disp = trunc_chars(&title, (max_t / cw).max(6) as usize);
        c.text_bold(lx, y + 23, &t_disp, TEXT);
        lx += (t_disp.chars().count() as i32) * cw + 10;

        let target_lbl = trunc_chars(&rn.target, 20);
        let tw = (target_lbl.chars().count() as i32) * cw + 16;
        if lx + tw <= left_limit {
            c.pill(lx, y + 7, 22, &target_lbl, PANEL2, BORDER, MUTED, PANEL, false);
            lx += tw + 6;
        }

        let st_lbl = if rn.status == "online" {
            format!("online {}ms", rn.latency_ms)
        } else {
            rn.status.clone()
        };
        let (st_bg, st_brd, st_fg) = if rn.status == "online" {
            (PANEL2, BORDER, TEXT)
        } else if rn.status == "probing" {
            (WARN_BG, WARN_BORDER, WARN_TEXT)
        } else {
            (HOT_BG, HOT_BORDER, HOT_TEXT)
        };
        let sw = (st_lbl.chars().count() as i32) * cw + 16;
        if lx + sw <= left_limit {
            c.pill(lx, y + 7, 22, &st_lbl, st_bg, st_brd, st_fg, PANEL, false);
            lx += sw + 6;
        }

        if rn.active_sessions > 0 {
            let act_lbl = format!("SSHx{} active", rn.active_sessions);
            let aw = (act_lbl.chars().count() as i32) * cw + 16;
            if lx + aw <= left_limit {
                c.pill(lx, y + 7, 22, &act_lbl, OK_BG, OK_BORDER, OK_TEXT, PANEL, false);
                lx += aw + 6;
            }
        }

        if let Some(ref sl) = rn.slurm {
            let sl_lbl = format!(
                "SLURM {}N {}R/{}PD",
                sl.nodes.len(),
                sl.running_jobs,
                sl.pending_jobs
            );
            let slw = (sl_lbl.chars().count() as i32) * cw + 16;
            if lx + slw <= left_limit {
                c.pill(lx, y + 7, 22, &sl_lbl, OK_BG, OK_BORDER, OK_TEXT, PANEL, false);
            }
        }
    }

    pub fn render_host_dashboard<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        host: &HostView<'_>,
        ui: &mut UiState,
    ) {
        let w = c.w;
        let h = c.h;
        let pad = 14;
        let gap = 12;
        let mut cursor_y = 95;

        if let Some(rn) = host.remote_meta {
            let banner_h = 36;
            render_remote_banner(c, pad, cursor_y, w - pad * 2, banner_h, rn);
            cursor_y += banner_h + gap;
        }

        let kpi_h = if h < 540 {
            132
        } else if host.gpus.len() == 2 && h >= 720 {
            168
        } else if h >= 680 {
            150
        } else {
            138
        };

        render_kpi_row(c, host, ui, pad, cursor_y, kpi_h, gap);
        let mut next_y = cursor_y + kpi_h + gap;

        if let Some(rn) = host.remote_meta {
            if rn.status != "online" {
                let bh = 28;
                let (bg_c, brd_c, txt_c, msg) = if rn.status == "probing" {
                    (
                        ACCENT_BG,
                        ACCENT,
                        TEXT,
                        format!("Probing SSH host `{}`... (auto-refreshing)", rn.alias),
                    )
                } else if rn.status == "blocked" {
                    (
                        ACCENT_BG,
                        ACCENT,
                        TEXT,
                        format!(
                            "`{}` is on the no-connect list  |  press Re-Probe to connect once",
                            rn.alias
                        ),
                    )
                } else {
                    (
                        HOT_BG,
                        HOT_BORDER,
                        HOT_TEXT,
                        format!(
                            "SSH offline ({}) : {}  |  Check ssh key / BatchMode=yes or press Re-Probe",
                            rn.alias,
                            rn.error.as_deref().unwrap_or("unreachable")
                        ),
                    )
                };
                c.round_box(pad, next_y, w - pad * 2, bh, bg_c, brd_c, BG);
                c.text_trunc(pad + 12, next_y + 18, &msg, w - pad * 2 - 24, txt_c, true);
                next_y += bh + gap;
            }
        }

        let split_y = if let Some((rn, slurm)) =
            host.remote_meta.and_then(|rn| rn.slurm.as_ref().map(|s| (rn, s)))
        {
            let avail_for_slurm = h - next_y - pad - gap - 140;
            if avail_for_slurm >= 88 {
                let slurm_h = (h / 4).clamp(96, 196).min(avail_for_slurm);
                render_slurm_band(
                    c,
                    pad,
                    next_y,
                    w - pad * 2,
                    slurm_h,
                    gap,
                    &rn.alias,
                    slurm,
                    ui,
                );
                next_y + slurm_h + gap
            } else {
                next_y
            }
        } else {
            next_y
        };

        let split_h = (h - split_y - pad).max(110);
        let left_w = ((w - pad * 2 - gap) * 34) / 100;
        let right_w = w - pad * 2 - gap - left_w;

        let remote_offline = host.remote_meta.is_some_and(|r| r.status != "online");
        render_groups_panel(c, pad, split_y, left_w, split_h, host.local, ui);
        render_process_panel(
            c,
            pad + left_w + gap,
            split_y,
            right_w,
            split_h,
            host.local,
            remote_offline,
            ui,
        );
    }

    /// Slurm head views aggregate `node:model` GPUs whose processes live on other
    /// nodes, so there is nothing in this process list to filter by.
    fn gpu_is_pickable(remote_meta: Option<&RemoteNodeSnapshot>, g: &GpuInfo) -> bool {
        !(remote_meta.and_then(|rn| rn.slurm.as_ref()).is_some() && g.name.contains(':'))
    }

    /// `(background, border)` of a GPU card: selected, hovered, or idle.
    fn gpu_card_colors<D: DrawSurface>(
        c: &Canvas<'_, D>,
        ui: &UiState,
        pickable: bool,
        gpu_index: u32,
        [x, y, w, h]: [i32; 4],
    ) -> (u32, u32) {
        if pickable && ui.gpu_filter == Some(gpu_index) {
            (ACCENT_BG, ACCENT)
        } else if pickable && c.is_hovered(x, y, w, h) {
            (HOVER_BG, ACCENT)
        } else {
            (BG, SUBCARD_BORDER)
        }
    }

    /// `(alias, hostname)` of the host whose GPUs are on screen.
    fn shown_host<'a>(host: &'a HostView<'_>) -> (&'a str, &'a str) {
        match host.remote_meta {
            Some(n) => (&n.alias, &n.hostname),
            None => (LOCAL_HOST, &host.local.hostname),
        }
    }

    fn gpu_lease(ui: &UiState, host: &HostView<'_>, gpu: u32) -> Option<(String, u64)> {
        let (alias, machine) = shown_host(host);
        ui.compute
            .lease(alias, machine, gpu)
            .map(|(owner, mins)| (trunc_chars(owner, 10), mins))
    }

    /// The `R` box of a GPU card, lit while reserved. A GPU of a reserved host
    /// cannot be freed on its own, so there it does not react.
    fn reserve_toggle<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        ui: &UiState,
        host: &HostView<'_>,
        gpu: u32,
        [x, y]: [i32; 2],
    ) {
        let (alias, machine) = shown_host(host);
        let by_host = ui.compute.reserved(alias, machine, None);
        let reserved = by_host || ui.compute.reserved(alias, machine, Some(gpu));
        let (bg, border, fg) = if reserved {
            (HOT_BG, HOT_BORDER, HOT_TEXT)
        } else {
            (PANEL, SUBCARD_BORDER, MUTED)
        };
        c.round_box(x, y, 14, 13, bg, border, BG);
        let cw = c.surf.char_w().max(1);
        c.text(x + (14 - cw) / 2, y + 10, "R", fg);
        if !by_host {
            c.hits.push(HitRect {
                x,
                y,
                w: 14,
                h: 13,
                action: HitAction::ToggleReserve {
                    host: alias.to_string(),
                    machine: machine.to_string(),
                    gpu: Some(gpu),
                },
            });
        }
    }

    fn render_kpi_row<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        host: &HostView<'_>,
        ui: &UiState,
        pad: i32,
        kpi_y: i32,
        kpi_h: i32,
        gap: i32,
    ) {
        let w = c.w;
        let cw = c.surf.char_w().max(1);
        let is_win = c.surf.is_windows();
        let l = host.local;
        let gpus = host.gpus;
        let remote_meta = host.remote_meta;
        let remote_online = remote_meta.map(|r| r.status == "online").unwrap_or(true);

        let inner_w = w - pad * 2 - gap * 2;
        let mem_w = (inner_w * 30) / 100;
        let cpu_w = (inner_w * 30) / 100;
        let gpu_w = inner_w - mem_w - cpu_w;

        // -- MEMORY Card --
        let mx = pad;
        let mem_pct = if l.mem.total_kib > 0 {
            (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
        } else {
            0.0
        };
        let avail_lbl = if remote_online {
            format!("avail {}", fmt_kib(l.mem.available_kib))
        } else {
            remote_meta.map(|r| r.status.clone()).unwrap_or_default()
        };
        let mem_title = if is_win && remote_meta.is_none() {
            "MEMORY (RAM / COMMIT)"
        } else {
            "MEMORY (RAM / SWAP)"
        };
        c.panel(mx, kpi_y, mem_w, kpi_h, mem_title, &avail_lbl);
        let (mem_big, mem_big_clr) = if remote_online {
            let clr = if mem_pct >= 85.0 {
                HOT_ROW
            } else if mem_pct >= 70.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            (format!("{mem_pct:.1}%"), clr)
        } else {
            (
                "--%".to_string(),
                remote_meta.map(|r| status_color(&r.status)).unwrap_or(WARN),
            )
        };
        c.text_big(mx + 12, kpi_y + 52, &mem_big, mem_big_clr);
        let abs_lbl = if remote_online {
            format!("{} / {}", fmt_kib(l.mem.used_kib), fmt_kib(l.mem.total_kib))
        } else {
            "-- / --".to_string()
        };
        let max_abs_px = (mem_w - 104).max(0);
        let abs_w = ((abs_lbl.chars().count() as i32) * cw).min(max_abs_px);
        let abs_x = (mx + mem_w - abs_w - 12).max(mx + 92);
        c.text_trunc(
            abs_x,
            kpi_y + 52,
            &abs_lbl,
            (mx + mem_w - abs_x - 12).max(0),
            MUTED,
            false,
        );

        let bar_x = mx + 12;
        let bar_y = kpi_y + 66;
        let bar_w = mem_w - 24;
        let bar_h = 10;
        c.round_box(bar_x, bar_y, bar_w, bar_h, BG, CTRL_BORDER, PANEL);
        if remote_online && bar_w > 4 {
            let inner_bw = bar_w - 2;
            let used_px = ((mem_pct.clamp(0.0, 100.0) / 100.0) * inner_bw as f64).round() as i32;
            let cache_pct = if l.mem.total_kib > 0 {
                ((l.mem.cached_kib + l.mem.buffers_kib) as f64 / l.mem.total_kib as f64) * 100.0
            } else {
                0.0
            };
            let cache_px = ((cache_pct.clamp(0.0, 100.0) / 100.0) * inner_bw as f64)
                .round()
                .min((inner_bw - used_px).max(0) as f64) as i32;
            if used_px > 0 {
                c.fill(bar_x + 1, bar_y + 1, used_px, bar_h - 2, pct_color(mem_pct));
            }
            if cache_px > 0 {
                c.fill(bar_x + 1 + used_px, bar_y + 1, cache_px, bar_h - 2, CACHED);
            }
        }

        let swap_prefix = if is_win && remote_meta.is_none() {
            "Commit"
        } else {
            "Swap"
        };
        let swap_lbl = format!(
            "{swap_prefix}: {} / {}",
            fmt_kib(l.mem.swap_used_kib),
            fmt_kib(l.mem.swap_total_kib)
        );
        let foot_y = kpi_y + 98;
        if let Some(top) = l.command_groups.first() {
            let hog = format!("Top: {} ({})", top.name, fmt_kib(top.host_mem_kib()));
            let hog_px = ((hog.chars().count() as i32) * cw).min((mem_w - 24) / 2);
            let swap_px = (mem_w - 24 - hog_px - 8).max(40);
            if mem_w >= 300 {
                c.text_trunc(mx + 12, foot_y, &swap_lbl, swap_px, MUTED, false);
                c.text_trunc(
                    mx + mem_w - 12 - hog_px,
                    foot_y,
                    &hog,
                    hog_px,
                    MUTED,
                    false,
                );
            } else {
                c.text_trunc(mx + 12, foot_y, &swap_lbl, mem_w - 24, MUTED, false);
                c.text_trunc(mx + 12, foot_y + 18, &hog, mem_w - 24, MUTED, false);
            }
        } else {
            c.text_trunc(mx + 12, foot_y, &swap_lbl, mem_w - 24, MUTED, false);
        }

        // -- CPU Card --
        let cx = mx + mem_w + gap;
        let core_cnt = remote_meta
            .map(|r| r.cpu_count as usize)
            .unwrap_or_else(|| l.cpu_cores_pct.len())
            .max(1);
        let cpu_hdr_right = if is_win && remote_meta.is_none() {
            format!("{core_cnt} cores")
        } else {
            format!("load {:.2} {:.2} {:.2}", l.load_1, l.load_5, l.load_15)
        };
        c.panel(cx, kpi_y, cpu_w, kpi_h, "CPU (TOP)", &cpu_hdr_right);
        let (cpu_big, cpu_big_clr) = if remote_online {
            let clr = if l.cpu_total_pct >= 85.0 {
                HOT_ROW
            } else if l.cpu_total_pct >= 70.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            (format!("{:.1}%", l.cpu_total_pct), clr)
        } else {
            (
                "--%".to_string(),
                remote_meta.map(|r| status_color(&r.status)).unwrap_or(WARN),
            )
        };
        c.text_big(cx + 12, kpi_y + 52, &cpu_big, cpu_big_clr);
        let max_task_px = (cpu_w - 104).max(0);
        let task_lbl = if remote_online {
            let full = format!("{} tasks ({} run)", l.proc_total, l.proc_running);
            if (full.chars().count() as i32) * cw <= max_task_px {
                full
            } else {
                format!("{}t ({}r)", l.proc_total, l.proc_running)
            }
        } else {
            "waiting...".to_string()
        };
        let task_w = ((task_lbl.chars().count() as i32) * cw).min(max_task_px);
        let task_x = (cx + cpu_w - task_w - 12).max(cx + 92);
        c.text_trunc(
            task_x,
            kpi_y + 52,
            &task_lbl,
            (cx + cpu_w - task_x - 12).max(0),
            MUTED,
            false,
        );

        let grid_x = cx + 12;
        let grid_y = kpi_y + 66;
        let grid_w = cpu_w - 24;
        let grid_h = (kpi_h - 76).max(36);
        if !l.cpu_cores_pct.is_empty() {
            // Web UI `.core-grid` mini-tiles with percentage numbers
            let tile_w = if grid_w >= 320 { 26 } else { 24 };
            let tile_h = 17;
            let t_gap = 3;
            let cols = ((grid_w + t_gap) / (tile_w + t_gap)).max(1) as usize;
            let rows = ((grid_h + t_gap) / (tile_h + t_gap)).max(1) as usize;
            let capacity = cols * rows;
            let total_cores = l.cpu_cores_pct.len();
            let overflow = total_cores > capacity;
            let draw_cores = if overflow {
                capacity.saturating_sub(1)
            } else {
                total_cores
            };

            for (i, &pct) in l.cpu_cores_pct.iter().take(draw_cores).enumerate() {
                let col = (i % cols) as i32;
                let row = (i / cols) as i32;
                let tx = grid_x + col * (tile_w + t_gap);
                let ty = grid_y + row * (tile_h + t_gap);
                let fill_clr = if pct >= 85.0 {
                    HOT
                } else if pct >= 60.0 {
                    WARN
                } else {
                    ACCENT
                };
                c.fill(tx, ty, tile_w, tile_h, BG);
                let fill_h =
                    (((pct.clamp(0.0, 100.0) / 100.0) * (tile_h - 2) as f64).round() as i32)
                        .clamp(if pct >= 1.0 { 2 } else { 0 }, tile_h - 2);
                if fill_h > 0 {
                    c.fill(tx + 1, ty + tile_h - 1 - fill_h, tile_w - 2, fill_h, fill_clr);
                }
                c.stroke(tx, ty, tile_w, tile_h, CTRL_BORDER);
                let n = pct.round().clamp(0.0, 99.0) as u32;
                let lbl = format!("{n}");
                let lw = (lbl.len() as i32) * cw;
                let lx = tx + ((tile_w - lw) / 2).max(1);
                c.text_trunc(lx, ty + 13, &lbl, tile_w - 2, TEXT, false);
            }
            if overflow && capacity > 0 {
                let rem = total_cores - draw_cores;
                let idx = capacity - 1;
                let col = (idx % cols) as i32;
                let row = (idx / cols) as i32;
                let tx = grid_x + col * (tile_w + t_gap);
                let ty = grid_y + row * (tile_h + t_gap);
                let badge = format!("+{rem}");
                let bw = ((badge.len() as i32) * cw + 6).max(tile_w).min(grid_x + grid_w - tx);
                c.round_box(tx, ty, bw, tile_h, ACCENT_BG, ACCENT, PANEL);
                c.text_trunc(tx + 3, ty + 13, &badge, bw - 4, ACCENT, true);
            }
        } else if remote_online {
            let cpu_clr = if l.cpu_total_pct >= 85.0 {
                HOT
            } else if l.cpu_total_pct >= 70.0 {
                WARN
            } else {
                OK
            };
            c.bordered_bar(grid_x, grid_y + 4, grid_w, 10, l.cpu_total_pct, cpu_clr, PANEL);
            c.text_trunc(
                grid_x,
                grid_y + 30,
                &format!("Remote host total ({core_cnt} vCPU)"),
                grid_w,
                MUTED,
                false,
            );
        } else {
            c.text_trunc(
                grid_x,
                grid_y + 22,
                "No live telemetry (host offline/probing)",
                grid_w,
                MUTED,
                false,
            );
        }

        // -- GPU Card --
        let gx = cx + cpu_w + gap;
        let gpu_hdr = if gpus.is_empty() {
            "none".to_string()
        } else {
            let used: u64 = gpus.iter().map(|g| g.mem_used_mib).sum();
            let tot: u64 = gpus.iter().map(|g| g.mem_total_mib).sum();
            let extra = if gpus.len() > 8 {
                format!(" (+{})", gpus.len() - 8)
            } else {
                String::new()
            };
            format!("{} GPU{} | {} / {}", gpus.len(), extra, fmt_mib(used), fmt_mib(tot))
        };
        let gpu_title = if remote_meta.and_then(|rn| rn.slurm.as_ref()).is_some() && !gpus.is_empty()
        {
            "SLURM GPU (LIVE)"
        } else {
            "GPU (GPUSTAT)"
        };
        c.panel(gx, kpi_y, gpu_w, kpi_h, gpu_title, &gpu_hdr);
        if gpus.is_empty() {
            let msg = if let Some(rn) = remote_meta {
                if rn.status != "online" {
                    format!("Host is {}", rn.status)
                } else {
                    "No GPU reported on remote host".to_string()
                }
            } else {
                "No GPU detected".to_string()
            };
            let clr = remote_meta
                .filter(|r| r.status != "online")
                .map(|r| status_color(&r.status))
                .unwrap_or(MUTED);
            c.text_trunc(gx + 12, kpi_y + 56, &msg, gpu_w - 24, clr, false);
        } else if gpus.len() <= 2 {
            let inner_x = gx + 10;
            let inner_w = gpu_w - 20;
            let avail_h = kpi_h - 36;
            let sub_gap = 6;
            let sub_h = if gpus.len() == 1 {
                avail_h.min(96)
            } else {
                ((avail_h - sub_gap) / 2).max(46)
            };
            let mut sy = kpi_y + 28;
            for g in gpus {
                let vram_pct = if g.mem_total_mib > 0 {
                    (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
                } else {
                    0.0
                };
                let pickable = gpu_is_pickable(remote_meta, g);
                let (card_bg, card_brd) =
                    gpu_card_colors(c, ui, pickable, g.index, [inner_x, sy, inner_w, sub_h]);
                c.round_box(inner_x, sy, inner_w, sub_h, card_bg, card_brd, PANEL);

                // Top line: bold GPU name (left) | bold util% + MiB (right)
                let util_s = format!("{}%", g.util_pct);
                let mem_s = format!(" | {}/{} MiB", g.mem_used_mib, g.mem_total_mib);
                let right_w = ((util_s.len() + mem_s.len()) as i32) * cw;
                let reserve = pickable && ui.compute.enabled();
                let toggle_w = if reserve { 20 } else { 0 };
                let right_x = (inner_x + inner_w - right_w - 10 - toggle_w).max(inner_x + 70);
                if reserve {
                    reserve_toggle(c, ui, host, g.index, [inner_x + inner_w - 22, sy + 5]);
                }
                let title = format!("GPU{} {}", g.index, g.name);
                c.text_trunc(
                    inner_x + 10,
                    sy + 16,
                    &title,
                    (right_x - (inner_x + 10) - 8).max(32),
                    TEXT,
                    true,
                );
                let u_w = (util_s.len() as i32) * cw;
                if right_x + u_w <= inner_x + inner_w - 8 {
                    c.text_bold(right_x, sy + 16, &util_s, TEXT);
                    c.text_trunc(
                        right_x + u_w,
                        sy + 16,
                        &mem_s,
                        (inner_x + inner_w - (right_x + u_w) - 8).max(0),
                        MUTED,
                        false,
                    );
                }

                // Bordered purple VRAM bar
                let bar_y = sy + 22;
                let bar_h = if sub_h >= 62 { 8 } else { 7 };
                c.bordered_bar(
                    inner_x + 10,
                    bar_y,
                    inner_w - 20,
                    bar_h,
                    vram_pct,
                    if vram_pct >= 90.0 { HOT } else { GPU },
                    BG,
                );

                // Stats line: temp / power / fan
                let stats_lbl = if g.temp_c > 0 || g.power_limit_w > 0.0 || !is_win {
                    format!(
                        "{}C  {:.0}/{:.0}W{}",
                        g.temp_c,
                        g.power_w,
                        g.power_limit_w,
                        g.fan_pct.map(|f| format!("  FAN {f}%")).unwrap_or_default()
                    )
                } else {
                    format!("VRAM {:.0}%", vram_pct)
                };
                let stats_lbl = match gpu_lease(ui, host, g.index) {
                    Some((owner, mins)) => format!("LEASED {owner} {mins}m  {stats_lbl}"),
                    None => stats_lbl,
                };
                let stats_y = bar_y + bar_h + 13;
                if stats_y <= sy + sub_h - 4 {
                    c.text_trunc(
                        inner_x + 10,
                        stats_y,
                        &stats_lbl,
                        inner_w - 20,
                        MUTED,
                        false,
                    );
                }

                // Purple-bordered GPU process chips (`.gpu-chip`)
                let chip_y = stats_y + 6;
                let chip_h = 18;
                if !g.processes.is_empty() && chip_y + chip_h <= sy + sub_h - 4 {
                    let mut px = inner_x + 10;
                    let max_px = inner_x + inner_w - 10;
                    for p in g.processes.iter().take(4) {
                        let kind = if p.kind.is_empty() {
                            String::new()
                        } else {
                            format!(" {}", p.kind)
                        };
                        let chip_lbl = format!(
                            "{}:{} ({}{})",
                            p.pid,
                            trunc_chars(&p.comm, 12),
                            fmt_mib(p.mem_mib),
                            kind
                        );
                        let chip_w = (chip_lbl.chars().count() as i32) * cw + 12;
                        if px + chip_w > max_px {
                            if px == inner_x + 10 && max_px - px >= 48 {
                                let avail_w = max_px - px;
                                c.round_box(px, chip_y, avail_w, chip_h, GPU_CHIP_BG, GPU, BG);
                                c.text_trunc(
                                    px + 6,
                                    chip_y + 13,
                                    &chip_lbl,
                                    avail_w - 10,
                                    GPU_CHIP_TEXT,
                                    false,
                                );
                                c.hits.push(HitRect {
                                    x: px,
                                    y: chip_y,
                                    w: avail_w,
                                    h: chip_h,
                                    action: HitAction::SelectGroup(p.comm.clone()),
                                });
                            }
                            break;
                        }
                        let ch_hov = c.is_hovered(px, chip_y, chip_w, chip_h);
                        c.round_box(
                            px,
                            chip_y,
                            chip_w,
                            chip_h,
                            GPU_CHIP_BG,
                            if ch_hov { ACCENT } else { GPU },
                            BG,
                        );
                        c.text(px + 6, chip_y + 13, &chip_lbl, GPU_CHIP_TEXT);
                        c.hits.push(HitRect {
                            x: px,
                            y: chip_y,
                            w: chip_w,
                            h: chip_h,
                            action: HitAction::SelectGroup(p.comm.clone()),
                        });
                        px += chip_w + 5;
                    }
                }
                if pickable {
                    c.hits.push(HitRect {
                        x: inner_x,
                        y: sy,
                        w: inner_w,
                        h: sub_h,
                        action: HitAction::SelectGpu(g.index),
                    });
                }
                sy += sub_h + sub_gap;
            }
        } else {
            let cols = 2;
            let gap_x = 6;
            let gap_y = 4;
            let cell_w = (gpu_w - 20 - gap_x * (cols - 1)) / cols;
            let rows = ((gpus.len().min(8) as i32) + cols - 1) / cols;
            let avail_h = (kpi_h - 36).max(48);
            let cell_h = ((avail_h - gap_y * (rows - 1).max(0)) / rows.max(1)).clamp(22, 34);
            for (i, g) in gpus.iter().take(8).enumerate() {
                let col = (i as i32) % cols;
                let row = (i as i32) / cols;
                let cx0 = gx + 10 + col * (cell_w + gap_x);
                let cy0 = kpi_y + 28 + row * (cell_h + gap_y);
                let vp = if g.mem_total_mib > 0 {
                    (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
                } else {
                    0.0
                };
                let pickable = gpu_is_pickable(remote_meta, g);
                let (card_bg, card_brd) =
                    gpu_card_colors(c, ui, pickable, g.index, [cx0, cy0, cell_w, cell_h]);
                c.round_box(cx0, cy0, cell_w, cell_h, card_bg, card_brd, PANEL);
                let reserve = pickable && ui.compute.enabled();
                if reserve {
                    // Registered before the card so that it wins the click.
                    reserve_toggle(c, ui, host, g.index, [cx0 + cell_w - 18, cy0 + 3]);
                }
                if pickable {
                    c.hits.push(HitRect {
                        x: cx0,
                        y: cy0,
                        w: cell_w,
                        h: cell_h,
                        action: HitAction::SelectGpu(g.index),
                    });
                }
                let tail = match gpu_lease(ui, host, g.index) {
                    Some((owner, mins)) => format!("{owner} {mins}m"),
                    None => format!("{}C", g.temp_c),
                };
                let lbl = format!(
                    "G{} {:>2}% {}/{} {tail}",
                    g.index,
                    g.util_pct,
                    fmt_mib(g.mem_used_mib),
                    fmt_mib(g.mem_total_mib),
                );
                c.text_trunc(
                    cx0 + 6,
                    cy0 + 13,
                    &lbl,
                    cell_w - if reserve { 28 } else { 12 },
                    if vp >= 50.0 { GPU_TEXT } else { TEXT },
                    false,
                );
                c.bordered_bar(
                    cx0 + 6,
                    cy0 + cell_h - 8,
                    cell_w - 12,
                    6,
                    vp,
                    if vp >= 85.0 { HOT } else { GPU },
                    BG,
                );
            }
        }
    }

    fn render_groups_panel<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        lx: i32,
        split_y: i32,
        left_w: i32,
        split_h: i32,
        l: &LocalSnapshot,
        ui: &mut UiState,
    ) {
        let cw = c.surf.char_w().max(1);
        c.scroll_zones.push(ScrollZone {
            x: lx,
            y: split_y,
            w: left_w,
            h: split_h,
            target: ScrollTarget::Groups,
        });
        let spacious = split_h >= 240;
        let row_h = if spacious { 56 } else { 38 };
        let max_grp_rows = ((split_h - 38) / row_h).max(1) as usize;
        let max_grp_scroll = l.command_groups.len().saturating_sub(max_grp_rows);
        if ui.group_scroll > max_grp_scroll {
            ui.group_scroll = max_grp_scroll;
        }
        let grp_range = fmt_scroll_range(ui.group_scroll, max_grp_rows, l.command_groups.len());
        let has_pss = l.command_groups.iter().any(|g| g.pss_kib.is_some());
        let grp_base_hint = match &ui.group_filter {
            Some(f) => format!("filter: {f} | click"),
            None if has_pss => "PSS|GPU | click".to_string(),
            None => "RSS|GPU | click".to_string(),
        };
        let grp_right = compose_panel_right(left_w, cw, &grp_base_hint, grp_range.as_deref());
        c.panel(lx, split_y, left_w, split_h, "TOP MEMORY (HOST | GPU)", &grp_right);

        let max_host_kib = l
            .command_groups
            .iter()
            .map(|g| g.host_mem_kib())
            .max()
            .unwrap_or(1)
            .max(1);
        let max_gpu_mib = l
            .command_groups
            .iter()
            .map(|g| g.gpu_mem_mib)
            .max()
            .unwrap_or(1)
            .max(1);
        let mut ry = split_y + 30;
        for g in l.command_groups.iter().skip(ui.group_scroll).take(max_grp_rows) {
            let is_sel = ui.group_filter.as_deref() == Some(g.name.as_str());
            let g_hov_id = 0x1000_0000_u64 | (g.top_pid as u64);
            let is_hov = ui.hovered_id == Some(g_hov_id);
            let card_w = left_w - 22;
            let card_h = row_h - 6;
            let card_bg = if is_sel {
                ACCENT_BG
            } else if is_hov {
                HOVER_BG
            } else {
                BG
            };
            let card_brd = if is_sel || is_hov {
                ACCENT
            } else {
                CTRL_BORDER
            };
            c.round_box(lx + 10, ry, card_w, card_h, card_bg, card_brd, PANEL);

            // Top line right: H:9.2G | G:18.0G [C 0,1]
            let kind_badge = if g.gpu_mem_mib > 0 && !g.gpu_kind.is_empty() {
                let b = if g.gpu_devs.is_empty() {
                    g.gpu_kind.clone()
                } else {
                    format!("{} {}", g.gpu_kind, g.gpu_devs)
                };
                Some(b)
            } else {
                None
            };
            let mut right_x = lx + 10 + card_w - 8;
            if let Some(ref kb) = kind_badge {
                let kw = (kb.chars().count() as i32) * cw + 10;
                if card_w > 180 {
                    right_x -= kw;
                    c.round_box(right_x, ry + 4, kw, 16, KIND_BG, KIND_BORDER, card_bg);
                    c.text_bold(right_x + 5, ry + 15, kb, GPU_CHIP_TEXT);
                    right_x -= 5;
                }
            }
            let gpu_s = if g.gpu_mem_mib > 0 {
                format!("G:{}", fmt_mib(g.gpu_mem_mib))
            } else {
                "G:-".to_string()
            };
            let gw = (gpu_s.chars().count() as i32) * cw;
            right_x -= gw;
            if right_x > lx + 92 {
                c.text(
                    right_x,
                    ry + 16,
                    &gpu_s,
                    if g.gpu_mem_mib > 0 { GPU_TEXT } else { MUTED },
                );
            }
            let sep_w = 3 * cw;
            right_x -= sep_w;
            if right_x > lx + 80 {
                c.text(right_x, ry + 16, " | ", MUTED);
            }
            let host_kib = g.host_mem_kib();
            let host_s = format!("H:{}", fmt_kib(host_kib));
            let hw = (host_s.chars().count() as i32) * cw;
            right_x -= hw;
            if right_x > lx + 64 {
                c.text_bold(right_x, ry + 16, &host_s, HOST_VAL);
            }

            // Top line left: bold command name + muted xN
            let name_max_w = (right_x - (lx + 18) - 6).max(48);
            let cnt_s = format!(" x{}", g.count);
            let cnt_w = (cnt_s.len() as i32) * cw;
            if name_max_w > cnt_w + 24 {
                let n_max = name_max_w - cnt_w;
                let n_disp = trunc_chars(&g.name, (n_max / cw).max(3) as usize);
                c.text_bold(lx + 18, ry + 16, &n_disp, TEXT);
                let cx_pos = lx + 18 + (n_disp.chars().count() as i32) * cw;
                c.text(cx_pos, ry + 16, &cnt_s, MUTED);
            } else {
                c.text_trunc(lx + 18, ry + 16, &g.name, name_max_w, TEXT, true);
            }

            // Middle: HOST | GPU split bar
            let bx = lx + 18;
            let bw = card_w - 16;
            let half = (bw - 8) / 2;
            let by = ry + 24;
            let host_pct = (host_kib as f64 / max_host_kib as f64) * 100.0;
            let gpu_pct = if g.gpu_mem_mib > 0 {
                (g.gpu_mem_mib as f64 / max_gpu_mib as f64) * 100.0
            } else {
                0.0
            };
            c.bar(bx, by, half, 5, host_pct, if is_sel { OK } else { ACCENT });
            c.fill(bx + half + 3, by - 2, 2, 9, BORDER);
            c.bar(bx + half + 8, by, half, 5, gpu_pct, GPU);

            // Bottom line (Web UI `.group-sample`): CPU% · sample_cmd
            if spacious {
                let sample = if g.sample_cmd.is_empty() {
                    format!("CPU {:.1}%", g.cpu_pct)
                } else {
                    format!("CPU {:.1}% | {}", g.cpu_pct, g.sample_cmd)
                };
                c.text_trunc(bx, ry + 43, &sample, bw, MUTED, false);
            }

            let gpu_part = if g.gpu_mem_mib > 0 {
                let kind = if g.gpu_kind.is_empty() {
                    String::new()
                } else if g.gpu_devs.is_empty() {
                    format!(" [{}]", g.gpu_kind)
                } else {
                    format!(" [{} {}]", g.gpu_kind, g.gpu_devs)
                };
                format!("{} {}", fmt_mib(g.gpu_mem_mib), kind)
                    .trim_end()
                    .to_string()
            } else {
                "-".to_string()
            };
            c.hits.push(HitRect {
                x: lx + 10,
                y: ry,
                w: card_w,
                h: card_h,
                action: HitAction::SelectGroup(g.name.clone()),
            });
            let host_stat = match g.pss_kib {
                Some(pss) if g.rss_kib > pss => format!(
                    "HOST {} PSS (sum RSS {}, {:.1}%)",
                    fmt_kib(pss),
                    fmt_kib(g.rss_kib),
                    g.mem_pct
                ),
                Some(pss) => format!("HOST {} PSS ({:.1}%)", fmt_kib(pss), g.mem_pct),
                None => format!("HOST {} RSS ({:.1}%)", fmt_kib(g.rss_kib), g.mem_pct),
            };
            c.hovers.push(HoverZone {
                id: g_hov_id,
                x: lx + 10,
                y: ry,
                w: card_w,
                h: card_h,
                title: format!(
                    "{} (x{} {}, top PID {})",
                    g.name,
                    g.count,
                    if g.count == 1 { "proc" } else { "procs" },
                    g.top_pid
                ),
                stats: format!("{host_stat} | GPU {gpu_part} | CPU {:.1}%", g.cpu_pct),
                cwd: g.sample_cwd.clone(),
                cmdline: g.sample_cmd.clone(),
                card: None,
            });
            ry += row_h;
        }
        c.scrollbar(
            lx + left_w - 8,
            split_y + 30,
            split_h - 38,
            ui.group_scroll,
            max_grp_rows,
            l.command_groups.len(),
        );
    }

    fn summarize_gpu_models(gpus: &[GpuInfo]) -> String {
        let mut counts: Vec<(String, u32, u64)> = Vec::new();
        for g in gpus {
            let clean = g
                .name
                .split_once(':')
                .map(|(_, rest)| rest.trim())
                .unwrap_or(g.name.trim())
                .replace("NVIDIA GeForce ", "RTX/GTX ")
                .replace("RTX/GTX RTX ", "RTX ")
                .replace("RTX/GTX GTX ", "GTX ")
                .replace("NVIDIA ", "");
            if let Some(entry) = counts
                .iter_mut()
                .find(|(n, _, tot)| n == &clean && *tot == g.mem_total_mib)
            {
                entry.1 += 1;
            } else {
                counts.push((clean, 1, g.mem_total_mib));
            }
        }
        counts
            .into_iter()
            .map(|(name, cnt, mem_mib)| {
                let per = if mem_mib > 0 {
                    format!(" ({})", fmt_mib(mem_mib))
                } else {
                    String::new()
                };
                if cnt > 1 {
                    format!("{cnt}x {name}{per}")
                } else {
                    format!("{name}{per}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn format_storage_summary(mounts: &[StorageMount]) -> Option<String> {
        if mounts.is_empty() {
            return None;
        }
        let parts: Vec<String> = mounts
            .iter()
            .take(3)
            .map(|m| {
                format!(
                    "{} {:.0}% ({}/{})",
                    m.mount,
                    m.used_pct,
                    fmt_kib(m.used_kib),
                    fmt_kib(m.total_kib)
                )
            })
            .collect();
        let extra = if mounts.len() > 3 {
            format!(" +{}", mounts.len() - 3)
        } else {
            String::new()
        };
        Some(format!("DISK  {}{}", parts.join("  |  "), extra))
    }

    fn append_gpu_spec_sections(
        gpus: &[GpuInfo],
        bars: &mut Vec<NodeSpecBar>,
        gpu_chips: &mut Vec<NodeGpuChip>,
        footer: &mut Vec<(String, u32)>,
    ) {
        if gpus.is_empty() {
            footer.push(("GPU   None (CPU-only host)".to_string(), MUTED));
            return;
        }
        if gpus.len() <= 4 {
            for g in gpus {
                let vram_pct = if g.mem_total_mib > 0 {
                    (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
                } else {
                    0.0
                };
                let bar_clr = if vram_pct >= 90.0 {
                    HOT
                } else if vram_pct >= 75.0 {
                    WARN
                } else {
                    GPU
                };
                let pwr = if g.power_limit_w > 0.0 {
                    format!(" {:.0}/{:.0}W", g.power_w, g.power_limit_w)
                } else if g.power_w > 0.0 {
                    format!(" {:.0}W", g.power_w)
                } else {
                    String::new()
                };
                let temp = if g.temp_c > 0 {
                    format!(" {}C", g.temp_c)
                } else {
                    String::new()
                };
                let spec_cap = if g.mem_total_mib > 0 {
                    format!(" ({})", fmt_mib(g.mem_total_mib))
                } else {
                    String::new()
                };
                bars.push(NodeSpecBar {
                    tag: format!("GPU{}", g.index),
                    spec: format!("{}{}", g.name, spec_cap),
                    value: format!(
                        "{}/{}  U:{}%{}{}",
                        fmt_mib(g.mem_used_mib),
                        fmt_mib(g.mem_total_mib),
                        g.util_pct,
                        temp,
                        pwr
                    ),
                    pct: vram_pct,
                    secondary_pct: 0.0,
                    color: bar_clr,
                    secondary_color: 0,
                    tag_color: GPU_TEXT,
                });
            }
        } else {
            let total_used: u64 = gpus.iter().map(|g| g.mem_used_mib).sum();
            let total_cap: u64 = gpus.iter().map(|g| g.mem_total_mib).sum();
            let vram_pct = if total_cap > 0 {
                (total_used as f64 / total_cap as f64) * 100.0
            } else {
                0.0
            };
            let avg_util = gpus.iter().map(|g| g.util_pct as u64).sum::<u64>() / gpus.len() as u64;
            let max_temp = gpus.iter().map(|g| g.temp_c).max().unwrap_or(0);
            let sum_pwr: f64 = gpus.iter().map(|g| g.power_w).sum();
            let bar_clr = if vram_pct >= 90.0 {
                HOT
            } else if vram_pct >= 75.0 {
                WARN
            } else {
                GPU
            };
            let models = summarize_gpu_models(gpus);
            bars.push(NodeSpecBar {
                tag: "GPUS".to_string(),
                spec: format!("{models}  (total {})", fmt_mib(total_cap)),
                value: format!(
                    "{}/{} ({:.0}%)  avgU:{}%  max{}C  {:.0}W",
                    fmt_mib(total_used),
                    fmt_mib(total_cap),
                    vram_pct,
                    avg_util,
                    max_temp,
                    sum_pwr
                ),
                pct: vram_pct,
                secondary_pct: 0.0,
                color: bar_clr,
                secondary_color: 0,
                tag_color: GPU_TEXT,
            });
            for g in gpus.iter().take(8) {
                let gpct = if g.mem_total_mib > 0 {
                    (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
                } else {
                    0.0
                };
                let c_clr = if gpct >= 90.0 {
                    HOT
                } else if gpct >= 75.0 {
                    WARN
                } else if g.util_pct > 0 || g.mem_used_mib > 0 {
                    GPU
                } else {
                    MUTED
                };
                gpu_chips.push(NodeGpuChip {
                    label: format!("#{} {:>2}% {}", g.index, g.util_pct, fmt_mib(g.mem_used_mib)),
                    vram_pct: gpct,
                    bar_color: c_clr,
                });
            }
            if gpus.len() > 8 {
                footer.push((format!("GPU   +{} more GPUs", gpus.len() - 8), GPU_TEXT));
            }
        }
    }

    pub fn build_local_node_card(local: &LocalSnapshot, gpus: &[GpuInfo]) -> NodeSpecCard {
        let cores = local.cpu_cores_pct.len().max(1);
        let cpu_spec = if local.cpu_model.is_empty() {
            format!("{cores} cores")
        } else {
            format!("{} ({cores}c)", local.cpu_model)
        };
        let mem_pct = if local.mem.total_kib > 0 {
            (local.mem.used_kib as f64 / local.mem.total_kib as f64) * 100.0
        } else {
            0.0
        };
        let cache_kib = local.mem.cached_kib.saturating_add(local.mem.buffers_kib);
        let cache_pct = if local.mem.total_kib > 0 {
            ((cache_kib as f64 / local.mem.total_kib as f64) * 100.0).min(100.0 - mem_pct)
        } else {
            0.0
        };
        let mut bars = vec![
            NodeSpecBar {
                tag: "CPU".to_string(),
                spec: cpu_spec,
                value: format!(
                    "{:.1}%  load {:.2} {:.2}",
                    local.cpu_total_pct, local.load_1, local.load_5
                ),
                pct: local.cpu_total_pct,
                secondary_pct: 0.0,
                color: pct_color(local.cpu_total_pct),
                secondary_color: 0,
                tag_color: ACCENT,
            },
            NodeSpecBar {
                tag: "RAM".to_string(),
                spec: format!(
                    "{} total  |  avail {}  |  cache {}",
                    fmt_kib(local.mem.total_kib),
                    fmt_kib(local.mem.available_kib),
                    fmt_kib(cache_kib)
                ),
                value: format!(
                    "{}/{} ({:.0}%)",
                    fmt_kib(local.mem.used_kib),
                    fmt_kib(local.mem.total_kib),
                    mem_pct
                ),
                pct: mem_pct,
                secondary_pct: cache_pct.max(0.0),
                color: if mem_pct >= 85.0 {
                    HOT
                } else if mem_pct >= 70.0 {
                    WARN
                } else {
                    ACCENT
                },
                secondary_color: CACHED,
                tag_color: OK_TEXT,
            },
        ];
        if local.mem.swap_total_kib > 0 {
            let sw_pct =
                (local.mem.swap_used_kib as f64 / local.mem.swap_total_kib as f64) * 100.0;
            bars.push(NodeSpecBar {
                tag: "SWAP".to_string(),
                spec: format!("{} total", fmt_kib(local.mem.swap_total_kib)),
                value: format!(
                    "{}/{} ({:.0}%)",
                    fmt_kib(local.mem.swap_used_kib),
                    fmt_kib(local.mem.swap_total_kib),
                    sw_pct
                ),
                pct: sw_pct,
                secondary_pct: 0.0,
                color: if sw_pct >= 75.0 { WARN } else { MUTED },
                secondary_color: 0,
                tag_color: MUTED,
            });
        }
        let mut gpu_chips = Vec::new();
        let mut footer = Vec::new();
        append_gpu_spec_sections(gpus, &mut bars, &mut gpu_chips, &mut footer);
        if let Some(disk) = format_storage_summary(&local.storage) {
            footer.push((disk, OK_TEXT));
        }
        NodeSpecCard {
            header: format!("{}  [LOCAL]", local.hostname),
            badge: format!("ONLINE  up {}", fmt_uptime(local.uptime_sec)),
            badge_color: OK,
            meta: format!(
                "kernel {}  |  {} tasks ({} run)",
                local.kernel, local.proc_total, local.proc_running
            ),
            bars,
            gpu_chips,
            footer,
        }
    }

    pub fn build_remote_node_card(n: &RemoteNodeSnapshot) -> NodeSpecCard {
        let host_part = if !n.hostname.is_empty() && n.hostname != n.alias {
            format!("{} ({})", n.alias, n.hostname)
        } else if n.target != n.alias {
            format!("{} ({})", n.alias, n.target)
        } else {
            n.alias.clone()
        };
        let badge = if n.status == "online" {
            let rtt = if n.latency_ms > 0 {
                format!(" {}ms", n.latency_ms)
            } else {
                String::new()
            };
            format!("ONLINE{}  up {}", rtt, fmt_uptime(n.uptime_sec))
        } else {
            n.status.to_ascii_uppercase()
        };

        let mut meta_parts: Vec<String> = Vec::new();
        if n.target != n.alias {
            meta_parts.push(format!("addr {}", n.target));
        }
        if let Some(ref jump) = n.jump_host {
            meta_parts.push(format!("via {jump}"));
        }
        if let Some(ref user) = n.user {
            meta_parts.push(format!("user {user}"));
        }
        if !n.kernel.is_empty() {
            meta_parts.push(format!("kernel {}", n.kernel));
        }
        if n.active_sessions > 0 {
            meta_parts.push(format!("SSHx{}", n.active_sessions));
        }
        let meta = if meta_parts.is_empty() {
            format!("source: {}", n.source)
        } else {
            meta_parts.join("  |  ")
        };

        let mut bars = Vec::new();
        let mut gpu_chips = Vec::new();
        let mut footer = Vec::new();

        if n.status == "online" {
            let cores = n.cpu_count.max(1);
            let cpu_spec = if n.cpu_model.is_empty() {
                format!("{cores} cores")
            } else {
                format!("{} ({cores}c)", n.cpu_model)
            };
            bars.push(NodeSpecBar {
                tag: "CPU".to_string(),
                spec: cpu_spec,
                value: format!("{:.1}%  load {:.2} {:.2}", n.cpu_pct, n.load_1, n.load_5),
                pct: n.cpu_pct,
                secondary_pct: 0.0,
                color: pct_color(n.cpu_pct),
                secondary_color: 0,
                tag_color: ACCENT,
            });
            if n.mem_total_kib > 0 {
                let mem_pct = (n.mem_used_kib as f64 / n.mem_total_kib as f64) * 100.0;
                let cache_pct = ((n.mem_cached_kib as f64 / n.mem_total_kib as f64) * 100.0)
                    .min(100.0 - mem_pct);
                let avail = if n.mem_available_kib > 0 {
                    n.mem_available_kib
                } else {
                    n.mem_total_kib.saturating_sub(n.mem_used_kib)
                };
                bars.push(NodeSpecBar {
                    tag: "RAM".to_string(),
                    spec: format!(
                        "{} total  |  avail {}  |  cache {}",
                        fmt_kib(n.mem_total_kib),
                        fmt_kib(avail),
                        fmt_kib(n.mem_cached_kib)
                    ),
                    value: format!(
                        "{}/{} ({:.0}%)",
                        fmt_kib(n.mem_used_kib),
                        fmt_kib(n.mem_total_kib),
                        mem_pct
                    ),
                    pct: mem_pct,
                    secondary_pct: cache_pct.max(0.0),
                    color: if mem_pct >= 85.0 {
                        HOT
                    } else if mem_pct >= 70.0 {
                        WARN
                    } else {
                        ACCENT
                    },
                    secondary_color: CACHED,
                    tag_color: OK_TEXT,
                });
            }
            if n.swap_total_kib > 0 {
                let sw_pct = (n.swap_used_kib as f64 / n.swap_total_kib as f64) * 100.0;
                bars.push(NodeSpecBar {
                    tag: "SWAP".to_string(),
                    spec: format!("{} total", fmt_kib(n.swap_total_kib)),
                    value: format!(
                        "{}/{} ({:.0}%)",
                        fmt_kib(n.swap_used_kib),
                        fmt_kib(n.swap_total_kib),
                        sw_pct
                    ),
                    pct: sw_pct,
                    secondary_pct: 0.0,
                    color: if sw_pct >= 75.0 { WARN } else { MUTED },
                    secondary_color: 0,
                    tag_color: MUTED,
                });
            }
            append_gpu_spec_sections(&n.gpus, &mut bars, &mut gpu_chips, &mut footer);
            if let Some(ref sl) = n.slurm {
                footer.push((
                    format!(
                        "SLURM {}N ({}R/{}PD)  |  CPU {}/{}  |  MEM {:.0}/{:.0}G  |  GPU {}/{}",
                        sl.nodes.len(),
                        sl.running_jobs,
                        sl.pending_jobs,
                        sl.alloc_cpus,
                        sl.total_cpus,
                        sl.alloc_mem_mib as f64 / 1024.0,
                        sl.total_mem_mib as f64 / 1024.0,
                        sl.used_gpus,
                        sl.total_gpus
                    ),
                    ACCENT,
                ));
            }
            if let Some(disk) = format_storage_summary(&n.storage) {
                footer.push((disk, OK_TEXT));
            }
        } else {
            if let Some(ref err) = n.error {
                footer.push((format!("ERROR  {err}"), HOT_TEXT));
            }
            footer.push((
                if n.status == "probing" {
                    "Probing SSH host for live CPU, GPU, memory & disk specs...".to_string()
                } else {
                    "Not probed yet - click node to inspect live CPU, GPU, memory & disk specs"
                        .to_string()
                },
                MUTED,
            ));
        }

        NodeSpecCard {
            header: host_part,
            badge,
            badge_color: status_color(&n.status),
            meta,
            bars,
            gpu_chips,
            footer,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_process_panel<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        rx: i32,
        split_y: i32,
        right_w: i32,
        split_h: i32,
        l: &LocalSnapshot,
        remote_offline: bool,
        ui: &mut UiState,
    ) {
        c.scroll_zones.push(ScrollZone {
            x: rx,
            y: split_y,
            w: right_w,
            h: split_h,
            target: ScrollTarget::Processes,
        });
        c.panel(rx, split_y, right_w, split_h, "", "");

        let narrow_tabs = right_w < 520;
        let compact_hdr = right_w < 600;
        let ctrl_y = split_y + 6;
        let ctrl_h = 22;
        let mut bx = rx + right_w - 10;

        // 1) Segmented Sort control: [ MEM | CPU | GPU | PID ] (hidden in Storage mode)
        if ui.proc_mode != ProcMode::Storage {
            let sw = if compact_hdr { 30 } else { 36 };
            let items = [
                ("MEM", sw, ui.sort == SortKey::Mem, HitAction::Sort(SortKey::Mem)),
                ("CPU", sw, ui.sort == SortKey::Cpu, HitAction::Sort(SortKey::Cpu)),
                ("GPU", sw, ui.sort == SortKey::Gpu, HitAction::Sort(SortKey::Gpu)),
                ("PID", sw, ui.sort == SortKey::Pid, HitAction::Sort(SortKey::Pid)),
            ];
            let seg_w = sw * 4 + 4;
            bx -= seg_w;
            c.seg_group(bx, ctrl_y, ctrl_h, &items, PANEL);
            bx -= if compact_hdr { 5 } else { 8 };
        }

        // 2) Segmented Mode control: [ Tree | Flat | Storage ] (narrow: Disk)
        let storage_lbl = if narrow_tabs { "Disk" } else { "Storage" };
        let w_tree = if narrow_tabs { 38 } else { 44 };
        let w_flat = if narrow_tabs { 36 } else { 42 };
        let w_stor = if narrow_tabs { 38 } else { 62 };
        let mode_items = [
            ("Tree", w_tree, ui.proc_mode == ProcMode::Tree, HitAction::SetProcMode(ProcMode::Tree)),
            ("Flat", w_flat, ui.proc_mode == ProcMode::Flat, HitAction::SetProcMode(ProcMode::Flat)),
            (
                storage_lbl,
                w_stor,
                ui.proc_mode == ProcMode::Storage,
                HitAction::SetProcMode(ProcMode::Storage),
            ),
        ];
        let mode_w = w_tree + w_flat + w_stor + 4;
        bx -= mode_w;
        c.seg_group(bx, ctrl_y, ctrl_h, &mode_items, PANEL);

        let ctrl_gap = if compact_hdr { 5 } else { 7 };

        // 3) [+All] / [-All] toggle (Tree mode only)
        if ui.proc_mode == ProcMode::Tree {
            let exp_w = if compact_hdr { 38 } else { 44 };
            bx -= exp_w + ctrl_gap;
            c.button(
                bx,
                ctrl_y,
                exp_w,
                ctrl_h,
                if ui.expand_all { "-All" } else { "+All" },
                ui.expand_all,
                HitAction::ToggleExpandAll,
            );
        }

        // 4) Inline Search box (Web UI `#searchInput` style when wide, compact `/` when narrow)
        let show_clear = (ui.proc_mode != ProcMode::Storage
            && (ui.group_filter.is_some() || ui.gpu_filter.is_some()))
            || !ui.search_query.is_empty();
        if show_clear {
            let clr_w = if compact_hdr { 44 } else { 50 };
            bx -= clr_w + ctrl_gap;
            c.button(bx, ctrl_y, clr_w, ctrl_h, "Clear", false, HitAction::ClearFilter);
        }

        let wide_search = right_w >= 680;
        let srch_w = if wide_search {
            if ui.proc_mode == ProcMode::Storage { 164 } else { 150 }
        } else if right_w >= 540 {
            92
        } else {
            24
        };
        if bx - srch_w - ctrl_gap > rx + 110 {
            bx -= srch_w + ctrl_gap;
            let srch_hov = c.is_hovered(bx, ctrl_y, srch_w, ctrl_h);
            let srch_brd = if ui.search_active || !ui.search_query.is_empty() || srch_hov {
                ACCENT
            } else {
                CTRL_BORDER
            };
            c.round_box(bx, ctrl_y, srch_w, ctrl_h, BG, srch_brd, PANEL);
            let placeholder = if ui.proc_mode == ProcMode::Storage {
                if wide_search { "Filter mount/fs..." } else { "/ filter" }
            } else if wide_search {
                "Filter cmd/pid..."
            } else {
                "/ filter"
            };
            let (s_txt, s_clr) = if ui.search_active {
                (format!("/{}|", ui.search_query), TEXT)
            } else if !ui.search_query.is_empty() {
                (format!("/{}", ui.search_query), ACCENT)
            } else if srch_w <= 30 {
                ("/".to_string(), MUTED)
            } else {
                (placeholder.to_string(), MUTED)
            };
            c.text_trunc(
                bx + 7,
                ctrl_y + 15,
                &s_txt,
                (srch_w - 12).max(8),
                s_clr,
                ui.search_active,
            );
            c.hits.push(HitRect {
                x: bx,
                y: ctrl_y,
                w: srch_w,
                h: ctrl_h,
                action: HitAction::StartSearch,
            });
        } else {
            let mini_w = 24;
            bx -= mini_w + ctrl_gap;
            c.button(
                bx,
                ctrl_y,
                mini_w,
                ctrl_h,
                "/",
                ui.search_active || !ui.search_query.is_empty(),
                HitAction::StartSearch,
            );
        }

        let avail_title_px = (bx - (rx + 18)).max(0);
        let title_clr = if ui.search_active || !ui.search_query.is_empty() {
            ACCENT
        } else {
            MUTED
        };

        match ui.proc_mode {
            ProcMode::Tree => {
                render_tree_panel(c, rx, split_y, right_w, split_h, bx, avail_title_px, title_clr, l, ui);
            }
            ProcMode::Flat => {
                render_flat_panel(c, rx, split_y, right_w, split_h, bx, avail_title_px, title_clr, l, ui);
            }
            ProcMode::Storage => {
                render_storage_panel(
                    c,
                    rx,
                    split_y,
                    right_w,
                    split_h,
                    bx,
                    avail_title_px,
                    title_clr,
                    l,
                    remote_offline,
                    ui,
                );
            }
        }
    }

    fn fmt_proc_host_tip(
        p: &crate::procfs::ProcessInfo,
        tree_kib: Option<u64>,
        descendants: usize,
    ) -> String {
        let self_s = match p.pss_kib {
            Some(pss) if p.rss_kib > pss => {
                format!("{} PSS ({} RSS)", fmt_kib(pss), fmt_kib(p.rss_kib))
            }
            Some(pss) => format!("{} PSS", fmt_kib(pss)),
            None => format!("{} RSS", fmt_kib(p.rss_kib)),
        };
        if let Some(tk) = tree_kib {
            if descendants > 0 {
                return format!("HOST {self_s} | tree {} (+{descendants})", fmt_kib(tk));
            }
        }
        format!("HOST {self_s} ({:.1}%)", p.mem_pct)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_proc_header_title<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        title_x: i32,
        btn_left_x: i32,
        y: i32,
        avail_px: i32,
        l: &LocalSnapshot,
        ui: &UiState,
        is_tree: bool,
        range: Option<&str>,
        title_clr: u32,
    ) {
        let cw = c.surf.char_w().max(1);
        let (title_slot, range_x) = if let Some(r) = range {
            let r_px = (r.chars().count() as i32) * cw + 6;
            if avail_px >= r_px + 40 {
                (avail_px - r_px, Some(btn_left_x - r_px))
            } else if avail_px >= r_px {
                (0, Some(btn_left_x - r_px))
            } else {
                (avail_px, None)
            }
        } else {
            (avail_px, None)
        };

        if title_slot >= cw {
            let title = if ui.search_active {
                format!("SEARCH: /{}|", ui.search_query)
            } else if !ui.search_query.is_empty() {
                format!("FILTER: /{}", ui.search_query)
            } else if let Some(idx) = ui.gpu_filter {
                let mode = if is_tree { "TREE" } else { "FLAT" };
                match ui.group_filter {
                    Some(ref gf) => format!("{mode} [GPU{idx} | {gf}]"),
                    None => format!("{mode} [GPU{idx} ONLY]"),
                }
            } else if let Some(ref gf) = ui.group_filter {
                let mode = if is_tree { "TREE" } else { "FLAT" };
                if let Some(g) = l.command_groups.iter().find(|g| g.name == *gf) {
                    let metric = if g.pss_kib.is_some() { "PSS" } else { "RSS" };
                    format!(
                        "{mode} [{} x{} | {} {metric}]",
                        g.name,
                        g.count,
                        fmt_kib(g.host_mem_kib())
                    )
                } else {
                    format!("{mode} [{gf}]")
                }
            } else if is_tree {
                let full = "PROCESS TREE (CLICK TO EXPAND)";
                let med = "PROCESS TREE";
                if (full.len() as i32) * cw <= title_slot {
                    full.to_string()
                } else if (med.len() as i32) * cw <= title_slot {
                    med.to_string()
                } else {
                    "TREE".to_string()
                }
            } else {
                let full = "PROCESSES (FLAT)";
                if (full.len() as i32) * cw <= title_slot {
                    full.to_string()
                } else if 9 * cw <= title_slot {
                    "PROC FLAT".to_string()
                } else {
                    "FLAT".to_string()
                }
            };
            c.text_trunc(title_x, y, &title, title_slot, title_clr, true);
        }

        if let (Some(r), Some(rx_pos)) = (range, range_x) {
            c.text(rx_pos, y, r, MUTED);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_tree_panel<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        rx: i32,
        split_y: i32,
        right_w: i32,
        split_h: i32,
        btn_left_x: i32,
        avail_title_px: i32,
        title_clr: u32,
        l: &LocalSnapshot,
        ui: &mut UiState,
    ) {
        let cw = c.surf.char_w().max(1);
        let hdr_y = split_y + 47;
        let p_row_h = 25;
        let visible_rows = ((split_h - 62) / p_row_h).max(1) as usize;
        let tree_rows = build_process_tree_picked(
            &l.processes,
            ui.sort.to_tree_sort(),
            &ui.expanded_pids,
            ui.expand_all,
            ProcPick {
                group: ui.group_filter.as_deref(),
                gpu: ui.gpu_filter,
            },
            &ui.search_query,
        );
        let max_scroll = tree_rows.len().saturating_sub(visible_rows);
        if ui.proc_scroll > max_scroll {
            ui.proc_scroll = max_scroll;
        }
        let proc_range = fmt_scroll_range(ui.proc_scroll, visible_rows, tree_rows.len());
        draw_proc_header_title(
            c,
            rx + 12,
            btn_left_x,
            split_y + 21,
            avail_title_px,
            l,
            ui,
            true,
            proc_range.as_deref(),
            title_clr,
        );

        // Responsive column layout matching Web UI: PID | USER | COMMAND | HOST | SWAP | CPU% | GPU (TYPE) | THR
        let inner_x = rx + 12;
        let inner_r = rx + right_w - 14;
        let avail_w = (inner_r - inner_x).max(200);
        let show_thr = avail_w >= 660;
        let show_swap = avail_w >= 600;
        let show_user = avail_w >= 460;

        let pid_w = 7 * cw;
        let user_w = if show_user { 8 * cw } else { 0 };
        let thr_w = if show_thr { 4 * cw } else { 0 };
        let gpu_w = 13 * cw;
        let cpu_w = 7 * cw;
        let swap_w = if show_swap { 6 * cw } else { 0 };
        let host_w = if avail_w >= 540 { 12 * cw } else { 7 * cw };
        let col_gap = 8;

        let mut xr = inner_r;
        let thr_x = if show_thr {
            xr -= thr_w;
            let x = xr;
            xr -= col_gap;
            Some(x)
        } else {
            None
        };
        xr -= gpu_w;
        let gpu_x = xr;
        xr -= col_gap + cpu_w;
        let cpu_x = xr;
        let swap_x = if show_swap {
            xr -= col_gap + swap_w;
            Some(xr)
        } else {
            None
        };
        xr -= col_gap + host_w;
        let host_x = xr;

        let pid_x = inner_x;
        let user_x = if show_user {
            Some(pid_x + pid_w + col_gap)
        } else {
            None
        };
        let cmd_x = if let Some(ux) = user_x {
            ux + user_w + col_gap
        } else {
            pid_x + pid_w + col_gap
        };
        let cmd_w = (host_x - col_gap - cmd_x).max(60);

        c.text_trunc(pid_x, hdr_y, "    PID", pid_w, MUTED, true);
        if let Some(ux) = user_x {
            c.text_trunc(ux, hdr_y, "USER", user_w, MUTED, true);
        }
        c.text_trunc(cmd_x, hdr_y, "COMMAND", cmd_w, MUTED, true);
        let host_hdr = if l.processes.iter().any(|p| p.pss_kib.is_some()) && host_w >= 9 * cw {
            "HOST(PSS)"
        } else {
            "HOST"
        };
        c.text_trunc(host_x, hdr_y, host_hdr, host_w, MUTED, true);
        if let Some(sx) = swap_x {
            c.text_trunc(sx, hdr_y, "SWAP", swap_w, MUTED, true);
        }
        c.text_trunc(cpu_x, hdr_y, "CPU%", cpu_w, MUTED, true);
        c.text_trunc(gpu_x, hdr_y, "GPU (TYPE)", gpu_w, MUTED, true);
        if let Some(tx) = thr_x {
            c.text_trunc(tx, hdr_y, "THR", thr_w, MUTED, true);
        }
        c.hline(rx + 8, hdr_y + 7, right_w - 16, BORDER);
        c.scrollbar(
            rx + right_w - 8,
            hdr_y + 10,
            split_h - 62,
            ui.proc_scroll,
            visible_rows,
            tree_rows.len(),
        );

        let max_rss = l
            .processes
            .iter()
            .map(|p| p.host_mem_kib())
            .max()
            .unwrap_or(1)
            .max(1);

        let mut ry = hdr_y + 10;
        for row in tree_rows.iter().skip(ui.proc_scroll).take(visible_rows) {
            let p = row.proc;
            let hover_id = 0x2000_0000_u64 | (p.pid as u64);
            let is_hovered = ui.hovered_id == Some(hover_id);
            let row_bg = if is_hovered { HOVER_BG } else { PANEL };
            if is_hovered {
                c.fill(rx + 8, ry, right_w - 18, p_row_h, HOVER_BG);
            }
            c.hline(rx + 8, ry + p_row_h - 1, right_w - 18, ROW_DIV);

            let by = ry + 16;

            // PID + USER (muted)
            let pid_s = format!("{:>7}", p.pid);
            c.text_trunc(pid_x, by, &pid_s, pid_w, MUTED, false);
            if let Some(ux) = user_x {
                c.text_trunc(ux, by, &p.user, user_w, MUTED, false);
            }

            // COMMAND with tree toggle (`>` / `v` / `.`) + bold name + cyan `+N` count pill
            let mut cx = cmd_x;
            let cmd_right = cmd_x + cmd_w;
            if !row.prefix.is_empty() {
                c.text_trunc(cx, by, &row.prefix, (cmd_right - cx).max(0), MUTED, false);
                cx += (row.prefix.chars().count() as i32) * cw;
            }
            let glyph = if row.has_children {
                if row.is_expanded { "v " } else { "> " }
            } else {
                ". "
            };
            if cx + 2 * cw < cmd_right {
                c.text_bold(
                    cx,
                    by,
                    glyph,
                    if row.has_children { ACCENT } else { MUTED },
                );
                cx += 2 * cw;
            }
            let cnt_tag = if row.has_children && !row.is_expanded {
                Some(format!("+{}", row.descendants))
            } else {
                None
            };
            let cnt_reserve = cnt_tag
                .as_ref()
                .map(|t| (t.len() as i32) * cw + 14)
                .unwrap_or(0);
            let comm_max = (cmd_right - cx - cnt_reserve).max(cw * 3);
            let comm_disp = trunc_chars(&p.comm, (comm_max / cw).max(1) as usize);
            let name_clr = if row.matches_filter { TEXT } else { MUTED };
            c.text_bold(cx, by, &comm_disp, name_clr);
            cx += (comm_disp.chars().count() as i32) * cw + 6;
            if let Some(ref tag) = cnt_tag {
                let tw = (tag.len() as i32) * cw + 8;
                if cx + tw <= cmd_right {
                    c.round_box(cx, ry + 4, tw, 16, ACCENT_BG, ACCENT_BG, row_bg);
                    c.text_bold(cx + 4, ry + 15, tag, ACCENT);
                }
            }

            // HOST (size + muted pct + thin cyan mini-bar underneath, matching `.rss-wrap`)
            let mem_pct_tree = if l.mem.total_kib > 0 {
                (row.display_rss_kib as f64 / l.mem.total_kib as f64) * 100.0
            } else {
                0.0
            };
            let host_clr = if mem_pct_tree >= 15.0 {
                HOT_ROW
            } else if mem_pct_tree >= 5.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            let rss_s = fmt_kib(row.display_rss_kib);
            let rss_w = (rss_s.len() as i32) * cw;
            c.text_bold(host_x, by - 2, &rss_s, host_clr);
            if host_w >= 11 * cw {
                let pct_s = format!(" {:>4.1}%", mem_pct_tree);
                c.text_trunc(
                    host_x + rss_w,
                    by - 2,
                    &pct_s,
                    (host_w - rss_w).max(0),
                    MUTED,
                    false,
                );
            }
            let bar_pct = ((row.display_rss_kib as f64 / max_rss as f64) * 100.0).min(100.0);
            c.bar(host_x, ry + 19, (host_w - 8).clamp(28, 64), 2, bar_pct, ACCENT);

            // SWAP
            if let Some(sx) = swap_x {
                let sw_s = if p.swap_kib > 0 {
                    fmt_kib(p.swap_kib)
                } else {
                    "-".to_string()
                };
                c.text_trunc(sx, by, &sw_s, swap_w, MUTED, false);
            }

            // CPU%
            let cpu_clr = if row.display_cpu_pct >= 80.0 {
                HOT_ROW
            } else if row.display_cpu_pct >= 25.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            let cpu_s = format!("{:>5.1}", row.display_cpu_pct);
            c.text_trunc(
                cpu_x,
                by,
                &cpu_s,
                cpu_w,
                cpu_clr,
                row.display_cpu_pct >= 25.0,
            );

            // GPU (TYPE) with purple bordered kind pill `[C]`/`[G]`/`[C+G]`
            if row.display_gpu_mib > 0 {
                let gm_s = fmt_mib(row.display_gpu_mib);
                let gm_w = (gm_s.len() as i32) * cw;
                c.text_bold(gpu_x, by, &gm_s, GPU_TEXT);
                if !row.display_gpu_kind.is_empty() {
                    let kw = (row.display_gpu_kind.len() as i32) * cw + 8;
                    let kx = gpu_x + gm_w + 5;
                    if kx + kw <= gpu_x + gpu_w {
                        c.round_box(kx, ry + 4, kw, 16, KIND_BG, KIND_BORDER, row_bg);
                        c.text_bold(kx + 4, ry + 15, &row.display_gpu_kind, GPU_CHIP_TEXT);
                    }
                }
            } else {
                c.text(gpu_x, by, "-", MUTED);
            }

            // THR
            if let Some(tx) = thr_x {
                let thr_s = format!("{:>3}", p.threads.min(999));
                c.text_trunc(tx, by, &thr_s, thr_w, MUTED, false);
            }

            if row.has_children {
                c.hits.push(HitRect {
                    x: rx + 8,
                    y: ry,
                    w: right_w - 18,
                    h: p_row_h,
                    action: HitAction::ToggleTreeNode(p.pid),
                });
            }
            let gpu_tip = if p.gpu_mem_mib > 0 {
                format!("{} [{} {}]", fmt_mib(p.gpu_mem_mib), p.gpu_kind, p.gpu_devs)
            } else if row.display_gpu_mib > 0 {
                format!(
                    "subtree {} [{}]",
                    fmt_mib(row.display_gpu_mib),
                    row.display_gpu_kind
                )
            } else {
                "-".to_string()
            };
            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: ry,
                w: right_w - 18,
                h: p_row_h,
                title: format!(
                    "PID {} (PPID {}) | {} | user: {}{}",
                    p.pid,
                    p.ppid,
                    p.comm,
                    p.user,
                    if row.descendants > 0 {
                        format!(" | +{} children", row.descendants)
                    } else {
                        String::new()
                    }
                ),
                stats: format!(
                    "{} | GPU {} | CPU {:.1}% | THR {}",
                    fmt_proc_host_tip(p, Some(row.display_rss_kib), row.descendants),
                    gpu_tip.trim(),
                    p.cpu_pct,
                    p.threads
                ),
                cwd: p.cwd.clone(),
                cmdline: p.cmdline.clone(),
                card: None,
            });
            ry += p_row_h;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_flat_panel<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        rx: i32,
        split_y: i32,
        right_w: i32,
        split_h: i32,
        btn_left_x: i32,
        avail_title_px: i32,
        title_clr: u32,
        l: &LocalSnapshot,
        ui: &mut UiState,
    ) {
        let cw = c.surf.char_w().max(1);
        let hdr_y = split_y + 47;
        let p_row_h = 25;
        let visible_rows = ((split_h - 62) / p_row_h).max(1) as usize;
        let q_lower = ui.search_query.trim().to_ascii_lowercase();
        let pick = ProcPick {
            group: ui.group_filter.as_deref(),
            gpu: ui.gpu_filter,
        };
        let mut procs: Vec<_> = l
            .processes
            .iter()
            .filter(|p| pick.accepts(p) && process_matches_query(p, &q_lower))
            .collect();
        match ui.sort {
            SortKey::Mem => procs.sort_by(|a, b| {
                let ta = a
                    .host_mem_kib()
                    .saturating_add(a.gpu_mem_mib.saturating_mul(1024));
                let tb = b
                    .host_mem_kib()
                    .saturating_add(b.gpu_mem_mib.saturating_mul(1024));
                tb.cmp(&ta)
            }),
            SortKey::Cpu => procs.sort_by(|a, b| {
                b.cpu_pct
                    .total_cmp(&a.cpu_pct)
                    .then_with(|| b.host_mem_kib().cmp(&a.host_mem_kib()))
            }),
            SortKey::Gpu => procs.sort_by(|a, b| {
                b.gpu_mem_mib
                    .cmp(&a.gpu_mem_mib)
                    .then_with(|| b.host_mem_kib().cmp(&a.host_mem_kib()))
            }),
            SortKey::Pid => procs.sort_by_key(|p| p.pid),
        }

        let max_scroll = procs.len().saturating_sub(visible_rows);
        if ui.proc_scroll > max_scroll {
            ui.proc_scroll = max_scroll;
        }
        let proc_range = fmt_scroll_range(ui.proc_scroll, visible_rows, procs.len());
        draw_proc_header_title(
            c,
            rx + 12,
            btn_left_x,
            split_y + 21,
            avail_title_px,
            l,
            ui,
            false,
            proc_range.as_deref(),
            title_clr,
        );

        let inner_x = rx + 12;
        let inner_r = rx + right_w - 14;
        let avail_w = (inner_r - inner_x).max(200);
        let show_thr = avail_w >= 660;
        let show_swap = avail_w >= 600;
        let show_user = avail_w >= 460;

        let pid_w = 7 * cw;
        let user_w = if show_user { 8 * cw } else { 0 };
        let thr_w = if show_thr { 4 * cw } else { 0 };
        let gpu_w = 13 * cw;
        let cpu_w = 7 * cw;
        let swap_w = if show_swap { 6 * cw } else { 0 };
        let host_w = if avail_w >= 540 { 12 * cw } else { 7 * cw };
        let col_gap = 8;

        let mut xr = inner_r;
        let thr_x = if show_thr {
            xr -= thr_w;
            let x = xr;
            xr -= col_gap;
            Some(x)
        } else {
            None
        };
        xr -= gpu_w;
        let gpu_x = xr;
        xr -= col_gap + cpu_w;
        let cpu_x = xr;
        let swap_x = if show_swap {
            xr -= col_gap + swap_w;
            Some(xr)
        } else {
            None
        };
        xr -= col_gap + host_w;
        let host_x = xr;

        let pid_x = inner_x;
        let user_x = if show_user {
            Some(pid_x + pid_w + col_gap)
        } else {
            None
        };
        let cmd_x = if let Some(ux) = user_x {
            ux + user_w + col_gap
        } else {
            pid_x + pid_w + col_gap
        };
        let cmd_w = (host_x - col_gap - cmd_x).max(60);

        c.text_trunc(pid_x, hdr_y, "    PID", pid_w, MUTED, true);
        if let Some(ux) = user_x {
            c.text_trunc(ux, hdr_y, "USER", user_w, MUTED, true);
        }
        c.text_trunc(cmd_x, hdr_y, "COMMAND", cmd_w, MUTED, true);
        let host_hdr = if l.processes.iter().any(|p| p.pss_kib.is_some()) && host_w >= 9 * cw {
            "HOST(PSS)"
        } else {
            "HOST"
        };
        c.text_trunc(host_x, hdr_y, host_hdr, host_w, MUTED, true);
        if let Some(sx) = swap_x {
            c.text_trunc(sx, hdr_y, "SWAP", swap_w, MUTED, true);
        }
        c.text_trunc(cpu_x, hdr_y, "CPU%", cpu_w, MUTED, true);
        c.text_trunc(gpu_x, hdr_y, "GPU (TYPE)", gpu_w, MUTED, true);
        if let Some(tx) = thr_x {
            c.text_trunc(tx, hdr_y, "THR", thr_w, MUTED, true);
        }
        c.hline(rx + 8, hdr_y + 7, right_w - 16, BORDER);
        c.scrollbar(
            rx + right_w - 8,
            hdr_y + 10,
            split_h - 62,
            ui.proc_scroll,
            visible_rows,
            procs.len(),
        );

        let max_rss = l
            .processes
            .iter()
            .map(|p| p.host_mem_kib())
            .max()
            .unwrap_or(1)
            .max(1);

        let mut ry = hdr_y + 10;
        for p in procs.iter().skip(ui.proc_scroll).take(visible_rows) {
            let hover_id = 0x2000_0000_u64 | (p.pid as u64);
            let is_hovered = ui.hovered_id == Some(hover_id);
            let row_bg = if is_hovered { HOVER_BG } else { PANEL };
            if is_hovered {
                c.fill(rx + 8, ry, right_w - 18, p_row_h, HOVER_BG);
            }
            c.hline(rx + 8, ry + p_row_h - 1, right_w - 18, ROW_DIV);

            let by = ry + 16;
            let pid_s = format!("{:>7}", p.pid);
            c.text_trunc(pid_x, by, &pid_s, pid_w, MUTED, false);
            if let Some(ux) = user_x {
                c.text_trunc(ux, by, &p.user, user_w, MUTED, false);
            }

            // Bold comm + muted args
            let comm_w = ((p.comm.chars().count() as i32) * cw).min(cmd_w);
            c.text_trunc(cmd_x, by, &p.comm, cmd_w, TEXT, true);
            if cmd_w > comm_w + 16 && p.cmdline.len() > p.comm.len() {
                c.text_trunc(
                    cmd_x + comm_w + 6,
                    by,
                    &p.cmdline,
                    cmd_w - comm_w - 6,
                    MUTED,
                    false,
                );
            }

            let host_clr = if p.mem_pct >= 15.0 {
                HOT_ROW
            } else if p.mem_pct >= 5.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            let host_kib = p.host_mem_kib();
            let rss_s = fmt_kib(host_kib);
            let rss_w = (rss_s.len() as i32) * cw;
            c.text_bold(host_x, by - 2, &rss_s, host_clr);
            if host_w >= 11 * cw {
                let pct_s = format!(" {:>4.1}%", p.mem_pct);
                c.text_trunc(
                    host_x + rss_w,
                    by - 2,
                    &pct_s,
                    (host_w - rss_w).max(0),
                    MUTED,
                    false,
                );
            }
            let bar_pct = ((host_kib as f64 / max_rss as f64) * 100.0).min(100.0);
            c.bar(host_x, ry + 19, (host_w - 8).clamp(28, 64), 2, bar_pct, ACCENT);

            if let Some(sx) = swap_x {
                let sw_s = if p.swap_kib > 0 {
                    fmt_kib(p.swap_kib)
                } else {
                    "-".to_string()
                };
                c.text_trunc(sx, by, &sw_s, swap_w, MUTED, false);
            }

            let cpu_clr = if p.cpu_pct >= 80.0 {
                HOT_ROW
            } else if p.cpu_pct >= 25.0 {
                WARN_TEXT
            } else {
                TEXT
            };
            let cpu_s = format!("{:>5.1}", p.cpu_pct);
            c.text_trunc(cpu_x, by, &cpu_s, cpu_w, cpu_clr, p.cpu_pct >= 25.0);

            if p.gpu_mem_mib > 0 {
                let gm_s = fmt_mib(p.gpu_mem_mib);
                let gm_w = (gm_s.len() as i32) * cw;
                c.text_bold(gpu_x, by, &gm_s, GPU_TEXT);
                if !p.gpu_kind.is_empty() {
                    let kw = (p.gpu_kind.len() as i32) * cw + 8;
                    let kx = gpu_x + gm_w + 5;
                    if kx + kw <= gpu_x + gpu_w {
                        c.round_box(kx, ry + 4, kw, 16, KIND_BG, KIND_BORDER, row_bg);
                        c.text_bold(kx + 4, ry + 15, &p.gpu_kind, GPU_CHIP_TEXT);
                    }
                }
            } else {
                c.text(gpu_x, by, "-", MUTED);
            }

            if let Some(tx) = thr_x {
                let thr_s = format!("{:>3}", p.threads.min(999));
                c.text_trunc(tx, by, &thr_s, thr_w, MUTED, false);
            }

            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: ry,
                w: right_w - 18,
                h: p_row_h,
                title: format!(
                    "PID {} (PPID {}) | {} | user: {}",
                    p.pid, p.ppid, p.comm, p.user
                ),
                stats: format!(
                    "{} | GPU {} | CPU {:.1}% | THR {}",
                    fmt_proc_host_tip(p, None, 0),
                    if p.gpu_mem_mib > 0 {
                        format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind)
                    } else {
                        "-".into()
                    },
                    p.cpu_pct,
                    p.threads
                ),
                cwd: p.cwd.clone(),
                cmdline: p.cmdline.clone(),
                card: None,
            });
            ry += p_row_h;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_storage_panel<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        rx: i32,
        split_y: i32,
        right_w: i32,
        split_h: i32,
        btn_left_x: i32,
        avail_title_px: i32,
        title_clr: u32,
        l: &LocalSnapshot,
        remote_offline: bool,
        ui: &mut UiState,
    ) {
        let cw = c.surf.char_w().max(1);
        let hdr_y = split_y + 47;
        let row_h = 28;
        let visible_rows = ((split_h - 62) / row_h).max(1) as usize;

        let q_lower = ui.search_query.trim().to_ascii_lowercase();
        let mounts: Vec<&StorageMount> = l
            .storage
            .iter()
            .filter(|m| {
                if q_lower.is_empty() {
                    true
                } else {
                    m.mount.to_ascii_lowercase().contains(&q_lower)
                        || m.source.to_ascii_lowercase().contains(&q_lower)
                        || m.fs_type.to_ascii_lowercase().contains(&q_lower)
                }
            })
            .collect();

        let max_scroll = mounts.len().saturating_sub(visible_rows);
        if ui.proc_scroll > max_scroll {
            ui.proc_scroll = max_scroll;
        }
        let range = fmt_scroll_range(ui.proc_scroll, visible_rows, mounts.len());

        let (title_slot, range_x) = if let Some(ref r) = range {
            let r_px = (r.chars().count() as i32) * cw + 6;
            if avail_title_px >= r_px + 40 {
                (avail_title_px - r_px, Some(btn_left_x - r_px))
            } else if avail_title_px >= r_px {
                (0, Some(btn_left_x - r_px))
            } else {
                (avail_title_px, None)
            }
        } else {
            (avail_title_px, None)
        };

        if title_slot >= cw {
            let title = if ui.search_active {
                format!("SEARCH: /{}|", ui.search_query)
            } else if !ui.search_query.is_empty() {
                format!("FILTER: /{}", ui.search_query)
            } else if !l.storage.is_empty() {
                let local_only: Vec<&StorageMount> = l
                    .storage
                    .iter()
                    .filter(|m| is_local_storage_mount(m))
                    .collect();
                let sum_iter: &[&StorageMount] = if !local_only.is_empty() {
                    &local_only
                } else {
                    &mounts
                };
                let sum_used: u64 = sum_iter.iter().map(|m| m.used_kib).sum();
                let sum_tot: u64 = sum_iter.iter().map(|m| m.total_kib).sum();
                let full = format!(
                    "STORAGE (DF)  {} vols | {} / {}",
                    l.storage.len(),
                    fmt_kib(sum_used),
                    fmt_kib(sum_tot)
                );
                let med = format!("STORAGE (DF) ({} vols)", l.storage.len());
                if (full.chars().count() as i32) * cw <= title_slot {
                    full
                } else if (med.chars().count() as i32) * cw <= title_slot {
                    med
                } else if 12 * cw <= title_slot {
                    "STORAGE (DF)".to_string()
                } else {
                    "STORAGE".to_string()
                }
            } else if 12 * cw <= title_slot {
                "STORAGE (DF)".to_string()
            } else {
                "STORAGE".to_string()
            };
            c.text_trunc(rx + 12, split_y + 21, &title, title_slot, title_clr, true);
        }
        if let (Some(ref r), Some(rx_pos)) = (range, range_x) {
            c.text(rx_pos, split_y + 21, r, MUTED);
        }

        // Columns matching Web UI `ncue-storage.png`: MOUNT | FS | USAGE | USED / TOTAL | FREE | DEVICE
        let inner_x = rx + 12;
        let inner_right = rx + right_w - 14;
        let avail_w = (inner_right - inner_x).max(200);
        let show_dev = avail_w >= 660;
        let show_fs = avail_w >= 520;

        let dev_w = if show_dev { (15 * cw).max(112) } else { 0 };
        let free_w = 7 * cw;
        let used_tot_w = if avail_w >= 580 { 16 * cw } else { 14 * cw };
        let pct_w = 6 * cw;
        let bar_w = if avail_w >= 680 {
            92
        } else if avail_w >= 520 {
            68
        } else {
            52
        };
        let fs_w = if show_fs { (8 * cw).max(62) } else { 0 };
        let col_gap = 8;

        let mut xr = inner_right;
        let dev_x = if show_dev {
            xr -= dev_w;
            let x = xr;
            xr -= col_gap;
            Some(x)
        } else {
            None
        };
        xr -= free_w;
        let free_x = xr;
        xr -= col_gap + used_tot_w;
        let used_tot_x = xr;
        xr -= col_gap + pct_w;
        let pct_x = xr;
        xr -= 6 + bar_w;
        let bar_x = xr;
        let fs_x = if show_fs {
            xr -= col_gap + fs_w;
            Some(xr)
        } else {
            None
        };
        let mount_w = (xr - col_gap - inner_x).max(48);

        c.text_trunc(inner_x, hdr_y, "MOUNT", mount_w, MUTED, true);
        if let Some(fx) = fs_x {
            c.text_trunc(fx, hdr_y, "FS", fs_w, MUTED, true);
        }
        c.text_trunc(bar_x, hdr_y, "USAGE", bar_w + 6 + pct_w, MUTED, true);
        c.text_trunc(used_tot_x, hdr_y, "USED / TOTAL", used_tot_w, MUTED, true);
        c.text_trunc(free_x, hdr_y, "FREE", free_w, MUTED, true);
        if let Some(dx) = dev_x {
            c.text_trunc(dx, hdr_y, "DEVICE", dev_w, MUTED, true);
        }
        c.hline(rx + 8, hdr_y + 7, right_w - 16, BORDER);

        if mounts.is_empty() {
            let msg = if remote_offline && l.storage.is_empty() {
                "Host is offline/probing - storage unavailable".to_string()
            } else if l.storage.is_empty() {
                "No storage mounts reported".to_string()
            } else {
                format!("No storage mounts match '/{}'", ui.search_query.trim())
            };
            c.text_trunc(rx + 14, hdr_y + 28, &msg, right_w - 28, MUTED, false);
            return;
        }

        c.scrollbar(
            rx + right_w - 8,
            hdr_y + 10,
            split_h - 62,
            ui.proc_scroll,
            visible_rows,
            mounts.len(),
        );

        let mut ry = hdr_y + 10;
        for (idx, m) in mounts
            .iter()
            .skip(ui.proc_scroll)
            .take(visible_rows)
            .enumerate()
        {
            let row_abs = ui.proc_scroll + idx;
            let hover_id = 0x5000_0000_u64 | (row_abs as u64);
            let is_hovered = ui.hovered_id == Some(hover_id);
            let row_bg = if is_hovered { HOVER_BG } else { PANEL };
            if is_hovered {
                c.fill(rx + 8, ry, right_w - 18, row_h, HOVER_BG);
            }
            c.hline(rx + 8, ry + row_h - 1, right_w - 18, ROW_DIV);

            let baseline_y = ry + 18;
            let pct = m.used_pct as f64;
            let pct_clr = storage_pct_color(pct);

            let used_s = fmt_kib(m.used_kib);
            let tot_s = fmt_kib(m.total_kib);
            let free_s = fmt_kib(m.avail_kib);
            let pct_s = format!("{pct:5.1}%");

            c.text_trunc(inner_x, baseline_y, &m.mount, mount_w, TEXT, true);
            if let Some(fx) = fs_x {
                let fs_disp = trunc_chars(&m.fs_type, ((fs_w - 10) / cw).max(3) as usize);
                let pill_w = ((fs_disp.chars().count() as i32) * cw + 10).min(fs_w);
                c.round_box(fx, ry + 5, pill_w, 18, FS_PILL_BG, FS_PILL_BORDER, row_bg);
                c.text_trunc(fx + 5, ry + 18, &fs_disp, pill_w - 8, FS_PILL_TEXT, false);
            }
            c.bordered_bar(bar_x, ry + 10, bar_w, 8, pct, pct_clr, row_bg);
            c.text_trunc(pct_x, baseline_y, &pct_s, pct_w, pct_clr, true);

            // Bold used + muted `/ total`
            let used_w = (used_s.len() as i32) * cw;
            c.text_bold(used_tot_x, baseline_y, &used_s, TEXT);
            let slash_tot = format!(" / {tot_s}");
            c.text_trunc(
                used_tot_x + used_w,
                baseline_y,
                &slash_tot,
                (used_tot_w - used_w).max(0),
                MUTED,
                false,
            );
            c.text_trunc(free_x, baseline_y, &free_s, free_w, MUTED, false);
            if let Some(dx) = dev_x {
                c.text_trunc(dx, baseline_y, &m.source, dev_w, MUTED, false);
            }

            let dev = if m.source.is_empty() {
                "-".to_string()
            } else {
                m.source.clone()
            };
            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: ry,
                w: right_w - 18,
                h: row_h,
                title: m.mount.clone(),
                stats: format!(
                    "Used {used_s} / Total {tot_s} (Free {free_s})  {pct:.1}%  [{}]",
                    m.fs_type
                ),
                cwd: dev.clone(),
                cmdline: format!("device={dev}  fs={}  mount={}", m.fs_type, m.mount),
                card: None,
            });

            ry += row_h;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_slurm_band<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        gap: i32,
        head_alias: &str,
        slurm: &SlurmClusterInfo,
        ui: &mut UiState,
    ) {
        let cw = c.surf.char_w().max(1);
        let left_w = ((w - gap) * 48) / 100;
        let right_w = w - gap - left_w;
        c.scroll_zones.push(ScrollZone {
            x,
            y,
            w: left_w,
            h,
            target: ScrollTarget::SlurmNodes,
        });
        c.scroll_zones.push(ScrollZone {
            x: x + left_w + gap,
            y,
            w: right_w,
            h,
            target: ScrollTarget::SlurmJobs,
        });

        // Left: SLURM NODES
        let row_h = 24;
        let max_nodes = ((h - 54) / row_h).max(1) as usize;
        let max_n_scroll = slurm.nodes.len().saturating_sub(max_nodes);
        if ui.slurm_node_scroll > max_n_scroll {
            ui.slurm_node_scroll = max_n_scroll;
        }
        let node_range = fmt_scroll_range(ui.slurm_node_scroll, max_nodes, slurm.nodes.len());
        let sum_lbl = format!(
            "CPU {}/{} | MEM {:.0}/{:.0}G | GPU {}/{}",
            slurm.alloc_cpus,
            slurm.total_cpus,
            slurm.alloc_mem_mib as f64 / 1024.0,
            slurm.total_mem_mib as f64 / 1024.0,
            slurm.used_gpus,
            slurm.total_gpus,
        );
        let node_right = compose_panel_right(left_w, cw, &sum_lbl, node_range.as_deref());
        c.panel(x, y, left_w, h, "SLURM NODES (click -> ProxyJump)", &node_right);
        let compact_slurm = left_w < 440;
        c.text_trunc(
            x + 12,
            y + 39,
            if compact_slurm {
                "NODE       PART    STATE   CPU    MEM       GPU"
            } else {
                "NODE          PART     STATE     CPU     MEM         GPU"
            },
            left_w - 24,
            MUTED,
            true,
        );
        c.hline(x + 8, y + 45, left_w - 16, BORDER);
        c.scrollbar(
            x + left_w - 8,
            y + 49,
            h - 54,
            ui.slurm_node_scroll,
            max_nodes,
            slurm.nodes.len(),
        );

        let mut ny = y + 49;
        for (idx, sn) in slurm
            .nodes
            .iter()
            .skip(ui.slurm_node_scroll)
            .take(max_nodes)
            .enumerate()
        {
            let hover_id = 0x3000_0000_u64 | (idx as u64);
            let is_hov = ui.hovered_id == Some(hover_id);
            let row_bg = if is_hov { HOVER_BG } else { PANEL };
            if is_hov {
                c.fill(x + 8, ny, left_w - 16, row_h, HOVER_BG);
            }
            c.hline(x + 8, ny + row_h - 1, left_w - 16, ROW_DIV);

            let st_clr = slurm_state_color(&sn.state);
            let cpu_pct = if sn.cpu_total > 0 {
                (sn.cpu_alloc as f64 / sn.cpu_total as f64) * 100.0
            } else {
                0.0
            };
            let cpu_s = format!("{:>2}/{:<3}", sn.cpu_alloc, sn.cpu_total);
            let mem_pct = if sn.mem_total_mib > 0 {
                (sn.mem_alloc_mib as f64 / sn.mem_total_mib as f64) * 100.0
            } else {
                0.0
            };
            let mem_s = format!(
                "{:.0}/{:.0}G",
                sn.mem_alloc_mib as f64 / 1024.0,
                sn.mem_total_mib as f64 / 1024.0
            );
            let by = ny + 16;

            // Node name + inline green `SSH` pill (matches `ncue-slurm.png`)
            let name_disp = trunc_chars(&sn.name, if compact_slurm { 7 } else { 8 });
            c.text_bold(x + 12, by, &name_disp, TEXT);
            if sn.ssh_ok && !compact_slurm {
                let sx = x + 12 + (name_disp.chars().count() as i32) * cw + 5;
                if sx + 32 < x + 118 {
                    c.round_box(sx, ny + 4, 30, 16, OK_BG, OK_BORDER, row_bg);
                    c.text_bold(sx + 4, ny + 15, "SSH", OK_TEXT);
                }
            }

            let mem_x = if compact_slurm {
                c.text(x + 92, by, &trunc_chars(&sn.partitions, 7), MUTED);
                c.text_bold(x + 152, by, &trunc_chars(&sn.state, 7), st_clr);
                c.text(x + 212, by, &cpu_s, pct_color(cpu_pct));
                x + 266
            } else {
                c.text(x + 124, by, &trunc_chars(&sn.partitions, 8), MUTED);
                c.text_bold(x + 196, by, &trunc_chars(&sn.state, 9), st_clr);
                c.text(x + 276, by, &cpu_s, pct_color(cpu_pct));
                x + 336
            };

            let gpu_x = (mem_x + 88).min(x + left_w - 48);
            let mem_max_px = (gpu_x - mem_x - 6).max(16);
            c.text_trunc(mem_x, by, &mem_s, mem_max_px, pct_color(mem_pct), false);

            let gpu_s = if sn.gpu_total > 0 {
                format!("{}/{}", sn.gpu_used, sn.gpu_total)
            } else {
                "-".to_string()
            };
            c.text_trunc(
                gpu_x,
                by,
                &gpu_s,
                (x + left_w - gpu_x - 12).max(16),
                if sn.gpu_used > 0 { GPU_TEXT } else { MUTED },
                true,
            );

            c.hits.push(HitRect {
                x: x + 8,
                y: ny,
                w: left_w - 16,
                h: row_h,
                action: HitAction::FocusJump(head_alias.to_string(), sn.name.clone()),
            });
            c.hovers.push(HoverZone {
                id: hover_id,
                x: x + 8,
                y: ny,
                w: left_w - 16,
                h: row_h,
                title: format!(
                    "Slurm Node: {}  |  part: {}  |  state: {}",
                    sn.name, sn.partitions, sn.state
                ),
                stats: format!(
                    "CPU {}/{} (load {:.2}) | MEM alloc {:.1}G / {:.1}G (free {:.1}G) | GRES {}",
                    sn.cpu_alloc,
                    sn.cpu_total,
                    sn.cpu_load,
                    sn.mem_alloc_mib as f64 / 1024.0,
                    sn.mem_total_mib as f64 / 1024.0,
                    sn.mem_free_mib as f64 / 1024.0,
                    if sn.gres.is_empty() { "-" } else { &sn.gres }
                ),
                cwd: if sn.ssh_ok {
                    format!("ssh -J {head_alias} {} (ready)", sn.name)
                } else {
                    format!("ssh -J {head_alias} {} (click to test)", sn.name)
                },
                cmdline: "Click row to open full local-style dashboard for this compute node"
                    .to_string(),
                card: None,
            });
            ny += row_h;
        }

        // Right: SLURM JOBS
        let rx = x + left_w + gap;
        let j_row_h = 22;
        let max_jobs = ((h - 54) / j_row_h).max(1) as usize;
        let max_j_scroll = slurm.jobs.len().saturating_sub(max_jobs);
        if ui.slurm_job_scroll > max_j_scroll {
            ui.slurm_job_scroll = max_j_scroll;
        }
        let job_range = fmt_scroll_range(ui.slurm_job_scroll, max_jobs, slurm.jobs.len());
        let job_title = format!(
            "SLURM JOBS ({} RUN / {} PEND)",
            slurm.running_jobs, slurm.pending_jobs
        );
        let avail_lbl = format!(
            "avail CPU {} | MEM {:.0}G | GPU {}",
            slurm.avail_cpus,
            slurm.avail_mem_mib as f64 / 1024.0,
            slurm.avail_gpus
        );
        let job_right = compose_panel_right(right_w, cw, &avail_lbl, job_range.as_deref());
        c.panel(rx, y, right_w, h, &job_title, &job_right);
        c.text_trunc(
            rx + 12,
            y + 39,
            "JOBID   USER     PART   ST  TIME      CPU  MEM   G NODE     NAME",
            right_w - 24,
            MUTED,
            true,
        );
        c.hline(rx + 8, y + 45, right_w - 16, BORDER);

        if slurm.jobs.is_empty() {
            c.text_trunc(
                rx + 14,
                y + 68,
                "(no active or pending Slurm jobs)",
                right_w - 28,
                MUTED,
                false,
            );
            return;
        }

        c.scrollbar(
            rx + right_w - 8,
            y + 49,
            h - 54,
            ui.slurm_job_scroll,
            max_jobs,
            slurm.jobs.len(),
        );
        let mut jy = y + 49;
        for (idx, job) in slurm
            .jobs
            .iter()
            .skip(ui.slurm_job_scroll)
            .take(max_jobs)
            .enumerate()
        {
            let hover_id = 0x4000_0000_u64 | (idx as u64);
            let is_hov = ui.hovered_id == Some(hover_id);
            if is_hov {
                c.fill(rx + 8, jy, right_w - 16, j_row_h, HOVER_BG);
            }
            c.hline(rx + 8, jy + j_row_h - 1, right_w - 16, ROW_DIV);

            let where_s = if job.state == "PD" {
                format!("({})", job.reason)
            } else {
                job.nodelist.clone()
            };
            let gpu_s = if job.gpus > 0 {
                format!("{}", job.gpus)
            } else {
                "-".to_string()
            };
            let line = format!(
                "{:<7} {:<8} {:<6} {:<2} {:>8} {:>4} {:>5} {:>2} {:<8} {}",
                trunc_chars(&job.job_id, 7),
                trunc_chars(&job.user, 8),
                trunc_chars(&job.partition, 6),
                trunc_chars(&job.state, 2),
                trunc_chars(&job.elapsed, 8),
                job.cpus,
                trunc_chars(&job.mem, 5),
                gpu_s,
                trunc_chars(&where_s, 8),
                job.name
            );
            let jclr = if job.state == "PD" {
                WARN_TEXT
            } else if job.gpus > 0 {
                GPU_TEXT
            } else {
                TEXT
            };
            c.text_trunc(rx + 12, jy + 15, &line, right_w - 24, jclr, false);

            if job.state != "PD" {
                if let Some(target_node) = first_slurm_node(&job.nodelist) {
                    c.hits.push(HitRect {
                        x: rx + 8,
                        y: jy,
                        w: right_w - 16,
                        h: j_row_h,
                        action: HitAction::FocusJump(head_alias.to_string(), target_node),
                    });
                }
            }
            c.hovers.push(HoverZone {
                id: hover_id,
                x: rx + 8,
                y: jy,
                w: right_w - 16,
                h: j_row_h,
                title: format!(
                    "Job {} : {} | user: {} | state: {}",
                    job.job_id, job.name, job.user, job.state
                ),
                stats: format!(
                    "PART {} | CPU {} | MEM {} | GPU {} | TIME {} / {} | NODE {}",
                    job.partition,
                    job.cpus,
                    job.mem,
                    gpu_s,
                    job.elapsed,
                    job.time_limit,
                    where_s
                ),
                cwd: job.work_dir.clone(),
                cmdline: if job.state == "PD" {
                    format!("Pending reason: {}", job.reason)
                } else {
                    format!("Click row to inspect node {} via ProxyJump", job.nodelist)
                },
                card: None,
            });
            jy += j_row_h;
        }
    }

    pub fn render_ssh_view<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        snap: &DashboardSnapshot,
        ui: &mut UiState,
    ) {
        let w = c.w;
        let h = c.h;
        let cw = c.surf.char_w().max(1);
        let pad = 14;
        let y = 95;
        let vh = (h - y - pad).max(200);
        let vw = w - pad * 2;

        c.scroll_zones.push(ScrollZone {
            x: pad,
            y,
            w: vw,
            h: vh,
            target: ScrollTarget::SshNodes,
        });

        let row_h = 30;
        let visible = ((vh - 64) / row_h).max(1) as usize;
        let total_rows = 1 + snap.nodes.len();
        let max_scroll = total_rows.saturating_sub(visible);
        if ui.node_scroll > max_scroll {
            ui.node_scroll = max_scroll;
        }
        let ssh_range = fmt_scroll_range(ui.node_scroll, visible, total_rows);
        let cnt_lbl = format!(
            "{} hosts | hover for hardware spec, click to inspect",
            snap.nodes.len()
        );
        let ssh_right = compose_panel_right(vw, cw, &cnt_lbl, ssh_range.as_deref());
        c.panel(
            pad,
            y,
            vw,
            vh,
            "CLUSTER OVERVIEW (LOCAL + SSH)",
            &ssh_right,
        );
        c.text_trunc(
            pad + 12,
            y + 42,
            "NODE              STATUS    RTT    CPU%   HOST MEM          GPU SUMMARY             TOP MEMORY COMMAND",
            vw - 24,
            MUTED,
            true,
        );
        c.hline(pad + 8, y + 49, vw - 16, BORDER);
        c.scrollbar(
            pad + vw - 8,
            y + 54,
            vh - 64,
            ui.node_scroll,
            visible,
            total_rows,
        );

        let mut ny = y + 54;
        if ui.node_scroll == 0 {
            let is_sel = ui.host_focus.is_local();
            let is_hov = c.is_hovered(pad + 8, ny, vw - 20, row_h - 2);
            let row_bg = if is_sel {
                ACCENT_BG
            } else if is_hov {
                HOVER_BG
            } else {
                PANEL2
            };
            c.round_box(
                pad + 8,
                ny,
                vw - 20,
                row_h - 2,
                row_bg,
                if is_sel || is_hov { ACCENT } else { BORDER },
                PANEL,
            );
            c.dot(pad + 16, ny + 10, 8, OK, row_bg);
            let gpu_sum = if snap.gpus.is_empty() {
                "-".to_string()
            } else {
                let u: u64 = snap.gpus.iter().map(|g| g.mem_used_mib).sum();
                let t: u64 = snap.gpus.iter().map(|g| g.mem_total_mib).sum();
                format!("{}x {}/{}", snap.gpus.len(), fmt_mib(u), fmt_mib(t))
            };
            let top_cmd = snap
                .local
                .command_groups
                .first()
                .map(|g| {
                    format!(
                        "{} H:{} G:{}",
                        g.name,
                        fmt_kib(g.host_mem_kib()),
                        if g.gpu_mem_mib > 0 {
                            fmt_mib(g.gpu_mem_mib)
                        } else {
                            "-".into()
                        }
                    )
                })
                .unwrap_or_else(|| "-".into());
            let mem = format!(
                "{}/{}",
                fmt_kib(snap.local.mem.used_kib),
                fmt_kib(snap.local.mem.total_kib)
            );
            let line = format!(
                "{:<16} {:<8} {:>5}  {:>5.1}%  {:<16}  {:<22}  {}",
                trunc_chars(&format!("{} [LOCAL]", snap.local.hostname), 16),
                "online",
                "0ms",
                snap.local.cpu_total_pct,
                trunc_chars(&mem, 16),
                trunc_chars(&gpu_sum, 22),
                top_cmd
            );
            c.text_trunc(pad + 30, ny + 19, &line, vw - 48, TEXT, true);
            c.hits.push(HitRect {
                x: pad + 8,
                y: ny,
                w: vw - 20,
                h: row_h - 2,
                action: HitAction::FocusLocal,
            });
            c.hovers.push(HoverZone {
                id: 0x0700_0000,
                x: pad + 8,
                y: ny,
                w: vw - 20,
                h: row_h - 2,
                title: String::new(),
                stats: String::new(),
                cwd: String::new(),
                cmdline: String::new(),
                card: Some(build_local_node_card(&snap.local, &snap.gpus)),
            });
            ny += row_h;
        }

        let skip_nodes = ui.node_scroll.saturating_sub(1);
        let take_nodes = if ui.node_scroll == 0 {
            visible.saturating_sub(1)
        } else {
            visible
        };

        for (idx, n) in snap.nodes.iter().skip(skip_nodes).take(take_nodes).enumerate() {
            let is_sel = ui.active_remote() == Some(n.alias.as_str());
            let is_hov = c.is_hovered(pad + 8, ny, vw - 110, row_h - 2);
            let row_bg = if is_sel {
                ACCENT_BG
            } else if is_hov {
                HOVER_BG
            } else {
                PANEL
            };
            if is_sel || is_hov {
                c.round_box(pad + 8, ny, vw - 20, row_h - 2, row_bg, ACCENT, PANEL);
            } else {
                c.hline(pad + 8, ny + row_h - 1, vw - 20, ROW_DIV);
            }
            c.dot(pad + 16, ny + 10, 8, status_color(&n.status), row_bg);

            let rtt = if n.latency_ms > 0 {
                format!("{}ms", n.latency_ms)
            } else {
                "-".to_string()
            };
            let mem = if n.mem_total_kib > 0 {
                format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
            } else {
                "-".to_string()
            };
            let gpu_sum = if n.gpus.is_empty() {
                "-".to_string()
            } else {
                let u: u64 = n.gpus.iter().map(|g| g.mem_used_mib).sum();
                let t: u64 = n.gpus.iter().map(|g| g.mem_total_mib).sum();
                format!("{}x {}/{}", n.gpus.len(), fmt_mib(u), fmt_mib(t))
            };
            let top_cmd = n
                .command_groups
                .first()
                .map(|g| {
                    format!(
                        "{} (x{}) H:{} | G:{}",
                        g.name,
                        g.count,
                        fmt_kib(g.host_mem_kib()),
                        if g.gpu_mem_mib > 0 {
                            format!("{} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind)
                        } else {
                            "-".into()
                        }
                    )
                })
                .or_else(|| n.error.clone())
                .unwrap_or_else(|| "-".into());

            let alias_lbl = if n.active_sessions > 0 {
                format!("{} [x{}]", n.alias, n.active_sessions)
            } else {
                n.alias.clone()
            };
            let line = format!(
                "{:<16} {:<8} {:>5}  {:>5.1}%  {:<16}  {:<22}  {}",
                trunc_chars(&alias_lbl, 16),
                trunc_chars(&n.status, 8),
                rtt,
                n.cpu_pct,
                trunc_chars(&mem, 16),
                trunc_chars(&gpu_sum, 22),
                top_cmd
            );
            c.text_trunc(pad + 30, ny + 19, &line, vw - 134, TEXT, false);

            c.button_on(
                pad + vw - 94,
                ny + 4,
                76,
                20,
                "Re-Probe",
                false,
                false,
                row_bg,
                HitAction::ProbeOne(n.alias.clone()),
            );

            c.hits.push(HitRect {
                x: pad + 8,
                y: ny,
                w: vw - 110,
                h: row_h - 2,
                action: HitAction::FocusRemote(n.alias.clone()),
            });
            c.hovers.push(HoverZone {
                id: 0x0700_0001_u64 + ((skip_nodes + idx) as u64),
                x: pad + 8,
                y: ny,
                w: vw - 110,
                h: row_h - 2,
                title: String::new(),
                stats: String::new(),
                cwd: String::new(),
                cmdline: String::new(),
                card: Some(build_remote_node_card(n)),
            });
            ny += row_h;
        }
    }

    pub fn draw_help_overlay<D: DrawSurface>(c: &mut Canvas<'_, D>) {
        let w = c.w;
        let h = c.h;
        let bw = 540.min((w - 40).max(120));
        let bh = 328.min((h - 40).max(120));
        let bx = ((w - bw) / 2).max(0);
        let by = ((h - bh) / 2).max(0);
        c.round_box(bx, by, bw, bh, MODAL_BG, ACCENT, BG);
        c.text_trunc(
            bx + 16,
            by + 26,
            "ncue Keyboard & Mouse Shortcuts",
            (bw - 96).max(32),
            ACCENT,
            true,
        );
        c.button(
            bx + bw - 68,
            by + 8,
            56,
            22,
            "CLOSE",
            false,
            HitAction::ToggleHelp,
        );
        c.hline(bx + 12, by + 36, bw - 24, BORDER);
        let lines = [
            "/           Inline search (PID / comm / cmdline / mount)",
            "1 / 2       Switch between LOCAL dashboard and SSH overview",
            "m / c / g / p  Sort by MEM / CPU / GPU / PID",
            "t / e       Toggle TREE vs FLAT / Expand or Collapse all",
            "d           Storage (df) tab",
            "s           Discover & re-probe all SSH nodes",
            "Space       Pause / Resume live sampling",
            "w           Open pure Rust HTTP/SSE web dashboard",
            "Backspace   Clear filter/search or return from ProxyJump",
            "Up/Dn/Wheel Scroll hovered panel (Groups / Slurm / Tree / Disk)",
            "? / h       Toggle this shortcut guide",
            "Esc / q     Close help/search, or quit ncue window",
            "Click       GPU | command = filter | Slurm node = ProxyJump",
        ];
        let mut ly = by + 58;
        for line in lines {
            if ly > by + bh - 14 {
                break;
            }
            c.text_trunc(bx + 16, ly, line, bw - 32, TEXT, false);
            ly += 20;
        }
        c.hits.push(HitRect {
            x: 0,
            y: 0,
            w,
            h,
            action: HitAction::ToggleHelp,
        });
    }

    fn draw_node_spec_card<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        card: &NodeSpecCard,
        mx: i32,
        my: i32,
    ) {
        let win_w = c.w;
        let win_h = c.h;
        let cw = c.surf.char_w().max(1);
        let tip_w = 540.min((win_w - 28).max(240));
        let inner_w = tip_w - 24;

        let chip_cols = if tip_w >= 460 { 4 } else { 2 };
        let chip_rows = if card.gpu_chips.is_empty() {
            0
        } else {
            card.gpu_chips.len().div_ceil(chip_cols)
        };

        let header_h = 46;
        let bar_block_h = 34;
        let bars_h = (card.bars.len() as i32) * bar_block_h;
        let chips_h = if chip_rows > 0 {
            (chip_rows as i32) * 28 + 6
        } else {
            0
        };
        let footer_h = if card.footer.is_empty() {
            0
        } else {
            8 + (card.footer.len() as i32) * 17
        };
        let tip_h = (header_h + bars_h + chips_h + footer_h + 12).min((win_h - 24).max(80));

        let mut tx = mx + 16;
        if tx + tip_w > win_w - 12 {
            tx = (mx - tip_w - 16).max(12);
        }
        let mut ty = my + 18;
        if ty + tip_h > win_h - 12 {
            ty = (my - tip_h - 14).max(48);
        }
        if ty + tip_h > win_h - 8 {
            ty = (win_h - tip_h - 8).max(8);
        }

        c.fill(tx + 4, ty + 4, tip_w, tip_h, SHADOW);
        c.round_box(tx, ty, tip_w, tip_h, MODAL_BG, ACCENT, BG);

        // Header strip with status dot, alias/hostname, and right status badge
        let badge_w = ((card.badge.chars().count() as i32) * cw + 14).min(inner_w / 2);
        let badge_x = tx + tip_w - 12 - badge_w;
        c.fill(tx + 12, ty + 13, 8, 8, card.badge_color);
        c.text_trunc(
            tx + 26,
            ty + 21,
            &card.header,
            (badge_x - (tx + 32)).max(24),
            TEXT,
            true,
        );
        c.fill(badge_x, ty + 8, badge_w, 18, PANEL2);
        c.stroke(badge_x, ty + 8, badge_w, 18, card.badge_color);
        c.text_trunc(
            badge_x + 6,
            ty + 20,
            &card.badge,
            (badge_w - 12).max(12),
            card.badge_color,
            true,
        );
        c.text_trunc(tx + 12, ty + 37, &card.meta, inner_w, MUTED, false);
        c.hline(tx + 10, ty + 44, tip_w - 20, BORDER);

        let mut y = ty + 52;
        let max_y = ty + tip_h - 8;

        // Visual hardware spec bars (CPU / RAM / SWAP / GPU)
        for b in &card.bars {
            if y + bar_block_h > max_y + 4 {
                break;
            }
            let tag_w = 42;
            c.text_bold(tx + 12, y + 12, &b.tag, b.tag_color);

            let val_w = ((b.value.chars().count() as i32) * cw + 6).min(inner_w * 52 / 100);
            let val_x = tx + tip_w - 12 - val_w;
            let spec_x = tx + 12 + tag_w;
            let spec_w = (val_x - spec_x - 8).max(20);
            c.text_trunc(spec_x, y + 12, &b.spec, spec_w, TEXT, false);
            c.text_trunc(val_x, y + 12, &b.value, val_w, MUTED, false);

            // Visual bar track + primary (+ optional secondary cached) fill
            let bar_x = tx + 12;
            let bar_y = y + 18;
            let bar_w = inner_w;
            let bar_h = 8;
            c.fill(bar_x, bar_y, bar_w, bar_h, TRACK);
            let p1 = b.pct.clamp(0.0, 100.0);
            let w1 = (((bar_w as f64) * p1) / 100.0) as i32;
            if w1 > 0 {
                c.fill(bar_x, bar_y, w1, bar_h, b.color);
            }
            if b.secondary_pct > 0.0 && b.secondary_color != 0 {
                let p2 = b.secondary_pct.clamp(0.0, 100.0 - p1);
                let w2 = (((bar_w as f64) * p2) / 100.0) as i32;
                if w2 > 0 {
                    c.fill(bar_x + w1, bar_y, w2.min(bar_w - w1), bar_h, b.secondary_color);
                }
            }
            c.stroke(bar_x, bar_y, bar_w, bar_h, BORDER);
            y += bar_block_h;
        }

        // Compact visual multi-GPU grid (for 5..8 GPUs)
        if !card.gpu_chips.is_empty() && y + 26 <= max_y {
            let gap = 6;
            let cell_w = ((inner_w - gap * (chip_cols as i32 - 1)) / chip_cols as i32).max(40);
            for (idx, chip) in card.gpu_chips.iter().enumerate() {
                let col = (idx % chip_cols) as i32;
                let row = (idx / chip_cols) as i32;
                let cx = tx + 12 + col * (cell_w + gap);
                let cy = y + row * 28;
                if cy + 24 > max_y {
                    break;
                }
                c.fill(cx, cy, cell_w, 23, PANEL2);
                c.stroke(cx, cy, cell_w, 23, BORDER);
                c.text_trunc(cx + 5, cy + 13, &chip.label, cell_w - 10, TEXT, false);
                c.bar(cx + 4, cy + 17, cell_w - 8, 4, chip.vram_pct, chip.bar_color);
            }
            y += (chip_rows as i32) * 28 + 4;
        }

        // Footer summary lines (Slurm / Storage / Errors / Hints)
        if !card.footer.is_empty() && y + 16 <= max_y {
            c.hline(tx + 10, y, tip_w - 20, BORDER_SUBTLE);
            y += 15;
            for (line, clr) in &card.footer {
                if y > max_y {
                    break;
                }
                c.text_trunc(tx + 12, y, line, inner_w, *clr, false);
                y += 17;
            }
        }
    }

    pub fn draw_tooltip<D: DrawSurface>(
        c: &mut Canvas<'_, D>,
        z: &HoverZone,
        mx: i32,
        my: i32,
    ) {
        if let Some(ref card) = z.card {
            draw_node_spec_card(c, card, mx, my);
            return;
        }
        let win_w = c.w;
        let win_h = c.h;
        let cw = c.surf.char_w().max(1);
        let tip_w = 560.min((win_w - 28).max(160));
        let max_chars = ((tip_w - 24) / cw).max(24) as usize;
        let cwd_str = if z.cwd.is_empty() {
            "cwd: (permission denied or unavailable)".to_string()
        } else {
            format!("cwd: {}", z.cwd)
        };
        let cwd_lines = wrap_chars(&cwd_str, max_chars, 2);
        let cmd_lines = wrap_chars(&format!("cmd: {}", z.cmdline), max_chars, 4);

        let line_h = 16;
        let total_lines = 2 + cwd_lines.len() + cmd_lines.len();
        let tip_h = (total_lines as i32) * line_h + 20;

        let mut tx = mx + 16;
        if tx + tip_w > win_w - 12 {
            tx = (mx - tip_w - 16).max(12);
        }
        let mut ty = my + 18;
        if ty + tip_h > win_h - 12 {
            ty = (my - tip_h - 14).max(48);
        }

        c.fill(tx + 4, ty + 4, tip_w, tip_h, SHADOW);
        c.round_box(tx, ty, tip_w, tip_h, MODAL_BG, ACCENT, BG);

        let mut y = ty + 20;
        c.text_trunc(tx + 10, y, &z.title, tip_w - 20, TEXT, true);
        y += line_h;
        c.text_trunc(tx + 10, y, &z.stats, tip_w - 20, ACCENT, false);
        y += line_h + 2;
        for l in &cwd_lines {
            c.text(tx + 10, y, l, OK_TEXT);
            y += line_h;
        }
        for l in &cmd_lines {
            c.text(tx + 10, y, l, MUTED);
            y += line_h;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::common::{
        draw_tooltip, fmt_kib, fmt_scroll_range, render_frame, reset_host_view_state, Canvas,
        DrawSurface, HitAction, HostFocus, HoverZone, NavKey, ProcMode, ScrollTarget, UiState,
        ViewTab,
    };
    use crate::gpu::{GpuInfo, GpuProcess};
    use crate::procfs::{CommandGroup, LocalSnapshot, MemInfo, ProcessInfo, StorageMount};
    use crate::ssh::{
        RemoteNodeSnapshot, SlurmClusterInfo, SlurmJobInfo, SlurmNodeInfo, SshManager,
    };
    use crate::DashboardSnapshot;

    struct MockSurface {
        texts: Vec<(i32, i32, String, u32)>,
        rects: Vec<(i32, i32, i32, i32, u32)>,
        is_win: bool,
        cw: i32,
    }

    impl MockSurface {
        fn new(is_win: bool) -> Self {
            Self {
                texts: Vec::new(),
                rects: Vec::new(),
                is_win,
                cw: 8,
            }
        }

        fn has_text(&self, needle: &str) -> bool {
            self.texts.iter().any(|(_, _, s, _)| s.contains(needle))
        }
    }

    impl DrawSurface for MockSurface {
        fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
            self.rects.push((x, y, w, h, rgb));
        }

        fn stroke(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
            self.rects.push((x, y, w, h, rgb));
        }

        fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32) {
            self.rects.push((x, y, w, 1, rgb));
        }

        fn text(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            self.texts.push((x, y, s.to_string(), rgb));
        }

        fn text_big(&mut self, x: i32, y: i32, s: &str, rgb: u32) {
            self.texts.push((x, y, s.to_string(), rgb));
        }

        fn char_w(&self) -> i32 {
            self.cw
        }

        fn is_windows(&self) -> bool {
            self.is_win
        }
    }

    fn test_ssh_manager() -> Arc<SshManager> {
        Arc::new(SshManager::new(
            Some(PathBuf::from("/nonexistent/ncue_unit_test_ssh_config")),
            Vec::new(),
        ))
    }

    fn stress_snapshot() -> DashboardSnapshot {
        let gpus = vec![
            GpuInfo {
                index: 0,
                name: "NVIDIA RTX 4090".to_string(),
                util_pct: 74,
                mem_util_pct: 62,
                mem_used_mib: 15100,
                mem_total_mib: 24576,
                temp_c: 68,
                power_w: 310.0,
                power_limit_w: 450.0,
                fan_pct: Some(55),
                processes: vec![GpuProcess {
                    pid: 1001,
                    user: "alice".to_string(),
                    comm: "python3".to_string(),
                    kind: "C".to_string(),
                    mem_mib: 14800,
                }],
            },
            GpuInfo {
                index: 1,
                name: "NVIDIA RTX 4090".to_string(),
                util_pct: 12,
                mem_util_pct: 10,
                mem_used_mib: 2400,
                mem_total_mib: 24576,
                temp_c: 44,
                power_w: 65.0,
                power_limit_w: 450.0,
                fan_pct: Some(30),
                processes: vec![],
            },
        ];

        let mut processes = Vec::new();
        for i in 0..40u32 {
            let pid = 1000 + i;
            processes.push(ProcessInfo {
                pid,
                ppid: if i % 4 == 0 { 1 } else { 1000 + (i / 4) * 4 },
                user: "alice".to_string(),
                comm: format!("worker-{}", i % 15),
                cmdline: format!("/usr/bin/worker-{} --batch-size 128 --rank {}", i % 15, i),
                cwd: if i == 0 {
                    String::new()
                } else {
                    format!("/srv/project/run-{i}")
                },
                state: 'R',
                threads: 4,
                rss_kib: (512 + i as u64 * 64) * 1024,
                pss_kib: None,
                swap_kib: 0,
                mem_pct: 2.5,
                cpu_pct: 12.5,
                gpu_mem_mib: if i < 2 { 4096 } else { 0 },
                gpu_kind: if i < 2 { "C".to_string() } else { String::new() },
                gpu_devs: if i < 2 { "G0".to_string() } else { String::new() },
            });
        }

        let mut command_groups = Vec::new();
        for i in 0..20u32 {
            command_groups.push(CommandGroup {
                name: format!("command-group-long-{i:02}"),
                count: 2 + (i % 5),
                rss_kib: (2048 - i as u64 * 48) * 1024,
                pss_kib: None,
                swap_kib: 0,
                mem_pct: 4.0,
                cpu_pct: 18.0,
                gpu_mem_mib: if i < 3 { 2048 } else { 0 },
                gpu_kind: if i < 3 { "C".to_string() } else { String::new() },
                gpu_devs: if i < 3 { "G0".to_string() } else { String::new() },
                top_pid: 1000 + i,
                sample_cmd: format!("/opt/bin/command-group-long-{i:02} --serve"),
                sample_cwd: "/srv/work".to_string(),
            });
        }

        let slurm_nodes: Vec<SlurmNodeInfo> = (0..12u32)
            .map(|i| SlurmNodeInfo {
                name: format!("gpu-node-{i:02}"),
                partitions: "gpu-a100".to_string(),
                state: if i % 3 == 0 {
                    "MIXED".to_string()
                } else {
                    "IDLE".to_string()
                },
                cpu_alloc: 32,
                cpu_total: 64,
                cpu_load: 18.4,
                mem_alloc_mib: 128 * 1024,
                mem_total_mib: 512 * 1024,
                mem_free_mib: 384 * 1024,
                gpu_used: 2,
                gpu_total: 8,
                gres: "gpu:a100:8".to_string(),
                ssh_ok: true,
            })
            .collect();

        let slurm_jobs: Vec<SlurmJobInfo> = (0..15u32)
            .map(|i| SlurmJobInfo {
                job_id: format!("{}", 50000 + i),
                name: format!("train-llm-stage-{i}"),
                user: "researcher".to_string(),
                partition: "gpu-a100".to_string(),
                state: if i < 10 { "R".to_string() } else { "PD".to_string() },
                elapsed: "02:14:09".to_string(),
                time_limit: "24:00:00".to_string(),
                cpus: 16,
                mem: "128G".to_string(),
                gpus: 4,
                nodelist: format!("gpu-node-{:02}", i % 12),
                reason: "Resources".to_string(),
                work_dir: "/scratch/train".to_string(),
            })
            .collect();

        let slurm = SlurmClusterInfo {
            nodes: slurm_nodes,
            jobs: slurm_jobs,
            total_cpus: 768,
            alloc_cpus: 384,
            avail_cpus: 384,
            total_mem_mib: 6 * 1024 * 1024,
            alloc_mem_mib: 1536 * 1024,
            avail_mem_mib: 4608 * 1024,
            total_gpus: 96,
            used_gpus: 24,
            avail_gpus: 72,
            running_jobs: 10,
            pending_jobs: 5,
        };

        let mut nodes = vec![RemoteNodeSnapshot {
            alias: "super-long-cluster-head-node/compute-gpu-node-042".to_string(),
            target: "compute-gpu-node-042".to_string(),
            jump_host: Some("super-long-cluster-head-node".to_string()),
            user: Some("alice".to_string()),
            source: "config".to_string(),
            active_sessions: 2,
            status: "online".to_string(),
            latency_ms: 14,
            hostname: "compute-gpu-node-042.cluster.internal".to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            kernel: "6.8.0-generic".to_string(),
            cpu_model: "AMD EPYC 7543".to_string(),
            uptime_sec: 123456,
            load_1: 4.2,
            load_5: 3.9,
            load_15: 3.1,
            cpu_pct: 52.3,
            cpu_count: 96,
            mem_used_kib: 120 * 1024 * 1024,
            mem_total_kib: 512 * 1024 * 1024,
            mem_available_kib: 392 * 1024 * 1024,
            mem_cached_kib: 40 * 1024 * 1024,
            swap_used_kib: 0,
            swap_total_kib: 16 * 1024 * 1024,
            proc_total: 40,
            proc_running: 4,
            gpus: gpus.clone(),
            slurm: Some(slurm),
            command_groups: command_groups.clone(),
            processes: processes.clone(),
            top_procs: Vec::new(),
            storage: Vec::new(),
            error: None,
            updated_ms: 1_700_000_000_000,
        }];

        for i in 0..24u32 {
            nodes.push(RemoteNodeSnapshot {
                alias: format!("ssh-worker-{i:02}"),
                target: format!("10.0.0.{}", 10 + i),
                jump_host: None,
                user: Some("ops".to_string()),
                source: "config".to_string(),
                active_sessions: 0,
                status: if i % 2 == 0 { "online" } else { "idle" }.to_string(),
                latency_ms: 8,
                hostname: format!("ssh-worker-{i:02}"),
                os: "linux".to_string(),
                arch: "x86_64".to_string(),
                kernel: "6.8.0".to_string(),
                cpu_model: "Intel Xeon Gold 6330".to_string(),
                uptime_sec: 9999,
                load_1: 1.0,
                load_5: 1.0,
                load_15: 1.0,
                cpu_pct: 15.0,
                cpu_count: 16,
                mem_used_kib: 8 * 1024 * 1024,
                mem_total_kib: 64 * 1024 * 1024,
                mem_available_kib: 56 * 1024 * 1024,
                mem_cached_kib: 4 * 1024 * 1024,
                swap_used_kib: 0,
                swap_total_kib: 0,
                proc_total: 10,
                proc_running: 1,
                gpus: Vec::new(),
                slurm: None,
                command_groups: Vec::new(),
                processes: Vec::new(),
                top_procs: Vec::new(),
                storage: Vec::new(),
                error: None,
                updated_ms: 1_700_000_000_000,
            });
        }

        DashboardSnapshot {
            timestamp_ms: 1_700_000_000_000,
            interval_ms: 1000,
            self_rss_kib: 4096,
            local: LocalSnapshot {
                hostname: "workstation-96c".to_string(),
                kernel: "6.8.0-linux".to_string(),
                cpu_model: "AMD Ryzen Threadripper PRO 5995WX".to_string(),
                uptime_sec: 86400 + 3660,
                load_1: 6.4,
                load_5: 5.2,
                load_15: 4.1,
                cpu_total_pct: 48.5,
                cpu_cores_pct: (0..96).map(|i| ((i * 7) % 100) as f64).collect(),
                mem: MemInfo {
                    total_kib: 256 * 1024 * 1024,
                    used_kib: 96 * 1024 * 1024,
                    available_kib: 160 * 1024 * 1024,
                    cached_kib: 32 * 1024 * 1024,
                    buffers_kib: 4 * 1024 * 1024,
                    swap_total_kib: 16 * 1024 * 1024,
                    swap_used_kib: 512 * 1024,
                },
                proc_total: 40,
                proc_running: 4,
                command_groups,
                processes,
                storage: Vec::new(),
            },
            gpus,
            nodes,
        }
    }

    fn assert_hits_in_bounds(hits: &[super::common::HitRect], w: i32, h: i32) {
        assert!(!hits.is_empty(), "expected non-empty hit rects");
        for hr in hits {
            assert!(
                hr.w > 0
                    && hr.h > 0
                    && hr.x >= 0
                    && hr.y >= 0
                    && hr.x + hr.w <= w
                    && hr.y + hr.h <= h,
                "out-of-bounds hit rect ({}, {}, {}, {}) in {}x{} for {:?}",
                hr.x,
                hr.y,
                hr.w,
                hr.h,
                w,
                h,
                hr.action
            );
        }
    }

    #[test]
    fn clicking_a_gpu_cell_filters_the_tree_to_that_gpu() {
        let mut snap = stress_snapshot();
        let proto = snap.gpus[1].clone();
        snap.gpus = (0..8u32)
            .map(|index| GpuInfo {
                index,
                processes: vec![],
                ..proto.clone()
            })
            .collect();
        for (i, p) in snap.local.processes.iter_mut().enumerate() {
            p.ppid = 1;
            p.gpu_devs = if i == 7 { "G5".to_string() } else { String::new() };
        }
        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);

        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 1440, 900, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        let cell = canvas
            .hits
            .iter()
            .find(|h| h.action == HitAction::SelectGpu(5))
            .cloned()
            .expect("every GPU cell is clickable");
        let (cx, cy) = (cell.x + cell.w / 2, cell.y + cell.h / 2);
        let hits = canvas.hits.clone();
        ui.apply_click(cx, cy, &hits, &ssh);
        assert_eq!(ui.gpu_filter, Some(5));

        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 1440, 900, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        assert!(canvas.hits.iter().any(|h| h.action == HitAction::ClearFilter));
        assert!(surf.has_text("TREE [GPU5 ONLY]") || surf.has_text("GPU5"));
        assert!(surf.has_text("1007"));
        assert!(!surf.has_text("1008"));

        ui.apply_click(cx, cy, &hits, &ssh);
        assert_eq!(ui.gpu_filter, None, "second click releases the filter");
    }

    #[test]
    fn help_modal_clears_background_hits_and_blocks_click_and_wheel() {
        let snap = stress_snapshot();
        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);
        ui.show_help = true;
        ui.proc_scroll = 5;
        ui.group_scroll = 3;

        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 760, 480, 100, 100);
        render_frame(&mut canvas, &snap, &mut ui);

        assert_eq!(canvas.hits.len(), 2, "only CLOSE button + backdrop hit allowed");
        assert!(
            canvas.hits.iter().all(|h| h.action == HitAction::ToggleHelp),
            "background hits leaked through help modal: {:?}",
            canvas.hits
        );
        assert!(canvas.hovers.is_empty(), "background hovers must be cleared");
        assert!(
            canvas.scroll_zones.is_empty(),
            "background scroll zones must be cleared"
        );
        assert_hits_in_bounds(&canvas.hits, 760, 480);

        let proc_before = ui.proc_scroll;
        let grp_before = ui.group_scroll;
        assert!(proc_before > 0 && grp_before > 0);
        assert!(!ui.apply_wheel(200, 200, 3, &canvas.scroll_zones));
        assert_eq!(ui.proc_scroll, proc_before);
        assert_eq!(ui.group_scroll, grp_before);

        let eff = ui.apply_click(10, 10, &canvas.hits, &ssh);
        assert!(eff.redraw);
        assert!(!ui.show_help);
    }

    #[test]
    fn narrow_760x480_and_slurm_render_cleanly_with_scroll_counters() {
        let snap = stress_snapshot();
        let mut ui = UiState::new(false);

        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 760, 480, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        assert_hits_in_bounds(&canvas.hits, 760, 480);
        assert!(surf.has_text("+"), "expected +N core overflow badge");
        assert!(surf.has_text("/20]"), "expected Groups [1-N/20] scroll counter");
        assert!(surf.has_text("[1-"), "expected Process Tree scroll counter");

        ui.proc_mode = ProcMode::Flat;
        let mut surf_flat = MockSurface::new(false);
        let mut canvas_flat = Canvas::new(&mut surf_flat, 760, 480, -1, -1);
        render_frame(&mut canvas_flat, &snap, &mut ui);
        assert_hits_in_bounds(&canvas_flat.hits, 760, 480);
        assert!(surf_flat.has_text("/40]"), "expected Flat [1-N/40] scroll counter");

        ui.host_focus = HostFocus::Remote(
            "super-long-cluster-head-node/compute-gpu-node-042".to_string(),
        );
        let mut surf_jump = MockSurface::new(false);
        let mut canvas_jump = Canvas::new(&mut surf_jump, 760, 480, -1, -1);
        render_frame(&mut canvas_jump, &snap, &mut ui);
        assert_hits_in_bounds(&canvas_jump.hits, 760, 480);

        let mut surf_slurm = MockSurface::new(false);
        let mut canvas_slurm = Canvas::new(&mut surf_slurm, 760, 600, -1, -1);
        render_frame(&mut canvas_slurm, &snap, &mut ui);
        assert_hits_in_bounds(&canvas_slurm.hits, 760, 600);
        assert!(surf_slurm.has_text("/12]"), "expected Slurm Nodes [1-N/12] counter");
        assert!(surf_slurm.has_text("/15]"), "expected Slurm Jobs [1-N/15] counter");

        ui.tab = ViewTab::Ssh;
        let mut surf_ssh = MockSurface::new(false);
        let mut canvas_ssh = Canvas::new(&mut surf_ssh, 760, 480, -1, -1);
        render_frame(&mut canvas_ssh, &snap, &mut ui);
        assert_hits_in_bounds(&canvas_ssh.hits, 760, 480);
        assert!(surf_ssh.has_text("/26]"), "expected SSH overview [1-N/26] counter");
    }

    #[test]
    fn windows_vs_linux_memory_labels_and_cwd_fallback() {
        let snap = stress_snapshot();
        let mut ui = UiState::new(false);

        let mut linux_surf = MockSurface::new(false);
        let mut linux_canvas = Canvas::new(&mut linux_surf, 1320, 820, -1, -1);
        render_frame(&mut linux_canvas, &snap, &mut ui);
        assert!(linux_surf.has_text("MEMORY (RAM / SWAP)"));
        assert!(linux_surf.has_text("Swap:"));

        let mut win_surf = MockSurface::new(true);
        let mut win_canvas = Canvas::new(&mut win_surf, 1320, 820, -1, -1);
        render_frame(&mut win_canvas, &snap, &mut ui);
        assert!(win_surf.has_text("MEMORY (RAM / COMMIT)"));
        assert!(win_surf.has_text("Commit:"));

        let mut tip_surf = MockSurface::new(false);
        let mut tip_canvas = Canvas::new(&mut tip_surf, 760, 480, 100, 100);
        let zone = HoverZone {
            id: 1,
            x: 10,
            y: 10,
            w: 100,
            h: 20,
            title: "PID 1000".to_string(),
            stats: "HOST 10M".to_string(),
            cwd: String::new(),
            cmdline: "/usr/bin/worker".to_string(),
            card: None,
        };
        draw_tooltip(&mut tip_canvas, &zone, 100, 100);
        assert!(tip_surf.has_text("(permission denied or unavailable)"));
    }

    #[test]
    fn ssh_node_hover_renders_visual_spec_card_in_footer_and_ssh_tab() {
        let mut snap = stress_snapshot();
        // Add an 8-GPU node to verify multi-GPU grouped summary + mini-chip grid
        let mut multi_gpu = snap.nodes[0].clone();
        multi_gpu.alias = "gpu8-box".to_string();
        multi_gpu.jump_host = None;
        multi_gpu.slurm = None;
        multi_gpu.cpu_model = "AMD EPYC 7763".to_string();
        multi_gpu.gpus = (0..8u32)
            .map(|i| GpuInfo {
                index: i,
                name: "NVIDIA GeForce RTX 3090".to_string(),
                util_pct: 80 + i,
                mem_util_pct: 75,
                mem_used_mib: 20_000,
                mem_total_mib: 24_576,
                temp_c: 68,
                power_w: 260.0,
                power_limit_w: 350.0,
                fan_pct: Some(55),
                processes: Vec::new(),
            })
            .collect();
        snap.nodes.insert(0, multi_gpu);

        // 1) Footer strip node pill hover
        let mut ui = UiState::new(false);
        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 1320, 820, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        let gpu8_hover = canvas
            .hovers
            .iter()
            .find(|h| h.card.as_ref().is_some_and(|c| c.header.contains("gpu8-box")))
            .expect("footer pill must emit NodeSpecCard hover zone")
            .clone();

        let mut tip_surf = MockSurface::new(false);
        let mut tip_canvas = Canvas::new(&mut tip_surf, 1320, 820, gpu8_hover.x + 10, gpu8_hover.y + 10);
        draw_tooltip(&mut tip_canvas, &gpu8_hover, gpu8_hover.x + 10, gpu8_hover.y + 10);
        assert!(tip_surf.has_text("AMD EPYC 7763"));
        assert!(tip_surf.has_text("8x RTX 3090"));
        assert!(tip_surf.has_text("RAM"));
        assert!(tip_surf.has_text("#0"));
        assert!(tip_surf.has_text("#7"));

        // 2) SSH overview tab row hover (including idle node)
        ui.tab = ViewTab::Ssh;
        let mut ssh_surf = MockSurface::new(false);
        let mut ssh_canvas = Canvas::new(&mut ssh_surf, 1320, 820, -1, -1);
        render_frame(&mut ssh_canvas, &snap, &mut ui);
        let idle_hover = ssh_canvas
            .hovers
            .iter()
            .find(|h| h.card.as_ref().is_some_and(|c| c.badge == "IDLE"))
            .expect("SSH overview tab must emit NodeSpecCard hover for idle nodes")
            .clone();
        let mut idle_tip_surf = MockSurface::new(false);
        let mut idle_tip_canvas = Canvas::new(&mut idle_tip_surf, 760, 480, 120, 200);
        draw_tooltip(&mut idle_tip_canvas, &idle_hover, 120, 200);
        assert!(idle_tip_surf.has_text("IDLE"));
        assert!(idle_tip_surf.has_text("Not probed yet"));
    }

    #[test]
    fn reset_host_view_state_clears_filters_and_scrolls_on_host_switch() {
        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);
        ui.host_focus = HostFocus::Remote("head/node01".to_string());
        ui.group_filter = Some("python3".to_string());
        ui.search_query = "train".to_string();
        ui.search_active = true;
        ui.expanded_pids.insert(1001);
        ui.proc_scroll = 12;
        ui.group_scroll = 4;
        ui.slurm_node_scroll = 3;
        ui.slurm_job_scroll = 5;
        ui.hovered_id = Some(42);

        reset_host_view_state(&mut ui);
        assert!(ui.group_filter.is_none());
        assert!(ui.search_query.is_empty());
        assert!(!ui.search_active);
        assert!(ui.expanded_pids.is_empty());
        assert_eq!(ui.proc_scroll, 0);
        assert_eq!(ui.group_scroll, 0);
        assert_eq!(ui.slurm_node_scroll, 0);
        assert_eq!(ui.slurm_job_scroll, 0);
        assert!(ui.hovered_id.is_none());

        ui.group_filter = Some("gcc".to_string());
        ui.proc_scroll = 9;
        let eff = ui.apply_char('1', &ssh);
        assert!(eff.redraw);
        assert!(eff.focused_remote_changed);
        assert_eq!(ui.host_focus, HostFocus::Local);
        assert!(ui.group_filter.is_none());
        assert_eq!(ui.proc_scroll, 0);
    }

    #[test]
    fn escape_unwinds_search_then_help_then_quits() {
        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);
        ui.search_active = true;
        ui.search_query = "python".to_string();
        ui.show_help = true;
        ui.proc_scroll = 7;

        let e1 = ui.apply_nav_key(NavKey::Escape, &ssh);
        assert!(e1.redraw && !e1.quit);
        assert!(!ui.search_active);
        assert!(ui.search_query.is_empty());
        assert_eq!(ui.proc_scroll, 0);
        assert!(ui.show_help);

        let e2 = ui.apply_nav_key(NavKey::Escape, &ssh);
        assert!(e2.redraw && !e2.quit);
        assert!(!ui.show_help);

        let e3 = ui.apply_nav_key(NavKey::Escape, &ssh);
        assert!(e3.quit);
    }

    #[test]
    fn wheel_routes_to_hovered_scroll_zone_and_formats_range() {
        assert_eq!(fmt_scroll_range(0, 10, 10), None);
        assert_eq!(fmt_scroll_range(0, 10, 25).as_deref(), Some("[1-10/25]"));
        assert_eq!(fmt_scroll_range(15, 10, 25).as_deref(), Some("[16-25/25]"));

        let snap = stress_snapshot();
        let mut ui = UiState::new(false);
        ui.host_focus = HostFocus::Remote(
            "super-long-cluster-head-node/compute-gpu-node-042".to_string(),
        );
        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 1024, 700, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);

        let grp = canvas
            .scroll_zones
            .iter()
            .find(|z| z.target == ScrollTarget::Groups)
            .copied()
            .expect("Groups scroll zone");
        assert!(ui.apply_wheel(grp.x + 10, grp.y + 10, 2, &canvas.scroll_zones));
        assert_eq!(ui.group_scroll, 2);
        assert!(ui.apply_wheel(grp.x + 10, grp.y + 10, -1, &canvas.scroll_zones));
        assert_eq!(ui.group_scroll, 1);

        let sn = canvas
            .scroll_zones
            .iter()
            .find(|z| z.target == ScrollTarget::SlurmNodes)
            .copied()
            .expect("SlurmNodes scroll zone");
        assert!(ui.apply_wheel(sn.x + 10, sn.y + 10, 3, &canvas.scroll_zones));
        assert_eq!(ui.slurm_node_scroll, 3);
    }

    #[test]
    fn fmt_kib_formats_tib_gib_mib_kib() {
        const TIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(fmt_kib(15 * TIB), "15.0T");
        assert_eq!(fmt_kib((3.7 * TIB as f64).round() as u64), "3.7T");
        assert_eq!(fmt_kib(TIB), "1.0T");
        assert_eq!(fmt_kib(512 * 1024 * 1024), "512.0G");
        assert_eq!(fmt_kib(256 * 1024), "256M");
        assert_eq!(fmt_kib(512), "512K");
    }

    #[test]
    fn storage_shortcut_and_tab_click_switching() {
        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);
        assert_eq!(ui.proc_mode, ProcMode::Tree);

        // `d` switches Tree -> Storage and resets scroll
        ui.proc_scroll = 5;
        let eff = ui.apply_char('d', &ssh);
        assert!(eff.redraw);
        assert_eq!(ui.proc_mode, ProcMode::Storage);
        assert_eq!(ui.proc_scroll, 0);

        // `d` again switches Storage -> Tree and resets scroll
        ui.proc_scroll = 4;
        ui.apply_char('d', &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Tree);
        assert_eq!(ui.proc_scroll, 0);

        // `t` switches Tree -> Flat; `d` switches Flat -> Storage; `t` returns Storage -> Tree
        ui.apply_char('t', &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Flat);
        ui.apply_char('d', &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Storage);
        ui.proc_scroll = 3;
        ui.apply_char('t', &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Tree);
        assert_eq!(ui.proc_scroll, 0);

        // Direct SetProcMode hit actions
        ui.proc_scroll = 8;
        ui.apply_hit_action(&HitAction::SetProcMode(ProcMode::Storage), &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Storage);
        assert_eq!(ui.proc_scroll, 0);

        ui.apply_hit_action(&HitAction::SetProcMode(ProcMode::Flat), &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Flat);
    }

    #[test]
    fn storage_panel_renders_multi_tib_at_760x480_and_wide_without_oob_hits() {
        const TIB: u64 = 1024 * 1024 * 1024;
        let mut snap = stress_snapshot();
        snap.local.storage = vec![
            StorageMount {
                mount: "/".to_string(),
                source: "/dev/nvme0n1p2".to_string(),
                fs_type: "ext4".to_string(),
                total_kib: 500 * 1024 * 1024,
                used_kib: 330 * 1024 * 1024,
                avail_kib: 150 * 1024 * 1024,
                used_pct: 66.2,
            },
            StorageMount {
                mount: "/data".to_string(),
                source: "/dev/md0".to_string(),
                fs_type: "ext4".to_string(),
                total_kib: 15 * TIB,
                used_kib: 10 * TIB,
                avail_kib: 5 * TIB,
                used_pct: 73.1,
            },
            StorageMount {
                mount: "/ssd2".to_string(),
                source: "/dev/nvme1n1p1".to_string(),
                fs_type: "ext4".to_string(),
                total_kib: (3.7 * TIB as f64).round() as u64,
                used_kib: (3.3 * TIB as f64).round() as u64,
                avail_kib: (0.4 * TIB as f64).round() as u64,
                used_pct: 89.2,
            },
        ];

        let ssh = test_ssh_manager();
        let mut ui = UiState::new(false);
        ui.proc_mode = ProcMode::Storage;

        // Narrow 760x480: shortened DISK tab, zero OOB hit rects, no sort/+ALL clutter
        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 760, 480, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        assert_hits_in_bounds(&canvas.hits, 760, 480);
        assert!(
            !canvas
                .hits
                .iter()
                .any(|h| matches!(h.action, HitAction::Sort(_) | HitAction::ToggleExpandAll)),
            "sort and +ALL buttons must be hidden in Storage mode"
        );
        assert_eq!(
            canvas
                .hovers
                .iter()
                .filter(|z| z.id >= 0x5000_0000)
                .count(),
            3,
            "expected hover tooltip zone for each mount"
        );

        // Clicking TREE tab switches back to Tree mode
        let tree_btn = canvas
            .hits
            .iter()
            .find(|h| h.action == HitAction::SetProcMode(ProcMode::Tree))
            .expect("TREE tab hit rect");
        ui.apply_click(tree_btn.x + 2, tree_btn.y + 2, &canvas.hits, &ssh);
        assert_eq!(ui.proc_mode, ProcMode::Tree);

        assert!(surf.has_text("Disk"), "expected narrow Disk tab label");
        assert!(surf.has_text("STORAGE (DF)"), "expected STORAGE (DF) title");
        assert!(surf.has_text("/data"));
        assert!(surf.has_text("10.0T"));
        assert!(surf.has_text("15.0T"));
        assert!(surf.has_text("3.7T"));

        // Wide 1320x820: full Storage tab, FS pill, and DEVICE column
        ui.proc_mode = ProcMode::Storage;
        let mut surf_wide = MockSurface::new(false);
        let mut canvas_wide = Canvas::new(&mut surf_wide, 1320, 820, -1, -1);
        render_frame(&mut canvas_wide, &snap, &mut ui);
        assert_hits_in_bounds(&canvas_wide.hits, 1320, 820);
        assert!(surf_wide.has_text("Storage"), "expected wide Storage tab label");
        assert!(surf_wide.has_text("FS"), "expected FS column at wide width");
        assert!(surf_wide.has_text("DEVICE"), "expected DEVICE column at wide width");
        assert!(surf_wide.has_text("ext4"));

        // Empty local storage state
        let mut empty_snap = stress_snapshot();
        empty_snap.local.storage.clear();
        let mut surf_empty = MockSurface::new(false);
        let mut canvas_empty = Canvas::new(&mut surf_empty, 760, 480, -1, -1);
        render_frame(&mut canvas_empty, &empty_snap, &mut ui);
        assert!(surf_empty.has_text("No storage mounts reported"));

        // Offline remote host storage state
        empty_snap.nodes[0].status = "offline".to_string();
        empty_snap.nodes[0].storage.clear();
        ui.host_focus = HostFocus::Remote(empty_snap.nodes[0].alias.clone());
        let mut surf_off = MockSurface::new(false);
        let mut canvas_off = Canvas::new(&mut surf_off, 1024, 700, -1, -1);
        render_frame(&mut canvas_off, &empty_snap, &mut ui);
        assert!(surf_off.has_text("Host is offline/probing - storage unavailable"));
    }

    #[test]
    fn storage_panel_filters_by_search_query() {
        const TIB: u64 = 1024 * 1024 * 1024;
        let mut snap = stress_snapshot();
        snap.local.storage = vec![
            StorageMount {
                mount: "/".to_string(),
                source: "/dev/nvme0n1p2".to_string(),
                fs_type: "ext4".to_string(),
                total_kib: 500 * 1024 * 1024,
                used_kib: 200 * 1024 * 1024,
                avail_kib: 300 * 1024 * 1024,
                used_pct: 40.0,
            },
            StorageMount {
                mount: "/data".to_string(),
                source: "/dev/md0".to_string(),
                fs_type: "xfs".to_string(),
                total_kib: 15 * TIB,
                used_kib: 10 * TIB,
                avail_kib: 5 * TIB,
                used_pct: 66.7,
            },
            StorageMount {
                mount: "/mnt/gdrive".to_string(),
                source: "gdrive:".to_string(),
                fs_type: "fuse.rclone".to_string(),
                total_kib: 2 * TIB,
                used_kib: 100 * 1024 * 1024,
                avail_kib: 2 * TIB,
                used_pct: 4.9,
            },
        ];

        let mut ui = UiState::new(false);
        ui.proc_mode = ProcMode::Storage;
        ui.search_query = "RCLONE".to_string();

        let mut surf = MockSurface::new(false);
        let mut canvas = Canvas::new(&mut surf, 1024, 700, -1, -1);
        render_frame(&mut canvas, &snap, &mut ui);
        assert_hits_in_bounds(&canvas.hits, 1024, 700);
        assert_eq!(
            canvas
                .hovers
                .iter()
                .filter(|z| z.id >= 0x5000_0000)
                .count(),
            1
        );
        assert!(surf.has_text("FILTER: /RCLONE"));
        assert!(surf.has_text("/mnt/gdrive"));
        assert!(!surf.has_text("/data"));

        // Help overlay lists d shortcut
        ui.show_help = true;
        let mut surf_help = MockSurface::new(false);
        let mut canvas_help = Canvas::new(&mut surf_help, 760, 480, -1, -1);
        render_frame(&mut canvas_help, &snap, &mut ui);
        assert!(surf_help.has_text("Storage (df) tab"));
    }
}
