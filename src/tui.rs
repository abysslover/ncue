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
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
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
                    _ => {}
                }
                if rec.key.u_char > 0 {
                    let b = (rec.key.u_char & 0xff) as u8;
                    return Some(if b == 27 {
                        super::TuiKey::Esc
                    } else {
                        super::TuiKey::Char(b)
                    });
                }
            }
        }
        None
    }
}

#[cfg(windows)]
use win_term::RawTermGuard;

#[derive(Clone, Copy)]
pub enum SortBy {
    Mem,
    Cpu,
    Gpu,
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
    if kib >= 1024 * 1024 {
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
    let (cols, rows) = term_size();
    let mut out = String::with_capacity(4096);
    let (b, dim, grn, yel, red, cyn, rst) = if color {
        (
            "\x1b[1m",
            "\x1b[2m",
            "\x1b[32m",
            "\x1b[33m",
            "\x1b[31m",
            "\x1b[36m",
            "\x1b[0m",
        )
    } else {
        ("", "", "", "", "", "", "")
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

    let _ = writeln!(
        out,
        "{b}{cyn}ncue{rst} {b}{}{rst}  {dim}up {}  load {:.2} {:.2} {:.2}  tasks {} ({} run)  self RSS {:.2}M{rst}",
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
            "\n{b}TOP MEMORY (HOST|GPU){rst}  {dim}[m]em [c]pu [g]pu [p]robe [r]efresh Up/Dn [q/Esc]{rst}"
        );
    } else {
        let _ = writeln!(
            out,
            "\n{b}TOP MEMORY COMMANDS (HOST | GPU){rst}  {dim}C=Compute G=Graphics{rst}"
        );
    }
    let _ = writeln!(
        out,
        "{dim}COMMAND          CNT     HOST  MEM% |   GPU (TYPE)    CPU%  SAMPLE{rst}"
    );
    let max_sample = cols.saturating_sub(62).max(16);
    let grp_limit = if compact { 4 } else { 8 };
    for g in l.command_groups.iter().take(grp_limit) {
        let sample: String = g.sample_cmd.chars().take(max_sample).collect();
        let gpu_col = if g.gpu_mem_mib > 0 {
            let kind = if g.gpu_kind.is_empty() {
                fmt_mib(g.gpu_mem_mib)
            } else if g.gpu_devs.is_empty() {
                format!("{} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind)
            } else {
                format!("{} {} {}", fmt_mib(g.gpu_mem_mib), g.gpu_kind, g.gpu_devs)
            };
            kind
        } else {
            "-".to_string()
        };
        let _ = writeln!(
            out,
            "{:<16} {:>3}  {:>7} {:>4.1}% | {:>12}  {:>5.1}%  {dim}{}{rst}",
            g.name.chars().take(16).collect::<String>(),
            g.count,
            fmt_kib(g.rss_kib),
            g.mem_pct,
            gpu_col,
            g.cpu_pct,
            sample
        );
    }

    // Process table
    let mut procs = l.processes.clone();
    match sort {
        SortBy::Mem => procs.sort_by(|a, b| {
            let ta = a.rss_kib.saturating_add(a.gpu_mem_mib.saturating_mul(1024));
            let tb = b.rss_kib.saturating_add(b.gpu_mem_mib.saturating_mul(1024));
            tb.cmp(&ta)
        }),
        SortBy::Cpu => procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct)),
        SortBy::Gpu => procs.sort_by(|a, b| b.gpu_mem_mib.cmp(&a.gpu_mem_mib).then_with(|| b.rss_kib.cmp(&a.rss_kib))),
    }
    let sort_lbl = match sort {
        SortBy::Mem => "HOST+GPU MEM",
        SortBy::Cpu => "CPU",
        SortBy::Gpu => "GPU",
    };
    let _ = writeln!(out, "\n{b}PROCESSES (by {sort_lbl}){rst}");
    let _ = writeln!(
        out,
        "{dim}    PID USER          HOST  MEM% |  GPU(TYPE)   CPU%  COMMAND{rst}"
    );
    let ssh_cap = if compact { 3 } else { 8 };
    let reserved = 14 + grp_limit + snap.gpus.len() + if snap.nodes.is_empty() { 0 } else { 3 + snap.nodes.len().min(ssh_cap) };
    let proc_rows = rows.saturating_sub(reserved).clamp(4, 20);
    let max_scroll = procs.len().saturating_sub(proc_rows);
    let scroll = proc_scroll.min(max_scroll);
    let max_cmd = cols.saturating_sub(58).max(16);
    for p in procs.iter().skip(scroll).take(proc_rows) {
        let cmd: String = p.cmdline.chars().take(max_cmd).collect();
        let gpu_col = if p.gpu_mem_mib > 0 {
            if p.gpu_kind.is_empty() {
                fmt_mib(p.gpu_mem_mib)
            } else {
                format!("{} {}", fmt_mib(p.gpu_mem_mib), p.gpu_kind)
            }
        } else {
            "-".to_string()
        };
        let _ = writeln!(
            out,
            "{:>7} {:<10} {:>7} {:>4.1}% | {:>10} {:>5.1}%  {}",
            p.pid,
            p.user.chars().take(10).collect::<String>(),
            fmt_kib(p.rss_kib),
            p.mem_pct,
            gpu_col,
            p.cpu_pct,
            cmd
        );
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
    let _ = writeln!(out, "\nTOP MEMORY COMMANDS (HOST | GPU)  [C=Compute, G=Graphics, C+G=Both]");
    let _ = writeln!(
        out,
        "COMMAND          CNT     HOST  MEM% |    GPU (TYPE)    CPU%  SAMPLE"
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
            fmt_kib(g.rss_kib),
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
    Char(u8),
    Esc,
    Up,
    Down,
    PageUp,
    PageDown,
    #[cfg(any(unix, test))]
    Ignored,
}

#[cfg(any(unix, test))]
fn parse_tui_key(buf: &[u8]) -> Option<TuiKey> {
    if buf.is_empty() {
        return None;
    }
    if buf[0] == 0x1b {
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
        return Some(TuiKey::Ignored);
    }
    Some(TuiKey::Char(buf[0]))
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

    let mut sort = SortBy::Mem;
    let mut proc_scroll: usize = 0;
    #[cfg(unix)]
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut last_draw = Instant::now() - Duration::from_secs(10);
    let mut last_snap: Option<DashboardSnapshot> = None;
    #[cfg(unix)]
    let mut key_buf = [0u8; 8];

    loop {
        #[cfg(unix)]
        let resized = RESIZE_FLAG.swap(false, Ordering::AcqRel);
        #[cfg(not(unix))]
        let resized = false;

        if last_draw.elapsed() >= Duration::from_millis(interval_ms) {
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
            let frame = render_snapshot_ext(&snap, sort, true, true, proc_scroll);
            let _ = write!(stdout, "\x1b[H\x1b[2J{frame}");
            let _ = stdout.flush();
            last_snap = Some(snap);
            last_draw = Instant::now();
        } else if resized {
            if let Some(ref snap) = last_snap {
                let frame = render_snapshot_ext(snap, sort, true, true, proc_scroll);
                let _ = write!(stdout, "\x1b[H\x1b[2J{frame}");
                let _ = stdout.flush();
            }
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
            match k {
                TuiKey::Esc | TuiKey::Char(b'q') | TuiKey::Char(b'Q') | TuiKey::Char(3) => break,
                TuiKey::Up => {
                    proc_scroll = proc_scroll.saturating_sub(1);
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Down => {
                    proc_scroll = proc_scroll.saturating_add(1);
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::PageUp => {
                    proc_scroll = proc_scroll.saturating_sub(8);
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::PageDown => {
                    proc_scroll = proc_scroll.saturating_add(8);
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Char(b'm') | TuiKey::Char(b'M') => {
                    sort = SortBy::Mem;
                    proc_scroll = 0;
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Char(b'c') | TuiKey::Char(b'C') => {
                    sort = SortBy::Cpu;
                    proc_scroll = 0;
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Char(b'g') | TuiKey::Char(b'G') => {
                    sort = SortBy::Gpu;
                    proc_scroll = 0;
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Char(b'p') | TuiKey::Char(b'P') => {
                    ssh_mgr.probe_all_async();
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                TuiKey::Char(b'r') | TuiKey::Char(b'R') => {
                    last_draw = Instant::now() - Duration::from_secs(10);
                }
                #[cfg(any(unix, test))]
                TuiKey::Ignored => {}
                TuiKey::Char(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_key_parser_distinguishes_arrows_from_bare_esc() {
        assert_eq!(parse_tui_key(&[0x1b]), Some(TuiKey::Esc));
        assert_eq!(parse_tui_key(b"\x1b[A"), Some(TuiKey::Up));
        assert_eq!(parse_tui_key(b"\x1b[B"), Some(TuiKey::Down));
        assert_eq!(parse_tui_key(b"\x1b[5~"), Some(TuiKey::PageUp));
        assert_eq!(parse_tui_key(b"\x1b[6~"), Some(TuiKey::PageDown));
        assert_eq!(parse_tui_key(b"\x1b[<64;10;10M"), Some(TuiKey::Ignored));
        assert_eq!(parse_tui_key(b"q"), Some(TuiKey::Char(b'q')));
    }

    #[test]
    fn renders_multi_gpu_summary_offline_cpu_and_80col_hint() {
        use crate::procfs::{LocalSnapshot, MemInfo};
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
            kernel: "6.8".into(),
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
}
