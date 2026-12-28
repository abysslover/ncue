use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::gpu::GpuCollector;
use crate::procfs::{self_rss_kib, ProcCollector};
use crate::ssh::SshManager;
use crate::DashboardSnapshot;

extern "C" {
    fn isatty(fd: i32) -> i32;
    fn tcgetattr(fd: i32, termios_p: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, optional_actions: i32, termios_p: *const Termios) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

const STDIN_FD: i32 = 0;
const STDOUT_FD: i32 = 1;
const TCSANOW: i32 = 0;
const ICANON: u32 = 0x0002;
const ECHO: u32 = 0x0008;
const VMIN: usize = 6;
const VTIME: usize = 5;
const TIOCGWINSZ: u64 = 0x5413;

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

#[repr(C)]
#[derive(Default)]
struct WinSize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

struct RawTermGuard {
    orig: Termios,
    active: bool,
}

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
                active: false,
            };
        }
        if unsafe { tcgetattr(STDIN_FD, &mut orig) } != 0 {
            return Self {
                orig,
                active: false,
            };
        }
        let mut raw = orig;
        raw.c_lflag &= !(ICANON | ECHO);
        raw.c_cc[VMIN] = 0;
        raw.c_cc[VTIME] = 1; // 100ms non-blocking poll
        let _ = unsafe { tcsetattr(STDIN_FD, TCSANOW, &raw) };
        let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l");
        let _ = io::stdout().flush();
        Self { orig, active: true }
    }
}

impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = unsafe { tcsetattr(STDIN_FD, TCSANOW, &self.orig) };
            let _ = io::stdout().write_all(b"\x1b[?25h\x1b[?1049l");
            let _ = io::stdout().flush();
        }
    }
}

#[derive(Clone, Copy)]
pub enum SortBy {
    Mem,
    Cpu,
    Gpu,
}

fn term_size() -> (usize, usize) {
    let mut ws = WinSize::default();
    if unsafe { ioctl(STDOUT_FD, TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 20 && ws.ws_row > 10 {
        (ws.ws_col as usize, ws.ws_row as usize)
    } else {
        (110, 36)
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

fn bar(pct: f64, width: usize) -> String {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

pub fn render_snapshot(snap: &DashboardSnapshot, sort: SortBy, color: bool) -> String {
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

    // Command memory groups summary
    let _ = writeln!(
        out,
        "\n{b}TOP MEMORY COMMANDS (grouped){rst}  {dim}sort: [m]em [c]pu [g]pu  [p]robe ssh  [q]uit{rst}"
    );
    let _ = writeln!(
        out,
        "{dim}{:<18} {:>4} {:>9} {:>6} {:>7} {:>8}  {}{rst}",
        "COMMAND", "CNT", "RSS", "MEM%", "CPU%", "VRAM", "SAMPLE"
    );
    let max_sample = cols.saturating_sub(62).max(16);
    for g in l.command_groups.iter().take(6) {
        let sample: String = g.sample_cmd.chars().take(max_sample).collect();
        let _ = writeln!(
            out,
            "{:<18} {:>4} {:>9} {:>5.1}% {:>6.1}% {:>7}M  {dim}{}{rst}",
            g.name.chars().take(18).collect::<String>(),
            g.count,
            fmt_kib(g.rss_kib),
            g.mem_pct,
            g.cpu_pct,
            g.gpu_mem_mib,
            sample
        );
    }

    // Process table
    let mut procs = l.processes.clone();
    match sort {
        SortBy::Mem => procs.sort_by(|a, b| b.rss_kib.cmp(&a.rss_kib)),
        SortBy::Cpu => procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct)),
        SortBy::Gpu => procs.sort_by(|a, b| b.gpu_mem_mib.cmp(&a.gpu_mem_mib).then_with(|| b.rss_kib.cmp(&a.rss_kib))),
    }
    let sort_lbl = match sort {
        SortBy::Mem => "MEM",
        SortBy::Cpu => "CPU",
        SortBy::Gpu => "GPU",
    };
    let _ = writeln!(out, "\n{b}PROCESSES (by {sort_lbl}){rst}");
    let _ = writeln!(
        out,
        "{dim}{:>7} {:<10} {:>8} {:>6} {:>6} {:>7}  {}{rst}",
        "PID", "USER", "RSS", "MEM%", "CPU%", "VRAM", "COMMAND"
    );
    let proc_rows = rows.saturating_sub(20 + snap.gpus.len() + snap.nodes.len().min(5)).max(6).min(18);
    let max_cmd = cols.saturating_sub(54).max(16);
    for p in procs.iter().take(proc_rows) {
        let cmd: String = p.cmdline.chars().take(max_cmd).collect();
        let _ = writeln!(
            out,
            "{:>7} {:<10} {:>8} {:>5.1}% {:>5.1}% {:>6}M  {}",
            p.pid,
            p.user.chars().take(10).collect::<String>(),
            fmt_kib(p.rss_kib),
            p.mem_pct,
            p.cpu_pct,
            p.gpu_mem_mib,
            cmd
        );
    }

    if !snap.nodes.is_empty() {
        let _ = writeln!(out, "\n{b}SSH NODES ({} discovered){rst}", snap.nodes.len());
        let _ = writeln!(
            out,
            "{dim}{:<18} {:<8} {:>4} {:>6} {:>13} {:>16}{rst}",
            "ALIAS", "STATUS", "SESS", "CPU%", "MEM", "GPU"
        );
        for n in snap.nodes.iter().take(8) {
            let gpu_summary = if let Some(g) = n.gpus.first() {
                format!("{}% {}/{}M", g.util_pct, g.mem_used_mib, g.mem_total_mib)
            } else {
                "-".to_string()
            };
            let mem_summary = if n.mem_total_kib > 0 {
                format!("{}/{}", fmt_kib(n.mem_used_kib), fmt_kib(n.mem_total_kib))
            } else {
                "-".to_string()
            };
            let _ = writeln!(
                out,
                "{:<18} {:<8} {:>4} {:>5.1}% {:>13} {:>16}",
                n.alias.chars().take(18).collect::<String>(),
                n.status,
                n.active_sessions,
                n.cpu_pct,
                mem_summary,
                gpu_summary
            );
        }
    }

    out
}

pub fn run_tui(interval_ms: u64, ssh_mgr: Arc<SshManager>, probe_ssh: bool) {
    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    if probe_ssh {
        ssh_mgr.probe_all_async();
    } else {
        ssh_mgr.probe_active_async();
    }
    thread::sleep(Duration::from_millis(120));

    let _guard = RawTermGuard::enter();
    let mut sort = SortBy::Mem;
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut last_draw = Instant::now() - Duration::from_secs(10);
    let mut key_buf = [0u8; 4];

    loop {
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
            let frame = render_snapshot(&snap, sort, true);
            let _ = write!(stdout, "\x1b[H\x1b[2J{frame}");
            let _ = stdout.flush();
            last_draw = Instant::now();
        }

        if let Ok(n) = stdin.read(&mut key_buf) {
            if n > 0 {
                match key_buf[0] {
                    b'q' | b'Q' | 3 => break,
                    b'm' | b'M' => {
                        sort = SortBy::Mem;
                        last_draw = Instant::now() - Duration::from_secs(10);
                    }
                    b'c' | b'C' => {
                        sort = SortBy::Cpu;
                        last_draw = Instant::now() - Duration::from_secs(10);
                    }
                    b'g' | b'G' => {
                        sort = SortBy::Gpu;
                        last_draw = Instant::now() - Duration::from_secs(10);
                    }
                    b'p' | b'P' => {
                        ssh_mgr.probe_all_async();
                        last_draw = Instant::now() - Duration::from_secs(10);
                    }
                    b'r' | b'R' => {
                        last_draw = Instant::now() - Duration::from_secs(10);
                    }
                    _ => {}
                }
            }
        }
    }
}
