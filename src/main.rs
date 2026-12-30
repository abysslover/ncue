use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ncue::gpu::GpuCollector;
use ncue::gui;
use ncue::procfs::{self_rss_kib, ProcCollector};
use ncue::server::start_server;
use ncue::ssh::SshManager;
use ncue::tui::{self, SortBy};
#[cfg(windows)]
use ncue::win_gui;
#[cfg(unix)]
use ncue::x11_gui;
use ncue::DashboardSnapshot;

#[cfg(unix)]
extern "C" {
    fn setsid() -> i32;
}

enum Mode {
    Gui,
    Web,
    Tui,
    Top,
    Gpu,
    Ssh(Option<String>),
    Once,
    Json,
}

struct Cli {
    mode: Mode,
    fg: bool,
    bind: String,
    port: u16,
    interval_ms: u64,
    no_open: bool,
    probe_ssh: bool,
    ssh_config: Option<PathBuf>,
    nodes: Vec<String>,
    raw_args: Vec<String>,
}

fn native_gui_label() -> &'static str {
    #[cfg(windows)]
    {
        "native Win32 GUI"
    }
    #[cfg(not(windows))]
    {
        "native X11 GUI"
    }
}

fn print_quick_cli_summary() {
    println!(
        "\
ncue {} (Node + CUE) — top + gpustat + SSH/Slurm multi-node dashboard
  ncue                  Launch {} (detached, non-blocking)
  ncue top              Top memory commands (HOST | GPU split + C/G type)
  ncue gpu              GPU utilization, VRAM & Compute/Graphics processes
  ncue ssh [HOST|H/N]   Inspect SSH nodes, Slurm clusters, or H/N via ProxyJump
  ncue web [--port N]   Start embedded TypeScript web dashboard (:8792)
  ncue tui              Live interactive terminal dashboard
  ncue once | json      One-shot full terminal or JSON snapshot
  ncue help             Full options & flags",
        env!("CARGO_PKG_VERSION"),
        native_gui_label()
    );
}

fn print_help() {
    let gui_lbl = native_gui_label();
    println!(
        "\
ncue {} — Node + CUE (ultra-light {} + Web + CLI top/gpustat/SSH/Slurm dashboard)

COMMANDS:
  ncue                     Launch {} detached & return immediately
  ncue top | mem           Print HOST | GPU split top memory commands & exit
  ncue gpu                 Print gpustat-style GPU + C/G process breakdown & exit
  ncue ssh [HOST|H/N]      Probe & print SSH/Slurm nodes (or H/N via ProxyJump)
  ncue web | --web         Start TypeScript web dashboard (detached by default)
  ncue tui | --tui         Live interactive terminal dashboard
  ncue once | --once       One-shot full terminal snapshot & exit
  ncue json | --json       One-shot JSON snapshot & exit
  ncue version | -V        Show version
  ncue help | -h | --help  Show this help

OPTIONS:
  --fg                     Run GUI or web server in foreground (do not detach)
  --port <N>               HTTP port for web mode (default: 8792)
  --bind <ADDR>            Bind address for web mode (default: 127.0.0.1)
  --interval <MS>          Refresh interval in ms (default: 1000, range: 250..10000)
  --nodes <H1,H2,...>      Extra SSH node aliases to monitor
  --ssh-config <PATH>      Custom SSH config path (default: ~/.ssh/config)
  --probe-ssh              Probe all ~/.ssh/config nodes at startup
  --no-probe-ssh           Skip startup probing of idle ~/.ssh/config nodes
  --no-open                Do not auto-open browser in web mode
  -V, --version            Show version",
        env!("CARGO_PKG_VERSION"),
        gui_lbl,
        gui_lbl
    );
}

fn set_mode(slot: &mut Option<Mode>, next: Mode, label: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("conflicting mode argument `{label}` (specify only one command)"));
    }
    *slot = Some(next);
    Ok(())
}

fn parse_cli() -> Result<Cli, String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let mut mode_opt: Option<Mode> = None;
    let mut ssh_target: Option<String> = None;
    let mut fg = false;
    let mut bind = "127.0.0.1".to_string();
    let mut port: u16 = 8792;
    let mut interval_ms: u64 = 1000;
    let mut no_open = false;
    let mut probe_ssh: Option<bool> = None;
    let mut ssh_config: Option<PathBuf> = None;
    let mut nodes: Vec<String> = Vec::new();

    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        match arg.as_str() {
            "help" | "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "version" | "-V" | "--version" => {
                println!("ncue {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "top" | "mem" => set_mode(&mut mode_opt, Mode::Top, arg)?,
            "gpu" => set_mode(&mut mode_opt, Mode::Gpu, arg)?,
            "ssh" => {
                set_mode(&mut mode_opt, Mode::Ssh(None), arg)?;
            }
            "web" | "--web" => set_mode(&mut mode_opt, Mode::Web, arg)?,
            "tui" | "--tui" => set_mode(&mut mode_opt, Mode::Tui, arg)?,
            "once" | "--once" => set_mode(&mut mode_opt, Mode::Once, arg)?,
            "json" | "--json" => set_mode(&mut mode_opt, Mode::Json, arg)?,
            "--fg" | "--gui-fg" => fg = true,
            "--no-open" => no_open = true,
            "--probe-ssh" => probe_ssh = Some(true),
            "--no-probe-ssh" => probe_ssh = Some(false),
            "--port" => {
                i += 1;
                let v = raw_args.get(i).ok_or("--port requires a value")?;
                port = v.parse().map_err(|_| format!("invalid --port: {v}"))?;
            }
            "--bind" => {
                i += 1;
                bind = raw_args.get(i).ok_or("--bind requires a value")?.clone();
            }
            "--interval" => {
                i += 1;
                let v = raw_args.get(i).ok_or("--interval requires a value")?;
                interval_ms = v.parse().map_err(|_| format!("invalid --interval: {v}"))?;
            }
            "--ssh-config" => {
                i += 1;
                let v = raw_args.get(i).ok_or("--ssh-config requires a path")?;
                ssh_config = Some(PathBuf::from(v));
            }
            "--nodes" => {
                i += 1;
                let v = raw_args
                    .get(i)
                    .ok_or("--nodes requires comma-separated hosts")?;
                for item in v.split(',') {
                    let t = item.trim();
                    if !t.is_empty() {
                        nodes.push(t.to_string());
                    }
                }
            }
            other if !other.starts_with('-') && matches!(mode_opt, Some(Mode::Ssh(_))) && ssh_target.is_none() => {
                ssh_target = Some(other.to_string());
            }
            other => return Err(format!("unknown argument: {other} (try `ncue help`)")),
        }
        i += 1;
    }

    let mode = match mode_opt {
        Some(Mode::Ssh(_)) => Mode::Ssh(ssh_target),
        Some(m) => m,
        None => Mode::Gui,
    };
    let resolved_probe =
        probe_ssh.unwrap_or(matches!(mode, Mode::Gui | Mode::Web | Mode::Ssh(None)));

    Ok(Cli {
        mode,
        fg,
        bind,
        port,
        interval_ms: interval_ms.clamp(250, 10_000),
        no_open,
        probe_ssh: resolved_probe,
        ssh_config,
        nodes,
        raw_args,
    })
}

fn spawn_detached(extra_args: &[&str], passthrough: &[String]) -> Result<Child, String> {
    let exe = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let mut cmd = Command::new(exe);
    for a in passthrough {
        if a != "--fg" && a != "--gui-fg" {
            cmd.arg(a);
        }
    }
    for &a in extra_args {
        cmd.arg(a);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            let _ = setsid();
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        const DETACHED_FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
        cmd.creation_flags(DETACHED_FLAGS);
    }
    cmd.spawn().map_err(|e| format!("spawn failed: {e}"))
}

fn probe_existing_ncue_web(host: &str, port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = format!("{host}:{port}");
    let Ok(mut s) = TcpStream::connect(&addr) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(300)));
    if s.write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 256];
    match s.read(&mut buf) {
        Ok(n) if n > 0 => {
            let text = String::from_utf8_lossy(&buf[..n]);
            text.contains("\"self_rss_kib\"")
        }
        _ => false,
    }
}

fn collect_once(
    interval_ms: u64,
    ssh_mgr: &SshManager,
    probe_all_ssh: bool,
    probe_host: Option<&str>,
    include_ssh: bool,
) -> DashboardSnapshot {
    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    if include_ssh {
        if let Some(h) = probe_host {
            if ssh_mgr.ensure_host(h) {
                ssh_mgr.probe_one_async(h);
                // Wait up to 7s for single-host or ProxyJump/Slurm probe
                for _ in 0..70 {
                    thread::sleep(Duration::from_millis(100));
                    if let Some(n) = ssh_mgr.snapshot_list().into_iter().find(|n| n.alias == h) {
                        if n.status != "probing" && n.status != "idle" {
                            break;
                        }
                    }
                }
            }
        } else {
            ssh_mgr.probe_blocking_targets(probe_all_ssh);
        }
    }
    thread::sleep(Duration::from_millis(120));
    let (gpus, gpu_pid_usage) = gpu.sample();
    let local = proc.sample(&gpu_pid_usage);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    DashboardSnapshot {
        timestamp_ms: ts,
        interval_ms,
        self_rss_kib: self_rss_kib(),
        local,
        gpus,
        nodes: ssh_mgr.snapshot_list(),
    }
}

fn main() {
    let cli = match parse_cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ncue: {e}");
            std::process::exit(2);
        }
    };

    // Non-blocking detached launch for default `ncue` GUI and `ncue web`
    if matches!(cli.mode, Mode::Gui) && !cli.fg {
        print_quick_cli_summary();
        if !gui::has_x11_display() {
            #[cfg(unix)]
            if env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
                println!(
                    "\n(Wayland-only session without X11 DISPLAY; run `ncue web`, `ncue tui`, or `ncue top`)"
                );
                return;
            }
            println!("\n(no X11 DISPLAY found; run `ncue tui`, `ncue top`, or `ncue web --no-open`)");
            return;
        }
        match spawn_detached(&["--fg"], &cli.raw_args) {
            Ok(mut child) => {
                let pid = child.id();
                // Brief startup check so instant X11/Win32 launch failures are not reported as success
                thread::sleep(Duration::from_millis(120));
                if let Ok(Some(status)) = child.try_wait() {
                    if !status.success() {
                        eprintln!(
                            "\nncue: {} exited immediately ({status}); run `ncue --fg` for diagnostics or use `ncue tui` / `ncue web`",
                            native_gui_label()
                        );
                        std::process::exit(1);
                    }
                }
                println!("\n-> {} opened in background (pid {pid})", native_gui_label());
            }
            Err(e) => {
                eprintln!("ncue: failed to launch GUI: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if matches!(cli.mode, Mode::Web) && !cli.fg {
        if cli.port == 0 {
            eprintln!(
                "ncue: `--port 0` (ephemeral port) requires `--fg` so the bound URL can be printed (or pass an explicit `--port <N>`)"
            );
            std::process::exit(2);
        }
        let host = if cli.bind == "0.0.0.0" {
            "127.0.0.1"
        } else {
            &cli.bind
        };
        if probe_existing_ncue_web(host, cli.port) {
            let url = format!("http://{host}:{}", cli.port);
            println!("ncue web dashboard already running at {url}");
            if !cli.no_open {
                let _ = gui::open_in_browser(&url);
            }
            return;
        }
        if cli.port != 0 && TcpListener::bind((cli.bind.as_str(), cli.port)).is_err() {
            eprintln!(
                "ncue: port {}:{} is already in use by another process (try `ncue web --port {}`)",
                cli.bind,
                cli.port,
                cli.port.saturating_add(1)
            );
            std::process::exit(1);
        }
        print_quick_cli_summary();
        match spawn_detached(&["--fg"], &cli.raw_args) {
            Ok(mut child) => {
                let pid = child.id();
                thread::sleep(Duration::from_millis(120));
                if let Ok(Some(status)) = child.try_wait() {
                    if !status.success() {
                        eprintln!(
                            "\nncue: web server exited immediately ({status}); run `ncue web --fg` for details"
                        );
                        std::process::exit(1);
                    }
                }
                println!(
                    "\n-> Web dashboard running in background: http://{host}:{} (pid {pid})",
                    cli.port
                );
            }
            Err(e) => {
                eprintln!("ncue: failed to start web dashboard: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let ssh_mgr = Arc::new(SshManager::new(cli.ssh_config, cli.nodes));

    match cli.mode {
        Mode::Top => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, false, None, false);
            print!("{}", tui::render_top_cli(&snap, 15));
        }
        Mode::Gpu => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, false, None, false);
            print!("{}", tui::render_gpu_cli(&snap));
        }
        Mode::Ssh(ref host) => {
            let snap = collect_once(
                cli.interval_ms,
                &ssh_mgr,
                cli.probe_ssh,
                host.as_deref(),
                true,
            );
            if let Some(ref alias) = host {
                match snap.nodes.iter().find(|n| &n.alias == alias) {
                    None => {
                        eprintln!("ncue ssh: invalid or unknown host `{alias}`");
                        std::process::exit(1);
                    }
                    Some(node) if node.status != "online" => {
                        let detail = node.error.as_deref().unwrap_or("host unreachable");
                        eprintln!("ncue ssh: `{alias}` is {} ({detail})", node.status);
                        std::process::exit(1);
                    }
                    Some(_) => {
                        print!("{}", tui::render_ssh_cli(&snap, Some(alias)));
                    }
                }
            } else {
                print!("{}", tui::render_ssh_cli(&snap, None));
            }
        }
        Mode::Json => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, cli.probe_ssh, None, true);
            println!("{}", snap.to_json());
        }
        Mode::Once => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, cli.probe_ssh, None, true);
            print!("{}", tui::render_snapshot(&snap, SortBy::Mem, true));
        }
        Mode::Tui => {
            tui::run_tui(cli.interval_ms, ssh_mgr, cli.probe_ssh);
        }
        Mode::Web => {
            let srv = match start_server(
                &cli.bind,
                cli.port,
                cli.interval_ms,
                ssh_mgr,
                cli.probe_ssh,
            ) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("ncue: {e}");
                    std::process::exit(1);
                }
            };
            println!(
                "ncue web dashboard listening on {} (self RSS {:.2} MiB)",
                srv.addr,
                self_rss_kib() as f64 / 1024.0
            );
            if !cli.no_open {
                let _ = gui::open_in_browser(&srv.addr);
            }
            while !srv.state.shutdown.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(250));
            }
        }
        Mode::Gui => {
            #[cfg(unix)]
            if let Err(e) = x11_gui::run_native_x11_gui(
                cli.interval_ms,
                Arc::clone(&ssh_mgr),
                cli.probe_ssh,
            ) {
                eprintln!(
                    "ncue: native X11 GUI unavailable ({e}); run `ncue tui`, `ncue top`, or `ncue web`"
                );
                std::process::exit(1);
            }
            #[cfg(windows)]
            if let Err(e) = win_gui::run_native_win_gui(
                cli.interval_ms,
                Arc::clone(&ssh_mgr),
                cli.probe_ssh,
            ) {
                eprintln!(
                    "ncue: native Win32 GUI unavailable ({e}); run `ncue tui`, `ncue top`, or `ncue web`"
                );
                std::process::exit(1);
            }
        }
    }
}
