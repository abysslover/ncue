use std::collections::HashSet;
use std::fmt::Write as _;
#[cfg(unix)]
use std::io::Read;
use std::io::{self, Write};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::gpu::{GpuCollector, GpuInfo};
use crate::procfs::{self_rss_kib, ProcCollector, ProcessInfo, StorageMount};
use crate::ssh::SshManager;
use crate::tree::{build_process_tree_filtered, process_matches_query, TreeRow, TreeSort};
use crate::DashboardSnapshot;

#[cfg(unix)]
extern "C" {
    fn isatty(fd: i32) -> i32;
    fn tcgetattr(fd: i32, termios_p: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, optional_actions: i32, termios_p: *const Termios) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
}

#[cfg(unix)]
const SIGWINCH: i32 = 28;
#[cfg(unix)]
static RESIZE_FLAG: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_sigwinch(_sig: i32) {
    RESIZE_FLAG.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
const STDIN_FD: i32 = 0;
#[cfg(unix)]
const STDOUT_FD: i32 = 1;
#[cfg(unix)]
const TCSANOW: i32 = 0;
#[cfg(unix)]
const ICANON: u32 = 0x0002;
#[cfg(unix)]
const ECHO: u32 = 0x0008;
#[cfg(unix)]
const VMIN: usize = 6;
#[cfg(unix)]
const VTIME: usize = 5;
#[cfg(unix)]
const TIOCGWINSZ: u64 = 0x5413;

#[cfg(unix)]
#[repr(C)]
#[derive(Clone, Copy)]
struct Termios {
    c_iflag: u32,
    c_oflag: u32,
    c_cflag: u32,
    c_lflag: u32,
    c_line: u8,
    c_cc: [u8; 32],
    c_ispeed: u32,
    c_ospeed: u32,
}

#[cfg(unix)]
#[repr(C)]
#[derive(Default)]
struct WinSize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

#[cfg(unix)]
struct RawTermGuard {
    orig: Termios,
    prev_winch: usize,
    active: bool,
}

#[cfg(unix)]
impl RawTermGuard {
    fn enter() -> Self {
        let mut orig = Termios {
            c_iflag: 0,
            c_oflag: 0,
            c_cflag: 0,
            c_lflag: 0,
            c_line: 0,
            c_cc: [0; 32],
            c_ispeed: 0,
            c_ospeed: 0,
        };
        let is_tty = unsafe { isatty(STDIN_FD) != 0 && isatty(STDOUT_FD) != 0 };
        if !is_tty {
            return Self {
                orig,
                prev_winch: 0,
                active: false,
            };
        }
        if unsafe { tcgetattr(STDIN_FD, &mut orig) } != 0 {
            return Self {
                orig,
                prev_winch: 0,
                active: false,
            };
        }
        let mut raw = orig;
        const ISIG: u32 = 0x0001;
        raw.c_lflag &= !(ICANON | ECHO | ISIG);
        raw.c_cc[VMIN] = 0;
        raw.c_cc[VTIME] = 1; // 100ms non-blocking poll
        let _ = unsafe { tcsetattr(STDIN_FD, TCSANOW, &raw) };
        RESIZE_FLAG.store(false, Ordering::Relaxed);
        let prev_winch = unsafe { signal(SIGWINCH, handle_sigwinch as *const () as usize) };
        let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l");
        let _ = io::stdout().flush();
        Self {
            orig,
            prev_winch,
            active: true,
        }
    }
}

#[cfg(unix)]
impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = unsafe { signal(SIGWINCH, self.prev_winch) };
            let _ = unsafe { tcsetattr(STDIN_FD, TCSANOW, &self.orig) };
            let _ = io::stdout().write_all(b"\x1b[?25h\x1b[?1049l");
            let _ = io::stdout().flush();
        }
    }
}

#[cfg(windows)]
mod win_term {
    use std::ffi::c_void;
    use std::io::{self, Write};

    type Handle = *mut c_void;
    type Dword = u32;
    type Bool = i32;

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: Dword = 0x0004;
    const KEY_EVENT: u16 = 0x0001;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SmallRect {
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ConsoleScreenBufferInfo {
        dw_size: Coord,
        dw_cursor_position: Coord,
        w_attributes: u16,
        sr_window: SmallRect,
        dw_maximum_window_size: Coord,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        b_key_down: Bool,
        w_repeat_count: u16,
        w_virtual_key_code: u16,
        w_virtual_scan_code: u16,
        u_char: u16,
        dw_control_key_state: Dword,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        key: KeyEventRecord,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n_std_handle: Dword) -> Handle;
        fn GetConsoleMode(h_console_handle: Handle, lp_mode: *mut Dword) -> Bool;
        fn SetConsoleMode(h_console_handle: Handle, dw_mode: Dword) -> Bool;
        fn GetConsoleScreenBufferInfo(
            h_console_output: Handle,
            lp_info: *mut ConsoleScreenBufferInfo,
        ) -> Bool;
        fn PeekConsoleInputW(
            h_console_input: Handle,
            lp_buffer: *mut InputRecord,
            n_length: Dword,
            lp_number_of_events_read: *mut Dword,
        ) -> Bool;
        fn ReadConsoleInputW(
            h_console_input: Handle,
            lp_buffer: *mut InputRecord,
            n_length: Dword,
            lp_number_of_events_read: *mut Dword,
        ) -> Bool;
    }

    pub struct RawTermGuard {
        h_in: Handle,
        orig_in: Dword,
        h_out: Handle,
        orig_out: Dword,
        pub active: bool,
    }

    impl RawTermGuard {
        pub fn enter() -> Self {
            const ENABLE_PROCESSED_INPUT: Dword = 0x0001;
            let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            let h_out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
            let mut orig_in = 0u32;
            let mut orig_out = 0u32;
            let active = if !h_out.is_null() && unsafe { GetConsoleMode(h_out, &mut orig_out) } != 0
            {
                if !h_in.is_null() && unsafe { GetConsoleMode(h_in, &mut orig_in) } != 0 {
                    let _ = unsafe { SetConsoleMode(h_in, orig_in & !ENABLE_PROCESSED_INPUT) };
                }
                let _ = unsafe {
                    SetConsoleMode(h_out, orig_out | ENABLE_VIRTUAL_TERMINAL_PROCESSING)
                };
                let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l");
                let _ = io::stdout().flush();
                true
            } else {
                false
            };
            Self {
                h_in,
                orig_in,
                h_out,
                orig_out,
                active,
            }
        }
    }

    impl Drop for RawTermGuard {
        fn drop(&mut self) {
            if self.active {
                let _ = io::stdout().write_all(b"\x1b[?25h\x1b[?1049l");
                let _ = io::stdout().flush();
                if !self.h_in.is_null() {
                    let _ = unsafe { SetConsoleMode(self.h_in, self.orig_in) };
                }
                let _ = unsafe { SetConsoleMode(self.h_out, self.orig_out) };
            }
        }
    }

    pub fn term_size() -> (usize, usize) {
        let h_out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        let mut info = ConsoleScreenBufferInfo::default();
        if !h_out.is_null() && unsafe { GetConsoleScreenBufferInfo(h_out, &mut info) } != 0 {
            let cols = (info.sr_window.right - info.sr_window.left + 1).max(40) as usize;
            let rows = (info.sr_window.bottom - info.sr_window.top + 1).max(16) as usize;
            (cols, rows)
        } else {
            (110, 36)
        }
    }

    pub fn poll_key() -> Option<super::TuiKey> {
        const VK_BACK: u16 = 0x08;
        const VK_RETURN: u16 = 0x0D;
        const VK_ESCAPE: u16 = 0x1B;
        const VK_PRIOR: u16 = 0x21;
        const VK_NEXT: u16 = 0x22;
        const VK_UP: u16 = 0x26;
        const VK_DOWN: u16 = 0x28;
        let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if h_in.is_null() {
            return None;
        }
        let mut rec = InputRecord {
            event_type: 0,
            _pad: 0,
            key: KeyEventRecord {
                b_key_down: 0,
                w_repeat_count: 0,
                w_virtual_key_code: 0,
                w_virtual_scan_code: 0,
                u_char: 0,
                dw_control_key_state: 0,
            },
        };
        let mut read = 0u32;
        if unsafe { PeekConsoleInputW(h_in, &mut rec, 1, &mut read) } != 0 && read > 0 {
            let _ = unsafe { ReadConsoleInputW(h_in, &mut rec, 1, &mut read) };
            if rec.event_type == KEY_EVENT && rec.key.b_key_down != 0 {
                match rec.key.w_virtual_key_code {
                    VK_UP => return Some(super::TuiKey::Up),
                    VK_DOWN => return Some(super::TuiKey::Down),
                    VK_PRIOR => return Some(super::TuiKey::PageUp),
                    VK_NEXT => return Some(super::TuiKey::PageDown),
                    VK_ESCAPE => return Some(super::TuiKey::Esc),
                    VK_RETURN => return Some(super::TuiKey::Enter),
                    VK_BACK => return Some(super::TuiKey::Backspace),
                    _ => {}
                }
                match rec.key.u_char {
                    3 => return Some(super::TuiKey::CtrlC),
                    8 => return Some(super::TuiKey::Backspace),
                    13 => return Some(super::TuiKey::Enter),
                    27 => return Some(super::TuiKey::Esc),
                    u if u > 0 => {
                        if let Some(ch) = char::from_u32(u as u32) {
                            if !ch.is_control() {
                                return Some(super::TuiKey::Char(ch));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }
}

#[cfg(windows)]
use win_term::RawTermGuard;

const MAX_SEARCH_CHARS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Mem,
    Cpu,
    Gpu,
    Pid,
}

impl SortBy {
    fn to_tree_sort(self) -> TreeSort {
        match self {
            SortBy::Mem => TreeSort::Mem,
            SortBy::Cpu => TreeSort::Cpu,
            SortBy::Gpu => TreeSort::Gpu,
            SortBy::Pid => TreeSort::Pid,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TuiState {
    pub sort: SortBy,
    pub tree_mode: bool,
    pub show_storage: bool,
    pub expand_all: bool,
    pub expanded_pids: HashSet<u32>,
    pub search_active: bool,
    pub search_query: String,
    pub show_help: bool,
    pub paused: bool,
    pub selected_row: usize,
    pub proc_scroll: usize,
}

impl Default for TuiState {
    fn default() -> Self {
        Self {
            sort: SortBy::Mem,
            tree_mode: false,
            show_storage: false,
            expand_all: false,
            expanded_pids: HashSet::new(),
            search_active: false,
            search_query: String::new(),
            show_help: false,
            paused: false,
            selected_row: 0,
            proc_scroll: 0,
        }
    }
}

#[cfg(unix)]
fn term_size() -> (usize, usize) {
    let mut ws = WinSize::default();
    if unsafe { ioctl(STDOUT_FD, TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 20 && ws.ws_row > 10 {
        (ws.ws_col as usize, ws.ws_row as usize)
    } else {
        (110, 36)
    }
}

#[cfg(windows)]
fn term_size() -> (usize, usize) {
    win_term::term_size()
}

fn fmt_mib(mib: u64) -> String {
    if mib == 0 {
        "-".to_string()
    } else if mib >= 1024 {
        format!("{:.1}G", mib as f64 / 1024.0)
    } else {
        format!("{mib}M")
    }
}

fn fmt_kib(kib: u64) -> String {
    if kib >= 1024 * 1024 * 1024 {
        format!("{:.1}T", kib as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if kib >= 1024 * 1024 {
        format!("{:.1}G", kib as f64 / (1024.0 * 1024.0))
    } else if kib >= 1024 {
        format!("{:.0}M", kib as f64 / 1024.0)
    } else {
        format!("{kib}K")
    }
}

fn fmt_uptime(sec: u64) -> String {
    let d = sec / 86400;
    let h = (sec % 86400) / 3600;
    let m = (sec % 3600) / 60;
    if d > 0 {
        format!("{d}d {h:02}h{m:02}m")
    } else {
        format!("{h:02}h{m:02}m")
    }
}

fn fmt_remote_gpu_summary(gpus: &[GpuInfo]) -> String {
    if gpus.is_empty() {
        return "-".to_string();
    }
    if gpus.len() == 1 {
        let g = &gpus[0];
        return format!("{}% {}/{}M", g.util_pct, g.mem_used_mib, g.mem_total_mib);
    }
    let used: u64 = gpus.iter().map(|g| g.mem_used_mib).sum();
    let total: u64 = gpus.iter().map(|g| g.mem_total_mib).sum();
    format!("{}× {}/{}M", gpus.len(), used, total)
}

fn bar(pct: f64, width: usize) -> String {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

fn sorted_flat_procs<'a>(
    procs: &'a [ProcessInfo],
    sort: SortBy,
    search_query: &str,
) -> Vec<&'a ProcessInfo> {
    let query_lower = search_query.trim().to_ascii_lowercase();
    let mut out: Vec<&ProcessInfo> = procs
        .iter()
        .filter(|p| process_matches_query(p, &query_lower))
        .collect();
    match sort {
        SortBy::Mem => out.sort_by(|a, b| {
            let ta = a
                .host_mem_kib()
                .saturating_add(a.gpu_mem_mib.saturating_mul(1024));
            let tb = b
                .host_mem_kib()
                .saturating_add(b.gpu_mem_mib.saturating_mul(1024));
            tb.cmp(&ta).then_with(|| a.pid.cmp(&b.pid))
        }),
        SortBy::Cpu => out.sort_by(|a, b| {
            b.cpu_pct
                .total_cmp(&a.cpu_pct)
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        SortBy::Gpu => out.sort_by(|a, b| {
            b.gpu_mem_mib
                .cmp(&a.gpu_mem_mib)
                .then_with(|| b.host_mem_kib().cmp(&a.host_mem_kib()))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        SortBy::Pid => out.sort_by_key(|a| a.pid),
    }
    out
}

fn build_tui_tree<'a>(procs: &'a [ProcessInfo], state: &TuiState) -> Vec<TreeRow<'a>> {
    build_process_tree_filtered(
        procs,
        state.sort.to_tree_sort(),
        &state.expanded_pids,
        state.expand_all,
        None,
        &state.search_query,
    )
}

fn filtered_storage_mounts<'a>(
    mounts: &'a [StorageMount],
    search_query: &str,
) -> Vec<&'a StorageMount> {
    let q = search_query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return mounts.iter().collect();
    }
    mounts
        .iter()
        .filter(|m| {
            m.mount.to_ascii_lowercase().contains(&q)
                || m.source.to_ascii_lowercase().contains(&q)
                || m.fs_type.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

fn total_visible_rows(snap: &DashboardSnapshot, state: &TuiState) -> usize {
    if state.show_storage {
        filtered_storage_mounts(&snap.local.storage, &state.search_query).len()
    } else if state.tree_mode {
        build_tui_tree(&snap.local.processes, state).len()
    } else {
        sorted_flat_procs(&snap.local.processes, state.sort, &state.search_query).len()
    }
}

fn sync_viewport(state: &mut TuiState, total_rows: usize, proc_rows: usize) {
    if total_rows == 0 {
        state.selected_row = 0;
        state.proc_scroll = 0;
        return;
    }
    if state.selected_row >= total_rows {
        state.selected_row = total_rows - 1;
    }
    if state.selected_row < state.proc_scroll {
        state.proc_scroll = state.selected_row;
    } else if state.selected_row >= state.proc_scroll.saturating_add(proc_rows) {
        state.proc_scroll = state.selected_row + 1 - proc_rows;
    }
    let max_scroll = total_rows.saturating_sub(proc_rows);
    if state.proc_scroll > max_scroll {
        state.proc_scroll = max_scroll;
    }
}

fn trunc_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn render_help_overlay(color: bool, cols: usize, rows: usize) -> String {
    let (b, dim, cyn, rst) = if color {
        ("\x1b[1m", "\x1b[2m", "\x1b[36m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let box_w = cols.clamp(40, 74);
    let inner = box_w.saturating_sub(4);
    let border = format!("+{}+", "-".repeat(box_w.saturating_sub(2)));

    let entries: [(&str, &str); 13] = [
        ("/", "Inline search (PID, comm, cmdline, cwd, user, disk)"),
        ("Enter", "Commit search | In Tree: expand/collapse row"),
        ("Backspace", "Search: delete char | Normal: clear filter"),
        ("t", "Toggle FLAT <-> TREE process view"),
        ("d", "Storage (df) view"),
        ("e", "Expand all / collapse all tree rows"),
        ("m / c / g / p", "Sort by MEM (Host+GPU) / CPU / GPU / PID"),
        ("Up / Down", "Move selected process / storage row"),
        ("PgUp / PgDn", "Jump 8 rows up / down"),
        ("Space", "Pause / resume live telemetry"),
        ("s / r", "Probe all SSH nodes / force immediate refresh"),
        ("? / h", "Toggle this help overlay"),
        ("Esc / q", "Close search or help; otherwise quit TUI"),
    ];

    let mut out = String::with_capacity(1536);
    let mut lines_written = 0usize;
    let max_lines = rows.max(8);

    let title_l = "ncue TUI Keyboard Shortcuts";
    let title_r = "[?/h/Esc/q: close]";
    let title_plain = if inner > title_l.len() + title_r.len() {
        let pad = inner - title_l.len() - title_r.len();
        format!("{title_l}{}{title_r}", " ".repeat(pad))
    } else {
        trunc_chars(title_l, inner)
    };

    let _ = writeln!(out, "{cyn}{border}{rst}");
    lines_written += 1;
    if lines_written < max_lines {
        let _ = writeln!(
            out,
            "{cyn}|{rst} {b}{:<inner$}{rst} {cyn}|{rst}",
            trunc_chars(&title_plain, inner)
        );
        lines_written += 1;
    }
    if lines_written < max_lines {
        let _ = writeln!(out, "{cyn}{border}{rst}");
        lines_written += 1;
    }

    for (key, desc) in entries {
        if lines_written + 1 >= max_lines {
            break;
        }
        let desc_max = inner.saturating_sub(15);
        let _ = writeln!(
            out,
            "{cyn}|{rst} {b}{:<13}{rst}  {dim}{:<desc_max$}{rst} {cyn}|{rst}",
            trunc_chars(key, 13),
            trunc_chars(desc, desc_max)
        );
        lines_written += 1;
    }
    if lines_written < max_lines {
        let _ = writeln!(out, "{cyn}{border}{rst}");
    }
    out
}

pub fn render_snapshot(snap: &DashboardSnapshot, sort: SortBy, color: bool) -> String {
    render_snapshot_ext(snap, sort, color, false, 0)
}

pub fn render_snapshot_ext(
    snap: &DashboardSnapshot,
    sort: SortBy,
    color: bool,
    interactive: bool,
    proc_scroll: usize,
) -> String {
    let mut state = TuiState {
        sort,
        proc_scroll,
        selected_row: proc_scroll,
        ..TuiState::default()
    };
    let (cols, rows) = term_size();
    render_tui_frame_sized(snap, &mut state, color, interactive, cols, rows)
}

pub(crate) fn render_tui_frame_sized(
    snap: &DashboardSnapshot,
    state: &mut TuiState,
    color: bool,
    interactive: bool,
    cols: usize,
    rows: usize,
) -> String {
    if interactive && state.show_help {
        return render_help_overlay(color, cols, rows);
    }

    let mut out = String::with_capacity(4096);
    let (b, dim, grn, yel, red, cyn, rev, rst) = if color {
        (
            "\x1b[1m",
            "\x1b[2m",
            "\x1b[32m",
            "\x1b[33m",
            "\x1b[31m",
            "\x1b[36m",
            "\x1b[7m",
            "\x1b[0m",
        )
    } else {
        ("", "", "", "", "", "", "", "")
    };

    let l = &snap.local;
    let mem_pct = if l.mem.total_kib > 0 {
        (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let mem_clr = if mem_pct > 85.0 {
        red
    } else if mem_pct > 65.0 {
        yel
    } else {
        grn
    };
    let cpu_clr = if l.cpu_total_pct > 85.0 {
        red
    } else if l.cpu_total_pct > 55.0 {
        yel
    } else {
        grn
    };

    let paused_badge = if interactive && state.paused {
        format!("  {yel}{b}[PAUSED]{rst}")
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "{b}{cyn}ncue{rst} {b}{}{rst}{paused_badge}  {dim}up {}  load {:.2} {:.2} {:.2}  tasks {} ({} run)  self RSS {:.2}M{rst}",
        l.hostname,
        fmt_uptime(l.uptime_sec),
        l.load_1,
        l.load_5,
        l.load_15,
        l.proc_total,
        l.proc_running,
        snap.self_rss_kib as f64 / 1024.0
    );
    let _ = writeln!(
        out,
        "CPU  {cpu_clr}[{}] {:5.1}%{rst} ({} cores)   MEM  {mem_clr}[{}] {:5.1}%{rst} ({} / {}, swap {}/{})",
        bar(l.cpu_total_pct, 18),
        l.cpu_total_pct,
        l.cpu_cores_pct.len(),
        bar(mem_pct, 18),
        mem_pct,
        fmt_kib(l.mem.used_kib),
        fmt_kib(l.mem.total_kib),
        fmt_kib(l.mem.swap_used_kib),
        fmt_kib(l.mem.swap_total_kib),
    );

    if !snap.gpus.is_empty() {
        for g in &snap.gpus {
            let vram_pct = if g.mem_total_mib > 0 {
                (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
            } else {
                0.0
            };
            let gclr = if vram_pct > 85.0 {
                red
            } else if vram_pct > 60.0 {
                yel
            } else {
                grn
            };
            let _ = write!(
                out,
                "GPU{} {b}{:<20}{rst} {gclr}[{}] {:3}%{rst}  VRAM {:5}/{:5}M  {:2}C  {:5.1}/{:.0}W",
                g.index,
                g.name.chars().take(20).collect::<String>(),
                bar(vram_pct, 12),
                g.util_pct,
                g.mem_used_mib,
                g.mem_total_mib,
                g.temp_c,
                g.power_w,
                g.power_limit_w
            );
            if !g.processes.is_empty() {
                let _ = write!(out, "  {dim}|");
                for p in g.processes.iter().take(4) {
                    let _ = write!(out, " {}:{}({}M)", p.pid, p.comm, p.mem_mib);
                }
                let _ = write!(out, "{rst}");
            }
            out.push('\n');
        }
    }

    // Command memory groups summary (HOST | GPU split)
    let compact = rows <= 26;
    if interactive {
        let _ = writeln!(
            out,
            "\n{b}TOP MEMORY (HOST|GPU){rst}  {dim}[/]find [t]ree [d]isk [e]xp [m/c/g/p] [?]help [q/Esc]{rst}"
        );
    } else {
        let _ = writeln!(
            out,
            "\n{b}TOP MEMORY COMMANDS (HOST | GPU){rst}  {dim}C=Compute G=Graphics{rst}"
        );
    }
    let host_hdr = if l.command_groups.iter().any(|g| g.pss_kib.is_some()) {
        "  PSS"
    } else {
        " HOST"
    };
    let _ = writeln!(
        out,
        "{dim}COMMAND          CNT   {host_hdr}  MEM% |   GPU (TYPE)    CPU%  SAMPLE{rst}"
    );
    let max_sample = cols.saturating_sub(62).max(16);
    let grp_limit = if compact { 4 } else { 8 };
    for g in l.command_groups.iter().take(grp_limit) {
        let sample: String = g.sample_cmd.chars().take(max_sample).collect();
        let gpu_col = if g.gpu_mem_mib > 0 {
            if g.gpu_kind.is_empty() {
                fmt_mib(g.gpu_mem_mib)
            } else if g.gpu_devs.is_empty() {
                format!("{} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind)
            } else {
                format!("{} {} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind, g.gpu_devs)
            }
        } else {
            "-".to_string()
        };
        let _ = writeln!(
            out,
            "{:<16} {:>3}  {:>7} {:>4.1}% | {:>12}  {:>5.1}%  {dim}{}{rst}",
            g.name.chars().take(16).collect::<String>(),
            g.count,
            fmt_kib(g.host_mem_kib()),
            g.mem_pct,
            gpu_col,
            g.cpu_pct,
            sample
        );
    }

    // Process table (Flat or Tree via crate::tree)
    let ssh_cap = if compact { 3 } else { 8 };
    let reserved = 14
        + grp_limit
        + snap.gpus.len()
        + if snap.nodes.is_empty() {
            0
        } else {
            3 + snap.nodes.len().min(ssh_cap)
        };
    let proc_rows = rows.saturating_sub(reserved).clamp(4, 20);
    let max_cmd = cols.saturating_sub(58).max(16);

    let sort_lbl = match state.sort {
        SortBy::Mem => "HOST+GPU MEM",
        SortBy::Cpu => "CPU",
        SortBy::Gpu => "GPU",
        SortBy::Pid => "PID",
    };

    if interactive && state.show_storage {
        let mounts = filtered_storage_mounts(&l.storage, &state.search_query);
        sync_viewport(state, mounts.len(), proc_rows);
        let range_tag = if mounts.len() > proc_rows {
            let end = (state.proc_scroll + proc_rows).min(mounts.len());
            format!(" [{}-{}/{}]", state.proc_scroll + 1, end, mounts.len())
        } else {
            String::new()
        };
        let mount_word = if mounts.len() == 1 { "mount" } else { "mounts" };
        let base_hdr = trunc_chars(
            &format!("STORAGE (df) ({} {mount_word}){range_tag}", mounts.len()),
            cols,
        );
        let search_suffix =
            format_search_badge(state, cols.saturating_sub(base_hdr.chars().count()), color);
        let _ = writeln!(out, "\n{b}{base_hdr}{rst}{search_suffix}");

        let (type_w, bar_w) = if cols >= 100 {
            (12usize, 14usize)
        } else if cols >= 76 {
            (10usize, 10usize)
        } else {
            (8usize, 6usize)
        };
        let bar_col_w = bar_w + 2;
        let fixed_w = 1 + type_w + 1 + 7 + 1 + 7 + 1 + 7 + 1 + 6 + 1 + bar_col_w;
        let mount_w = cols.saturating_sub(fixed_w).clamp(10, 42);
        let hdr_line = format!(
            "{:<mount_w$} {:<type_w$} {:>7} {:>7} {:>7} {:>6} {:<bar_col_w$}",
            "MOUNT", "TYPE", "USED", "AVAIL", "TOTAL", "USE%", "USAGE",
        );
        let _ = writeln!(out, "{dim}{}{rst}", trunc_chars(&hdr_line, cols));

        if mounts.is_empty() {
            if !state.search_query.is_empty() {
                let _ = writeln!(
                    out,
                    "{dim}  (no matching mounts for '/{}'){rst}",
                    trunc_chars(&state.search_query, cols.saturating_sub(33).max(8))
                );
            } else {
                let _ = writeln!(out, "{dim}  (no storage mounts reported){rst}");
            }
        } else {
            for (offset, m) in mounts
                .iter()
                .skip(state.proc_scroll)
                .take(proc_rows)
                .enumerate()
            {
                let idx = state.proc_scroll + offset;
                let pct = (m.used_pct as f64).clamp(0.0, 100.0);
                let pct_clr = if pct >= 85.0 {
                    red
                } else if pct >= 70.0 {
                    yel
                } else {
                    grn
                };
                let prefix = format!(
                    "{:<mount_w$} {:<type_w$} {:>7} {:>7} {:>7} ",
                    trunc_chars(&m.mount, mount_w),
                    trunc_chars(&m.fs_type, type_w),
                    fmt_kib(m.used_kib),
                    fmt_kib(m.avail_kib),
                    fmt_kib(m.total_kib),
                );
                let usage = format!("{:>5.1}% [{}]", pct, bar(pct, bar_w));
                if idx == state.selected_row && color {
                    let _ = writeln!(out, "{rev}{prefix}{pct_clr}{usage}{rst}");
                } else {
                    let _ = writeln!(out, "{prefix}{pct_clr}{usage}{rst}");
                }
            }
        }
    } else if interactive && state.tree_mode {
        let tree_rows = build_tui_tree(&l.processes, state);
        sync_viewport(state, tree_rows.len(), proc_rows);
        let range_tag = if tree_rows.len() > proc_rows {
            let end = (state.proc_scroll + proc_rows).min(tree_rows.len());
            format!(" [{}-{}/{}]", state.proc_scroll + 1, end, tree_rows.len())
        } else {
            String::new()
        };
        let base_hdr = format!("PROCESS TREE (by {sort_lbl}){range_tag}");
        let search_suffix = format_search_badge(state, cols.saturating_sub(base_hdr.chars().count()), color);
        let _ = writeln!(out, "\n{b}{base_hdr}{rst}{search_suffix}");
        let _ = writeln!(
            out,
            "{dim}    PID USER          HOST  MEM% |  GPU(TYPE)   CPU%  TREE / COMMAND{rst}"
        );
        if tree_rows.is_empty() {
            let _ = writeln!(
                out,
                "{dim}  (no matching processes for '/{}'){rst}",
                trunc_chars(&state.search_query, cols.saturating_sub(36).max(8))
            );
        } else {
            for (offset, row) in tree_rows
                .iter()
                .skip(state.proc_scroll)
                .take(proc_rows)
                .enumerate()
            {
                let idx = state.proc_scroll + offset;
                let p = row.proc;
                let gpu_col = if row.display_gpu_mib > 0 {
                    if row.display_gpu_kind.is_empty() {
                        fmt_mib(row.display_gpu_mib)
                    } else {
                        format!("{} {}", fmt_mib(row.display_gpu_mib), row.display_gpu_kind)
                    }
                } else {
                    "-".to_string()
                };
                let row_mem_pct = if row.has_children && !row.is_expanded && l.mem.total_kib > 0 {
                    (row.display_rss_kib as f64 / l.mem.total_kib as f64) * 100.0
                } else {
                    p.mem_pct
                };
                let raw_cmd = if row.has_children && !row.is_expanded {
                    let tail = p
                        .cmdline
                        .strip_prefix(&p.comm)
                        .map(str::trim)
                        .unwrap_or(&p.cmdline);
                    if tail.is_empty() {
                        format!("{}[+] {} (+{})", row.prefix, p.comm, row.descendants)
                    } else {
                        format!(
                            "{}[+] {} (+{}) {}",
                            row.prefix, p.comm, row.descendants, tail
                        )
                    }
                } else if row.has_children {
                    format!("{}[-] {}", row.prefix, p.cmdline)
                } else {
                    format!("{}{}", row.prefix, p.cmdline)
                };
                let cmd = trunc_chars(&raw_cmd, max_cmd);
                let line = format!(
                    "{:>7} {:<10} {:>7} {:>4.1}% | {:>10} {:>5.1}%  {}",
                    p.pid,
                    trunc_chars(&p.user, 10),
                    fmt_kib(row.display_rss_kib),
                    row_mem_pct,
                    gpu_col,
                    row.display_cpu_pct,
                    cmd
                );
                if idx == state.selected_row && color {
                    let _ = writeln!(out, "{rev}{line}{rst}");
                } else {
                    let _ = writeln!(out, "{line}");
                }
            }
        }
    } else {
        let procs = sorted_flat_procs(&l.processes, state.sort, &state.search_query);
        sync_viewport(state, procs.len(), proc_rows);
        if interactive {
            let range_tag = if procs.len() > proc_rows {
                let end = (state.proc_scroll + proc_rows).min(procs.len());
                format!(" [{}-{}/{}]", state.proc_scroll + 1, end, procs.len())
            } else {
                String::new()
            };
            let base_hdr = format!("PROCESSES (by {sort_lbl}){range_tag}");
            let search_suffix = format_search_badge(state, cols.saturating_sub(base_hdr.chars().count()), color);
            let _ = writeln!(out, "\n{b}{base_hdr}{rst}{search_suffix}");
        } else {
            let _ = writeln!(out, "\n{b}PROCESSES (by {sort_lbl}){rst}");
        }
        let _ = writeln!(
            out,
            "{dim}    PID USER          HOST  MEM% |  GPU(TYPE)   CPU%  COMMAND{rst}"
        );
        if procs.is_empty() && interactive && !state.search_query.is_empty() {
            let _ = writeln!(
                out,
                "{dim}  (no matching processes for '/{}'){rst}",
                trunc_chars(&state.search_query, cols.saturating_sub(36).max(8))
            );
        } else {
            for (offset, p) in procs
                .iter()
                .skip(state.proc_scroll)
                .take(proc_rows)
                .enumerate()
            {
                let idx = state.proc_scroll + offset;
                let cmd = trunc_chars(&p.cmdline, max_cmd);
                let gpu_col = if p.gpu_mem_mib > 0 {
                    if p.gpu_kind.is_empty() {
                        fmt_mib(p.gpu_mem_mib)
                    } else {
                        format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind)
                    }
                } else {
                    "-".to_string()
                };
                let line = format!(
                    "{:>7} {:<10} {:>7} {:>4.1}% | {:>10} {:>5.1}%  {}",
                    p.pid,
                    trunc_chars(&p.user, 10),
                    fmt_kib(p.host_mem_kib()),
                    p.mem_pct,
                    gpu_col,
                    p.cpu_pct,
                    cmd
                );
                if interactive && idx == state.selected_row && color {
                    let _ = writeln!(out, "{rev}{line}{rst}");
                } else {
                    let _ = writeln!(out, "{line}");
                }
            }
        }
    }

    if !snap.nodes.is_empty() {
        let _ = writeln!(out, "\n{b}SSH NODES ({} discovered){rst}", snap.nodes.len());
        let _ = writeln!(
            out,
            "{dim}ALIAS              STATUS   SESS   CPU%           MEM                GPU{rst}"
        );
        for n in snap.nodes.iter().take(ssh_cap) {
            let gpu_summary = fmt_remote_gpu_summary(&n.gpus);
            let mem_summary = if n.mem_total_kib > 0 {
                format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
            } else {
                "-".to_string()
            };
            let cpu_summary = if n.status == "online" {
                format!("{:5.1}%", n.cpu_pct)
            } else {
                "--%".to_string()
            };
            let _ = writeln!(
                out,
                "{:<18} {:<8} {:>4} {:>6} {:>13} {:>18}",
                n.alias.chars().take(18).collect::<String>(),
                n.status,
                n.active_sessions,
                cpu_summary,
                mem_summary,
                gpu_summary
            );
        }
        if snap.nodes.len() > ssh_cap {
            let _ = writeln!(
                out,
                "{dim}  ... +{} more SSH nodes (run `ncue ssh` to list all){rst}",
                snap.nodes.len() - ssh_cap
            );
        }
    }

    out
}

fn format_search_badge(state: &TuiState, avail_cols: usize, color: bool) -> String {
    let (cyn, yel, rst) = if color {
        ("\x1b[36m", "\x1b[33m", "\x1b[0m")
    } else {
        ("", "", "")
    };
    if state.search_active {
        let raw = format!("  SEARCH: /{}_", state.search_query);
        let clipped = trunc_chars(&raw, avail_cols);
        format!("{yel}{clipped}{rst}")
    } else if !state.search_query.is_empty() {
        let raw = format!("  FILTER: /{} [BS:clr]", state.search_query);
        let clipped = trunc_chars(&raw, avail_cols);
        format!("{cyn}{clipped}{rst}")
    } else {
        String::new()
    }
}

pub fn render_top_cli(snap: &DashboardSnapshot, limit: usize) -> String {
    let mut out = String::with_capacity(2048);
    let l = &snap.local;
    let mem_pct = if l.mem.total_kib > 0 {
        (l.mem.used_kib as f64 / l.mem.total_kib as f64) * 100.0
    } else {
        0.0
    };
    let _ = writeln!(
        out,
        "ncue top | {} | CPU {:4.1}% | HOST MEM {}/{} ({:.1}%) | SWAP {}/{}",
        l.hostname,
        l.cpu_total_pct,
        fmt_kib(l.mem.used_kib),
        fmt_kib(l.mem.total_kib),
        mem_pct,
        fmt_kib(l.mem.swap_used_kib),
        fmt_kib(l.mem.swap_total_kib),
    );
    let top_host_hdr = if l.command_groups.iter().any(|g| g.pss_kib.is_some()) {
        "  PSS"
    } else {
        " HOST"
    };
    let _ = writeln!(
        out,
        "\nTOP MEMORY COMMANDS (HOST | GPU)  [C=Compute, G=Graphics, C+G=Both]"
    );
    let _ = writeln!(
        out,
        "COMMAND          CNT   {top_host_hdr}  MEM% |    GPU (TYPE)    CPU%  SAMPLE"
    );
    for g in l.command_groups.iter().take(limit) {
        let gpu_col = if g.gpu_mem_mib > 0 {
            format!(
                "{} {}{}",
                fmt_mib(g.gpu_mem_mib),
                g.gpu_kind,
                if g.gpu_devs.is_empty() {
                    String::new()
                } else {
                    format!(" {}", g.gpu_devs)
                }
            )
        } else {
            "-".to_string()
        };
        let _ = writeln!(
            out,
            "{:<16} {:>3}  {:>7} {:>4.1}% | {:>13}  {:>5.1}%  {}",
            g.name.chars().take(16).collect::<String>(),
            g.count,
            fmt_kib(g.host_mem_kib()),
            g.mem_pct,
            gpu_col.trim(),
            g.cpu_pct,
            g.sample_cmd.chars().take(64).collect::<String>()
        );
    }
    out
}

pub fn render_gpu_cli(snap: &DashboardSnapshot) -> String {
    let mut out = String::with_capacity(2048);
    if snap.gpus.is_empty() {
        let _ = writeln!(
            out,
            "ncue gpu | {}: no GPU detected (nvidia-smi / DXGI)",
            snap.local.hostname
        );
        return out;
    }
    let _ = writeln!(out, "ncue gpu | {} ({} GPU)", snap.local.hostname, snap.gpus.len());
    for g in &snap.gpus {
        let vp = if g.mem_total_mib > 0 {
            (g.mem_used_mib as f64 / g.mem_total_mib as f64) * 100.0
        } else {
            0.0
        };
        let _ = writeln!(
            out,
            "[GPU{}] {} | Util {:3}% | VRAM {}/{}M ({:.1}%) | {}C | {:.1}/{:.0}W{}",
            g.index,
            g.name,
            g.util_pct,
            g.mem_used_mib,
            g.mem_total_mib,
            vp,
            g.temp_c,
            g.power_w,
            g.power_limit_w,
            g.fan_pct.map(|f| format!(" | Fan {f}%")).unwrap_or_default()
        );
        if g.processes.is_empty() {
            let _ = writeln!(out, "  (no running GPU processes)");
        } else {
            let _ = writeln!(out, "      PID  USER        TYPE     VRAM  COMMAND");
            for p in &g.processes {
                let _ = writeln!(
                    out,
                    "  {:>7}  {:<10}  {:>4}  {:>7}  {}",
                    p.pid,
                    p.user.chars().take(10).collect::<String>(),
                    p.kind,
                    fmt_mib(p.mem_mib),
                    p.comm
                );
            }
        }
    }
    out
}

pub fn render_ssh_cli(snap: &DashboardSnapshot, target: Option<&str>) -> String {
    let mut out = String::with_capacity(2048);
    if let Some(alias) = target {
        let Some(n) = snap.nodes.iter().find(|n| n.alias == alias) else {
            let _ = writeln!(out, "ncue ssh: host `{alias}` not found (discovered: {})", snap.nodes.len());
            return out;
        };
        let via = n
            .jump_host
            .as_deref()
            .map(|j| format!(" via {j}"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "ncue ssh {}{} ({}) | status={} rtt={}ms sessions={} load={:.2} up={}",
            n.alias,
            via,
            n.target,
            n.status,
            n.latency_ms,
            n.active_sessions,
            n.load_1,
            fmt_uptime(n.uptime_sec)
        );
        if let Some(ref e) = n.error {
            let _ = writeln!(out, "error: {e}");
        }
        if n.status == "online" {
            let _ = writeln!(
                out,
                "CPU {:5.1}% | MEM {}/{}",
                n.cpu_pct,
                fmt_kib(n.mem_used_kib),
                fmt_kib(n.mem_total_kib)
            );
        } else {
            let _ = writeln!(out, "CPU   --% | MEM -");
        }
        for g in &n.gpus {
            let _ = writeln!(
                out,
                "GPU{} {} | Util {:3}% | VRAM {}/{}M | {}C | {:.0}/{:.0}W",
                g.index, g.name, g.util_pct, g.mem_used_mib, g.mem_total_mib, g.temp_c, g.power_w, g.power_limit_w
            );
            for p in g.processes.iter().take(4) {
                let _ = writeln!(
                    out,
                    "  gpu-proc pid={} {} [{}] {} ({})",
                    p.pid,
                    p.comm,
                    p.kind,
                    fmt_mib(p.mem_mib),
                    p.user
                );
            }
        }
        if let Some(ref sl) = n.slurm {
            let _ = writeln!(
                out,
                "\nSLURM CLUSTER | CPU {}/{} (avail {}) | MEM {:.1}/{:.1}G (avail {:.1}G) | GPU {}/{} (avail {}) | JOBS {}R/{}PD",
                sl.alloc_cpus,
                sl.total_cpus,
                sl.avail_cpus,
                sl.alloc_mem_mib as f64 / 1024.0,
                sl.total_mem_mib as f64 / 1024.0,
                sl.avail_mem_mib as f64 / 1024.0,
                sl.used_gpus,
                sl.total_gpus,
                sl.avail_gpus,
                sl.running_jobs,
                sl.pending_jobs
            );
            let _ = writeln!(
                out,
                "NODE       PART       STATE           CPU   LOAD  MEM(ALLOC/T)     GPU SSH"
            );
            for sn in &sl.nodes {
                let cpu = format!("{}/{}", sn.cpu_alloc, sn.cpu_total);
                let mem = format!(
                    "{:.1}/{:.1}G",
                    sn.mem_alloc_mib as f64 / 1024.0,
                    sn.mem_total_mib as f64 / 1024.0
                );
                let gpu = if sn.gpu_total > 0 {
                    format!("{}/{}", sn.gpu_used, sn.gpu_total)
                } else {
                    "-".to_string()
                };
                let ssh_s = if sn.ssh_ok {
                    format!("ncue ssh {}/{}", n.alias, sn.name)
                } else {
                    "-".to_string()
                };
                let _ = writeln!(
                    out,
                    "{:<10} {:<10} {:<10} {:>8} {:>6.2} {:>13} {:>7} {}",
                    sn.name.chars().take(10).collect::<String>(),
                    sn.partitions.chars().take(10).collect::<String>(),
                    sn.state.chars().take(10).collect::<String>(),
                    cpu,
                    sn.cpu_load,
                    mem,
                    gpu,
                    ssh_s
                );
            }
            if !sl.jobs.is_empty() {
                let _ = writeln!(
                    out,
                    "\nSLURM JOBS ({} running, {} pending)",
                    sl.running_jobs, sl.pending_jobs
                );
                let _ = writeln!(
                    out,
                    "JOBID    USER       PART     ST     ELAPSED      LIMIT  CPU    MEM GPU NODE         NAME"
                );
                for job in &sl.jobs {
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
                    let _ = writeln!(
                        out,
                        "{:<8} {:<10} {:<8} {:<3} {:>10} {:>10} {:>4} {:>6} {:>3} {:<12} {}",
                        job.job_id.chars().take(8).collect::<String>(),
                        job.user.chars().take(10).collect::<String>(),
                        job.partition.chars().take(8).collect::<String>(),
                        job.state,
                        job.elapsed.chars().take(10).collect::<String>(),
                        job.time_limit.chars().take(10).collect::<String>(),
                        job.cpus,
                        job.mem.chars().take(6).collect::<String>(),
                        gpu_s,
                        where_s.chars().take(12).collect::<String>(),
                        job.name.chars().take(28).collect::<String>()
                    );
                }
            }
        }
        if !n.top_procs.is_empty() {
            let _ = writeln!(out, "\n    PID  USER           HOST    CPU%  COMMAND");
            for p in &n.top_procs {
                let _ = writeln!(
                    out,
                    "{:>7}  {:<10}  {:>7}  {:>5.1}%  {}",
                    p.pid,
                    p.user.chars().take(10).collect::<String>(),
                    fmt_kib(p.rss_kib),
                    p.cpu_pct,
                    p.cmdline.chars().take(72).collect::<String>()
                );
            }
        }
        return out;
    }

    let _ = writeln!(out, "ncue ssh | {} nodes discovered", snap.nodes.len());
    let _ = writeln!(
        out,
        "ALIAS              STATUS   SESS    RTT   CPU%       HOST MEM GPU"
    );
    for n in &snap.nodes {
        let rtt = if n.latency_ms > 0 { format!("{}ms", n.latency_ms) } else { "-".to_string() };
        let mem = if n.mem_total_kib > 0 {
            format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
        } else {
            "-".to_string()
        };
        let cpu_s = if n.status == "online" {
            format!("{:5.1}%", n.cpu_pct)
        } else {
            "--%".to_string()
        };
        let gpu = if let Some(ref sl) = n.slurm {
            let g_sum = if n.gpus.is_empty() {
                String::new()
            } else {
                format!(" {}", fmt_remote_gpu_summary(&n.gpus))
            };
            format!("SLURM({}N {}R/{}PD){g_sum}", sl.nodes.len(), sl.running_jobs, sl.pending_jobs)
        } else {
            fmt_remote_gpu_summary(&n.gpus)
        };
        let _ = writeln!(
            out,
            "{:<18} {:<8} {:>4} {:>6} {:>6} {:>14} {}",
            n.alias.chars().take(18).collect::<String>(),
            n.status,
            n.active_sessions,
            rtt,
            cpu_s,
            mem,
            gpu
        );
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TuiKey {
    Char(char),
    Enter,
    Backspace,
    Esc,
    Up,
    Down,
    PageUp,
    PageDown,
    CtrlC,
    #[cfg(any(unix, test))]
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TuiAction {
    None,
    Redraw,
    RefreshNow,
    ProbeSsh,
    Quit,
}

#[cfg(any(unix, test))]
fn parse_tui_key(buf: &[u8]) -> Option<TuiKey> {
    if buf.is_empty() {
        return None;
    }
    match buf[0] {
        0x1b => {
            if buf.len() == 1 {
                return Some(TuiKey::Esc);
            }
            if buf.starts_with(b"\x1b[A") || buf.starts_with(b"\x1bOA") {
                return Some(TuiKey::Up);
            }
            if buf.starts_with(b"\x1b[B") || buf.starts_with(b"\x1bOB") {
                return Some(TuiKey::Down);
            }
            if buf.starts_with(b"\x1b[5~") {
                return Some(TuiKey::PageUp);
            }
            if buf.starts_with(b"\x1b[6~") {
                return Some(TuiKey::PageDown);
            }
            Some(TuiKey::Ignored)
        }
        0x03 => Some(TuiKey::CtrlC),
        b'\r' | b'\n' => Some(TuiKey::Enter),
        0x7f | 0x08 => Some(TuiKey::Backspace),
        b if b < 0x80 => {
            if b.is_ascii_graphic() || b == b' ' {
                Some(TuiKey::Char(b as char))
            } else {
                Some(TuiKey::Ignored)
            }
        }
        lead => {
            let expected = if (lead & 0xe0) == 0xc0 {
                2
            } else if (lead & 0xf0) == 0xe0 {
                3
            } else if (lead & 0xf8) == 0xf0 {
                4
            } else {
                return Some(TuiKey::Ignored);
            };
            if buf.len() < expected {
                return Some(TuiKey::Ignored);
            }
            if let Ok(s) = std::str::from_utf8(&buf[..expected]) {
                if let Some(ch) = s.chars().next() {
                    if !ch.is_control() {
                        return Some(TuiKey::Char(ch));
                    }
                }
            }
            Some(TuiKey::Ignored)
        }
    }
}

pub(crate) fn handle_tui_key(
    state: &mut TuiState,
    key: TuiKey,
    snap: Option<&DashboardSnapshot>,
) -> TuiAction {
    if key == TuiKey::CtrlC {
        return TuiAction::Quit;
    }

    if state.search_active {
        return match key {
            TuiKey::Esc => {
                state.search_active = false;
                state.search_query.clear();
                state.selected_row = 0;
                state.proc_scroll = 0;
                TuiAction::Redraw
            }
            TuiKey::Enter => {
                state.search_active = false;
                TuiAction::Redraw
            }
            TuiKey::Backspace => {
                state.search_query.pop();
                state.selected_row = 0;
                state.proc_scroll = 0;
                TuiAction::Redraw
            }
            TuiKey::Char(ch) if !ch.is_control() => {
                if state.search_query.chars().count() < MAX_SEARCH_CHARS {
                    state.search_query.push(ch);
                    state.selected_row = 0;
                    state.proc_scroll = 0;
                }
                TuiAction::Redraw
            }
            _ => TuiAction::None,
        };
    }

    if state.show_help {
        return match key {
            TuiKey::Esc
            | TuiKey::Enter
            | TuiKey::Char('?')
            | TuiKey::Char('h')
            | TuiKey::Char('H')
            | TuiKey::Char('q')
            | TuiKey::Char('Q') => {
                state.show_help = false;
                TuiAction::Redraw
            }
            _ => TuiAction::None,
        };
    }

    let total_rows = snap.map(|s| total_visible_rows(s, state)).unwrap_or(0);

    match key {
        TuiKey::Esc | TuiKey::Char('q') | TuiKey::Char('Q') => TuiAction::Quit,
        TuiKey::Char('/') => {
            state.search_active = true;
            TuiAction::Redraw
        }
        TuiKey::Char('?') | TuiKey::Char('h') | TuiKey::Char('H') => {
            state.show_help = true;
            TuiAction::Redraw
        }
        TuiKey::Backspace => {
            if !state.search_query.is_empty() {
                state.search_query.clear();
                state.selected_row = 0;
                state.proc_scroll = 0;
                TuiAction::Redraw
            } else {
                TuiAction::None
            }
        }
        TuiKey::Up => {
            state.selected_row = state.selected_row.saturating_sub(1);
            TuiAction::Redraw
        }
        TuiKey::Down => {
            if total_rows > 0 {
                state.selected_row = (state.selected_row + 1).min(total_rows - 1);
            }
            TuiAction::Redraw
        }
        TuiKey::PageUp => {
            state.selected_row = state.selected_row.saturating_sub(8);
            TuiAction::Redraw
        }
        TuiKey::PageDown => {
            if total_rows > 0 {
                state.selected_row = (state.selected_row + 8).min(total_rows - 1);
            }
            TuiAction::Redraw
        }
        TuiKey::Char('m') | TuiKey::Char('M') => {
            state.sort = SortBy::Mem;
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('c') | TuiKey::Char('C') => {
            state.sort = SortBy::Cpu;
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('g') | TuiKey::Char('G') => {
            state.sort = SortBy::Gpu;
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('p') | TuiKey::Char('P') => {
            state.sort = SortBy::Pid;
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('d') | TuiKey::Char('D') => {
            state.show_storage = !state.show_storage;
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('t') | TuiKey::Char('T') => {
            if state.show_storage {
                state.show_storage = false;
            } else {
                state.tree_mode = !state.tree_mode;
            }
            state.selected_row = 0;
            state.proc_scroll = 0;
            TuiAction::Redraw
        }
        TuiKey::Char('e') | TuiKey::Char('E') => {
            if state.show_storage || !state.tree_mode {
                state.show_storage = false;
                state.tree_mode = true;
                state.expand_all = true;
                state.expanded_pids.clear();
                state.selected_row = 0;
                state.proc_scroll = 0;
            } else {
                state.expand_all = !state.expand_all;
                state.expanded_pids.clear();
            }
            TuiAction::Redraw
        }
        TuiKey::Enter => {
            if !state.show_storage && state.tree_mode {
                if let Some(s) = snap {
                    let rows = build_tui_tree(&s.local.processes, state);
                    if let Some(sel) = rows.get(state.selected_row) {
                        if sel.has_children {
                            let target_pid = sel.proc.pid;
                            if state.expand_all {
                                let keep: HashSet<u32> = rows
                                    .iter()
                                    .filter(|r| {
                                        r.has_children
                                            && r.is_expanded
                                            && r.proc.pid != target_pid
                                    })
                                    .map(|r| r.proc.pid)
                                    .collect();
                                state.expand_all = false;
                                state.expanded_pids = keep;
                            } else if !state.expanded_pids.remove(&target_pid) {
                                state.expanded_pids.insert(target_pid);
                            }
                            return TuiAction::Redraw;
                        }
                    }
                }
            }
            TuiAction::None
        }
        TuiKey::Char(' ') => {
            state.paused = !state.paused;
            TuiAction::Redraw
        }
        TuiKey::Char('s') | TuiKey::Char('S') => TuiAction::ProbeSsh,
        TuiKey::Char('r') | TuiKey::Char('R') => TuiAction::RefreshNow,
        #[cfg(any(unix, test))]
        TuiKey::Ignored => TuiAction::None,
        TuiKey::CtrlC | TuiKey::Char(_) => TuiAction::None,
    }
}

pub fn run_tui(interval_ms: u64, ssh_mgr: Arc<SshManager>, probe_ssh: bool) {
    let guard = RawTermGuard::enter();
    if !guard.active {
        eprintln!("ncue tui: requires an interactive terminal (use `ncue once`, `ncue top`, or `ncue json`)");
        std::process::exit(2);
    }

    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    if probe_ssh {
        ssh_mgr.probe_all_async();
    } else {
        ssh_mgr.probe_active_async();
    }
    thread::sleep(Duration::from_millis(120));

    let mut state = TuiState::default();
    #[cfg(unix)]
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut last_sample = Instant::now() - Duration::from_secs(10);
    let mut last_snap: Option<DashboardSnapshot> = None;
    let mut need_sample = true;
    let mut need_redraw = false;
    #[cfg(unix)]
    let mut key_buf = [0u8; 8];

    loop {
        #[cfg(unix)]
        let resized = RESIZE_FLAG.swap(false, Ordering::AcqRel);
        #[cfg(not(unix))]
        let resized = false;

        let due = !state.paused && last_sample.elapsed() >= Duration::from_millis(interval_ms);
        if need_sample || due {
            ssh_mgr.refresh_discovery();
            let (gpus, gpu_pid_mem) = gpu.sample();
            let local = proc.sample(&gpu_pid_mem);
            let snap = DashboardSnapshot {
                timestamp_ms: 0,
                interval_ms,
                self_rss_kib: self_rss_kib(),
                local,
                gpus,
                nodes: ssh_mgr.snapshot_list(),
            };
            let (cols, rows) = term_size();
            let frame = render_tui_frame_sized(&snap, &mut state, true, true, cols, rows);
            let _ = write!(stdout, "\x1b[H\x1b[2J{frame}");
            let _ = stdout.flush();
            last_snap = Some(snap);
            last_sample = Instant::now();
            need_sample = false;
            need_redraw = false;
        } else if resized || need_redraw {
            if let Some(ref snap) = last_snap {
                let (cols, rows) = term_size();
                let frame = render_tui_frame_sized(snap, &mut state, true, true, cols, rows);
                let _ = write!(stdout, "\x1b[H\x1b[2J{frame}");
                let _ = stdout.flush();
            }
            need_redraw = false;
        }

        let key_opt: Option<TuiKey> = {
            #[cfg(unix)]
            {
                match stdin.read(&mut key_buf) {
                    Ok(n) if n > 0 => parse_tui_key(&key_buf[..n]),
                    _ => None,
                }
            }
            #[cfg(windows)]
            {
                let k = win_term::poll_key();
                if k.is_none() {
                    thread::sleep(Duration::from_millis(40));
                }
                k
            }
        };

        if let Some(k) = key_opt {
            match handle_tui_key(&mut state, k, last_snap.as_ref()) {
                TuiAction::Quit => break,
                TuiAction::Redraw => need_redraw = true,
                TuiAction::ProbeSsh => {
                    ssh_mgr.refresh_discovery();
                    ssh_mgr.probe_all_async();
                    need_sample = true;
                }
                TuiAction::RefreshNow => {
                    ssh_mgr.refresh_discovery();
                    ssh_mgr.probe_all_async();
                    need_sample = true;
                }
                TuiAction::None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procfs::{LocalSnapshot, MemInfo};

    fn strip_ansi(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for ch in chars.by_ref() {
                    if ch.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_proc(
        pid: u32,
        ppid: u32,
        comm: &str,
        cmdline: &str,
        cwd: &str,
        rss_kib: u64,
        cpu_pct: f64,
        gpu_mib: u64,
        gpu_kind: &str,
    ) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            user: "alice".into(),
            comm: comm.into(),
            cmdline: cmdline.into(),
            cwd: cwd.into(),
            state: 'S',
            threads: 1,
            rss_kib,
            pss_kib: None,
            swap_kib: 0,
            mem_pct: (rss_kib as f64 / (16.0 * 1024.0 * 1024.0)) * 100.0,
            cpu_pct,
            gpu_mem_mib: gpu_mib,
            gpu_kind: gpu_kind.into(),
            gpu_devs: if gpu_mib > 0 { "G0".into() } else { String::new() },
        }
    }

    fn mk_snap(processes: Vec<ProcessInfo>) -> DashboardSnapshot {
        DashboardSnapshot {
            timestamp_ms: 1,
            interval_ms: 1000,
            self_rss_kib: 2048,
            local: LocalSnapshot {
                hostname: "testbox".into(),
                kernel: "6.8".into(),
                cpu_model: String::new(),
                uptime_sec: 100,
                load_1: 0.2,
                load_5: 0.2,
                load_15: 0.2,
                cpu_total_pct: 12.5,
                cpu_cores_pct: vec![12.5; 4],
                mem: MemInfo {
                    total_kib: 16 * 1024 * 1024,
                    used_kib: 4 * 1024 * 1024,
                    available_kib: 12 * 1024 * 1024,
                    cached_kib: 0,
                    buffers_kib: 0,
                    swap_total_kib: 0,
                    swap_used_kib: 0,
                },
                proc_total: processes.len() as u32,
                proc_running: 1,
                command_groups: Vec::new(),
                processes,
                storage: Vec::new(),
            },
            gpus: Vec::new(),
            nodes: Vec::new(),
        }
    }

    #[test]
    fn tui_key_parser_distinguishes_arrows_from_bare_esc() {
        assert_eq!(parse_tui_key(&[0x1b]), Some(TuiKey::Esc));
        assert_eq!(parse_tui_key(b"\x1b[A"), Some(TuiKey::Up));
        assert_eq!(parse_tui_key(b"\x1b[B"), Some(TuiKey::Down));
        assert_eq!(parse_tui_key(b"\x1b[5~"), Some(TuiKey::PageUp));
        assert_eq!(parse_tui_key(b"\x1b[6~"), Some(TuiKey::PageDown));
        assert_eq!(parse_tui_key(b"\x1b[<64;10;10M"), Some(TuiKey::Ignored));
        assert_eq!(parse_tui_key(b"q"), Some(TuiKey::Char('q')));
        assert_eq!(parse_tui_key(b"\r"), Some(TuiKey::Enter));
        assert_eq!(parse_tui_key(b"\x7f"), Some(TuiKey::Backspace));
        assert_eq!(parse_tui_key(&[0x03]), Some(TuiKey::CtrlC));
        assert_eq!(parse_tui_key("한".as_bytes()), Some(TuiKey::Char('한')));
    }

    #[test]
    fn search_filters_by_comm_cmdline_cwd_and_pid_and_esc_unwinds() {
        let snap = mk_snap(vec![
            mk_proc(101, 1, "python", "python train.py --lr 1e-3", "/work/vision_exp", 500_000, 20.0, 2048, "C"),
            mk_proc(202, 1, "chrome", "chrome --type=browser", "/home/alice", 800_000, 5.0, 256, "G"),
            mk_proc(303, 1, "cargo", "cargo build --release", "/work/ncue", 200_000, 50.0, 0, ""),
        ]);
        let mut st = TuiState::default();

        // Enter search mode with '/'
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap)), TuiAction::Redraw);
        assert!(st.search_active);

        // Type "VISION_EXP" (matches cwd case-insensitively)
        for ch in "VISION_EXP".chars() {
            assert_eq!(handle_tui_key(&mut st, TuiKey::Char(ch), Some(&snap)), TuiAction::Redraw);
        }
        assert_eq!(st.search_query, "VISION_EXP");

        // Commit with Enter (keeps query, exits search_active)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Enter, Some(&snap)), TuiAction::Redraw);
        assert!(!st.search_active);
        assert_eq!(st.search_query, "VISION_EXP");

        let frame = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(frame.contains("FILTER: /VISION_EXP"), "frame: {frame}");
        assert!(frame.contains("train.py"), "frame: {frame}");
        assert!(!frame.contains("chrome"), "frame: {frame}");
        assert!(!frame.contains("cargo"), "frame: {frame}");

        // Backspace outside search clears committed filter
        assert_eq!(handle_tui_key(&mut st, TuiKey::Backspace, Some(&snap)), TuiAction::Redraw);
        assert!(st.search_query.is_empty());

        // Search by cmdline flag, then cancel with Esc (does NOT quit TUI)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap)), TuiAction::Redraw);
        for ch in "--release".chars() {
            handle_tui_key(&mut st, TuiKey::Char(ch), Some(&snap));
        }
        let active_frame = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(active_frame.contains("SEARCH: /--release_"));
        assert!(active_frame.contains("cargo build --release"));
        assert!(!active_frame.contains("train.py"));

        // Esc cancels active search without quitting
        assert_eq!(handle_tui_key(&mut st, TuiKey::Esc, Some(&snap)), TuiAction::Redraw);
        assert!(!st.search_active);
        assert!(st.search_query.is_empty());

        // Search by PID and verify 48-char cap
        handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap));
        for ch in "202".chars() {
            handle_tui_key(&mut st, TuiKey::Char(ch), Some(&snap));
        }
        handle_tui_key(&mut st, TuiKey::Enter, Some(&snap));
        let pid_frame = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(pid_frame.contains("chrome"), "pid_frame: {pid_frame}");
        assert!(!pid_frame.contains("train.py"), "pid_frame: {pid_frame}");
        handle_tui_key(&mut st, TuiKey::Backspace, Some(&snap));
        handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap));
        for _ in 0..60 {
            handle_tui_key(&mut st, TuiKey::Char('a'), Some(&snap));
        }
        assert_eq!(st.search_query.chars().count(), MAX_SEARCH_CHARS);
        handle_tui_key(&mut st, TuiKey::Esc, Some(&snap));

        // Esc outside search/help quits TUI immediately
        assert_eq!(handle_tui_key(&mut st, TuiKey::Esc, Some(&snap)), TuiAction::Quit);
    }

    #[test]
    fn tree_toggle_expand_all_and_enter_row_toggle() {
        let snap = mk_snap(vec![
            mk_proc(100, 1, "chrome", "chrome --root", "/home/alice", 200_000, 4.0, 100, "G"),
            mk_proc(101, 100, "chrome", "chrome --renderer", "/home/alice", 500_000, 10.0, 900, "C+G"),
            mk_proc(200, 1, "python", "python train.py", "/work", 100_000, 2.0, 4096, "C"),
        ]);
        let mut st = TuiState::default();
        assert!(!st.tree_mode);

        // Press 't' to enter tree view (collapsed by default)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('t'), Some(&snap)), TuiAction::Redraw);
        assert!(st.tree_mode);
        let collapsed = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(collapsed.contains("PROCESS TREE"), "collapsed: {collapsed}");
        assert!(collapsed.contains("[+] chrome (+1)"), "collapsed: {collapsed}");
        assert!(!collapsed.contains("--renderer"), "collapsed: {collapsed}");

        // Move selection down to chrome (row 1, since python has 4096M GPU > chrome subtree)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Down, Some(&snap)), TuiAction::Redraw);
        assert_eq!(st.selected_row, 1);

        // Press Enter to expand selected parent row (chrome pid 100)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Enter, Some(&snap)), TuiAction::Redraw);
        let expanded_one = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(expanded_one.contains("[-] chrome --root"), "expanded_one: {expanded_one}");
        assert!(expanded_one.contains("`-chrome --renderer"), "expanded_one: {expanded_one}");

        // Press Enter again to collapse chrome back
        assert_eq!(handle_tui_key(&mut st, TuiKey::Enter, Some(&snap)), TuiAction::Redraw);
        let collapsed_again = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(collapsed_again.contains("[+] chrome (+1)"));
        assert!(!collapsed_again.contains("--renderer"));

        // Press 'e' to expand all, then 'e' again to collapse all
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('e'), Some(&snap)), TuiAction::Redraw);
        assert!(st.expand_all);
        let exp_all = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(exp_all.contains("`-chrome --renderer"));

        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('e'), Some(&snap)), TuiAction::Redraw);
        assert!(!st.expand_all);
        let col_all = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(!col_all.contains("--renderer"));
    }

    #[test]
    fn pid_sort_orders_ascending_and_space_toggles_pause() {
        let snap = mk_snap(vec![
            mk_proc(500, 1, "bigmem", "bigmem", "/tmp", 900_000, 1.0, 0, ""),
            mk_proc(42, 1, "lowpid", "lowpid", "/tmp", 10_000, 1.0, 0, ""),
            mk_proc(250, 1, "midpid", "midpid", "/tmp", 50_000, 1.0, 0, ""),
        ]);
        let mut st = TuiState::default();

        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('p'), Some(&snap)), TuiAction::Redraw);
        assert_eq!(st.sort, SortBy::Pid);
        let frame = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(frame.contains("PROCESSES (by PID)"), "frame: {frame}");
        let pos_42 = frame.find("lowpid").unwrap();
        let pos_250 = frame.find("midpid").unwrap();
        let pos_500 = frame.find("bigmem").unwrap();
        assert!(pos_42 < pos_250 && pos_250 < pos_500);

        // Space toggles pause without conflicting with 'p' (PID sort)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char(' '), Some(&snap)), TuiAction::Redraw);
        assert!(st.paused);
        let paused_frame = render_tui_frame_sized(&snap, &mut st, false, true, 100, 30);
        assert!(paused_frame.contains("[PAUSED]"));
    }

    #[test]
    fn help_overlay_fits_80x24_and_esc_dismisses_before_quit() {
        let snap = mk_snap(vec![mk_proc(10, 1, "init", "init", "/", 1024, 0.1, 0, "")]);
        let mut st = TuiState::default();

        // Open help with '?'
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('?'), Some(&snap)), TuiAction::Redraw);
        assert!(st.show_help);

        let help_ansi = render_tui_frame_sized(&snap, &mut st, true, true, 80, 24);
        let help_plain = strip_ansi(&help_ansi);
        let lines: Vec<&str> = help_plain.lines().collect();
        assert!(lines.len() <= 24, "help height {} > 24:\n{help_plain}", lines.len());
        for (i, line) in lines.iter().enumerate() {
            assert!(
                line.chars().count() <= 80,
                "help line {i} width {} > 80: {line}",
                line.chars().count()
            );
        }
        assert!(help_plain.contains("Inline search"));
        assert!(help_plain.contains("FLAT <-> TREE"));
        assert!(help_plain.contains("Storage (df) view"));
        assert!(help_plain.contains("m / c / g / p"));
        assert!(help_plain.contains("Space"));

        // Esc closes help instead of quitting
        assert_eq!(handle_tui_key(&mut st, TuiKey::Esc, Some(&snap)), TuiAction::Redraw);
        assert!(!st.show_help);

        // Open help with 'h', close with 'q' without quitting
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('h'), Some(&snap)), TuiAction::Redraw);
        assert!(st.show_help);
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('q'), Some(&snap)), TuiAction::Redraw);
        assert!(!st.show_help);

        // Next Esc quits immediately
        assert_eq!(handle_tui_key(&mut st, TuiKey::Esc, Some(&snap)), TuiAction::Quit);
    }

    #[test]
    fn renders_multi_gpu_summary_offline_cpu_and_80col_hint() {
        use crate::ssh::RemoteNodeSnapshot;

        let make_gpu = |idx: u32, used: u64, total: u64| GpuInfo {
            index: idx,
            name: format!("RTX-{idx}"),
            util_pct: 50,
            mem_util_pct: 50,
            mem_used_mib: used,
            mem_total_mib: total,
            temp_c: 60,
            power_w: 150.0,
            power_limit_w: 350.0,
            fan_pct: Some(40),
            processes: Vec::new(),
        };

        let online_node = RemoteNodeSnapshot {
            alias: "gpu-box".into(),
            target: "gpu-box".into(),
            jump_host: None,
            user: None,
            source: "config".into(),
            active_sessions: 1,
            status: "online".into(),
            latency_ms: 12,
            hostname: "gpu-box".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            kernel: "6.8".into(),
            cpu_model: String::new(),
            uptime_sec: 3600,
            load_1: 1.0,
            load_5: 1.0,
            load_15: 1.0,
            cpu_pct: 25.0,
            cpu_count: 32,
            mem_used_kib: 8 * 1024 * 1024,
            mem_total_kib: 64 * 1024 * 1024,
            mem_available_kib: 56 * 1024 * 1024,
            mem_cached_kib: 0,
            swap_used_kib: 0,
            swap_total_kib: 0,
            proc_total: 10,
            proc_running: 1,
            gpus: vec![make_gpu(0, 10000, 24576), make_gpu(1, 12000, 24576)],
            slurm: None,
            command_groups: Vec::new(),
            processes: Vec::new(),
            top_procs: Vec::new(),
            storage: Vec::new(),
            error: None,
            updated_ms: 1,
        };
        let mut offline_node = online_node.clone();
        offline_node.alias = "down-box".into();
        offline_node.status = "offline".into();
        offline_node.cpu_pct = 0.0;
        offline_node.mem_total_kib = 0;
        offline_node.gpus.clear();

        let snap = DashboardSnapshot {
            timestamp_ms: 1,
            interval_ms: 1000,
            self_rss_kib: 2048,
            local: LocalSnapshot {
                hostname: "local".into(),
                kernel: "6.8".into(),
                cpu_model: String::new(),
                uptime_sec: 100,
                load_1: 0.1,
                load_5: 0.1,
                load_15: 0.1,
                cpu_total_pct: 5.0,
                cpu_cores_pct: vec![5.0],
                mem: MemInfo {
                    total_kib: 16 * 1024 * 1024,
                    used_kib: 4 * 1024 * 1024,
                    available_kib: 12 * 1024 * 1024,
                    cached_kib: 0,
                    buffers_kib: 0,
                    swap_total_kib: 0,
                    swap_used_kib: 0,
                },
                proc_total: 1,
                proc_running: 1,
                command_groups: Vec::new(),
                processes: Vec::new(),
                storage: Vec::new(),
            },
            gpus: vec![make_gpu(0, 1000, 8192)],
            nodes: vec![online_node, offline_node],
        };

        // 1. Multi-GPU aggregation & offline --% in render_snapshot_ext
        let tui_out = render_snapshot_ext(&snap, SortBy::Mem, false, true, 0);
        assert!(tui_out.contains("2× 22000/49152M"), "tui_out: {tui_out}");
        let down_line = tui_out.lines().find(|l| l.starts_with("down-box")).unwrap();
        assert!(down_line.contains("--%"), "down_line: {down_line}");
        assert!(!down_line.contains("0.0%"), "down_line: {down_line}");
        // Interactive hint line fits within 80 columns
        let hint_line = tui_out.lines().find(|l| l.contains("[q/Esc]")).unwrap();
        assert!(hint_line.chars().count() <= 80, "hint len {}: {hint_line}", hint_line.chars().count());

        // Non-interactive render_snapshot has no interactive hints
        let once_out = render_snapshot(&snap, SortBy::Mem, false);
        assert!(!once_out.contains("[q/Esc]"));
        assert!(!once_out.contains("[?]help"));

        // 2. Multi-GPU aggregation & offline --% in render_ssh_cli
        let ssh_out = render_ssh_cli(&snap, None);
        assert!(ssh_out.contains("2× 22000/49152M"), "ssh_out: {ssh_out}");
        let ssh_down = ssh_out.lines().find(|l| l.starts_with("down-box")).unwrap();
        assert!(ssh_down.contains("--%"), "ssh_down: {ssh_down}");
        assert!(!ssh_down.contains("0.0%"), "ssh_down: {ssh_down}");

        // 3. Consistent M formatting (no mixed MiB)
        let gpu_out = render_gpu_cli(&snap);
        assert!(gpu_out.contains("1000/8192M"));
        assert!(!gpu_out.contains("MiB"));
    }

    #[test]
    fn storage_view_toggles_filters_scrolls_formats_tib_and_fits_80x24() {
        let tib = 1024_u64 * 1024 * 1024;
        let gib = 1024_u64 * 1024;
        assert_eq!(fmt_kib(15 * tib), "15.0T");
        assert_eq!(fmt_kib((3.7 * tib as f64).round() as u64), "3.7T");
        assert_eq!(fmt_kib(512 * gib), "512.0G");
        assert_eq!(fmt_kib(256 * 1024), "256M");
        assert_eq!(fmt_kib(512), "512K");

        let mk_mount = |mount: &str, source: &str, fs_type: &str, total_kib: u64, used_kib: u64, avail_kib: u64, used_pct: f32| {
            StorageMount {
                mount: mount.into(),
                source: source.into(),
                fs_type: fs_type.into(),
                total_kib,
                used_kib,
                avail_kib,
                used_pct,
            }
        };

        let mut snap = mk_snap(vec![
            mk_proc(101, 1, "cargo", "cargo test", "/data", 200_000, 10.0, 0, ""),
        ]);
        snap.local.storage = vec![
            mk_mount("/", "/dev/nvme0n1p2", "ext4", 500 * gib, 300 * gib, 180 * gib, 62.5),
            mk_mount("/data", "/dev/sda1", "ext4", 15 * tib, 11 * tib, 4 * tib, 73.3),
            mk_mount("/ssd2", "/dev/nvme1n1p1", "xfs", (3.7 * tib as f64).round() as u64, (3.2 * tib as f64).round() as u64, (0.5 * tib as f64).round() as u64, 86.5),
            mk_mount("/boot/efi", "/dev/nvme0n1p1", "vfat", gib, 140 * 1024, 884 * 1024, 14.0),
            mk_mount("/mnt/backup1", "/dev/sdb1", "ext4", 4 * tib, tib, 3 * tib, 25.0),
            mk_mount("/mnt/backup2", "/dev/sdc1", "ext4", 4 * tib, 2 * tib, 2 * tib, 50.0),
            mk_mount("/home/alice/gdrive", "gdrive:", "fuse.rclone", 2 * tib, 2 * gib, 2 * tib, 0.1),
            mk_mount("/mnt/very/long/network/sharepoint/mountpoint", "//nas/archive", "cifs", 8 * tib, 6 * tib, 2 * tib, 75.0),
        ];

        let mut st = TuiState::default();
        assert!(!st.show_storage);

        // Press 'd' to toggle into Storage view
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('d'), Some(&snap)), TuiAction::Redraw);
        assert!(st.show_storage);

        // Render at 80x24 with ANSI colors and verify columns, TiB, colors, range tag, and <=80 width
        let frame_ansi = render_tui_frame_sized(&snap, &mut st, true, true, 80, 24);
        let frame_plain = strip_ansi(&frame_ansi);
        assert!(frame_plain.contains("STORAGE (df) (8 mounts) [1-6/8]"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("MOUNT"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("TYPE"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("USED"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("AVAIL"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("TOTAL"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("USE%"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("15.0T"), "frame:\n{frame_plain}");
        assert!(frame_plain.contains("3.7T"), "frame:\n{frame_plain}");
        // Color-coded progress thresholds: <70% green, 70-85% yellow, >=85% red
        assert!(frame_ansi.contains("\x1b[32m 62.5%"), "expected green <70%");
        assert!(frame_ansi.contains("\x1b[33m 73.3%"), "expected yellow 70-85%");
        assert!(frame_ansi.contains("\x1b[31m 86.5%"), "expected red >=85%");

        // Hint line contains [d]isk and fits <=80 cols; every Storage section line fits <=80 cols
        let hint_line = frame_plain.lines().find(|l| l.contains("[q/Esc]")).unwrap();
        assert!(hint_line.contains("[d]isk"), "hint: {hint_line}");
        assert!(hint_line.chars().count() <= 80, "hint len {}: {hint_line}", hint_line.chars().count());
        let storage_idx = frame_plain
            .lines()
            .position(|l| l.starts_with("STORAGE (df)"))
            .expect("STORAGE header");
        for (i, line) in frame_plain.lines().skip(storage_idx).enumerate() {
            assert!(
                line.chars().count() <= 80,
                "storage line {i} width {} > 80: {line}",
                line.chars().count()
            );
        }

        // Scroll down with PgDn / Up and verify range tag advances and clips at <=80 cols
        assert_eq!(handle_tui_key(&mut st, TuiKey::PageDown, Some(&snap)), TuiAction::Redraw);
        assert_eq!(st.selected_row, 7);
        let scrolled = strip_ansi(&render_tui_frame_sized(&snap, &mut st, false, true, 80, 24));
        assert!(scrolled.contains("[3-8/8]"), "scrolled:\n{scrolled}");
        assert!(scrolled.contains("fuse.rclon"), "scrolled:\n{scrolled}");
        let scrolled_idx = scrolled
            .lines()
            .position(|l| l.starts_with("STORAGE (df)"))
            .expect("STORAGE header");
        for (i, line) in scrolled.lines().skip(scrolled_idx).enumerate() {
            assert!(
                line.chars().count() <= 80,
                "scrolled storage line {i} width {} > 80: {line}",
                line.chars().count()
            );
        }
        assert_eq!(handle_tui_key(&mut st, TuiKey::Up, Some(&snap)), TuiAction::Redraw);
        assert_eq!(st.selected_row, 6);
        assert_eq!(handle_tui_key(&mut st, TuiKey::PageUp, Some(&snap)), TuiAction::Redraw);
        assert_eq!(st.selected_row, 0);

        // Filter storage mounts with '/' by fs_type, source, and mount (case-insensitive)
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap)), TuiAction::Redraw);
        for ch in "RCLONE".chars() {
            handle_tui_key(&mut st, TuiKey::Char(ch), Some(&snap));
        }
        handle_tui_key(&mut st, TuiKey::Enter, Some(&snap));
        let filtered_fs = render_tui_frame_sized(&snap, &mut st, false, true, 80, 24);
        assert!(filtered_fs.contains("STORAGE (df) (1 mount)"), "filtered_fs:\n{filtered_fs}");
        assert!(filtered_fs.contains("FILTER: /RCLONE"), "filtered_fs:\n{filtered_fs}");
        assert!(filtered_fs.contains("/home/alice/gdrive"), "filtered_fs:\n{filtered_fs}");
        assert!(!filtered_fs.contains("/data"), "filtered_fs:\n{filtered_fs}");

        // Clear filter and filter by source device
        handle_tui_key(&mut st, TuiKey::Backspace, Some(&snap));
        handle_tui_key(&mut st, TuiKey::Char('/'), Some(&snap));
        for ch in "SDA1".chars() {
            handle_tui_key(&mut st, TuiKey::Char(ch), Some(&snap));
        }
        handle_tui_key(&mut st, TuiKey::Enter, Some(&snap));
        let filtered_src = render_tui_frame_sized(&snap, &mut st, false, true, 80, 24);
        assert!(filtered_src.contains("STORAGE (df) (1 mount)"), "filtered_src:\n{filtered_src}");
        assert!(filtered_src.contains("/data"), "filtered_src:\n{filtered_src}");
        assert!(!filtered_src.contains("/ssd2"), "filtered_src:\n{filtered_src}");
        handle_tui_key(&mut st, TuiKey::Backspace, Some(&snap));

        // Pressing 'd' again returns to Process view
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('d'), Some(&snap)), TuiAction::Redraw);
        assert!(!st.show_storage);
        let back_proc = render_tui_frame_sized(&snap, &mut st, false, true, 80, 24);
        assert!(back_proc.contains("PROCESSES (by"), "back_proc:\n{back_proc}");

        // Pressing 'd' then 't' also returns to Process view
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('d'), Some(&snap)), TuiAction::Redraw);
        assert!(st.show_storage);
        assert_eq!(handle_tui_key(&mut st, TuiKey::Char('t'), Some(&snap)), TuiAction::Redraw);
        assert!(!st.show_storage);
    }
}
