use std::env;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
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

fn print_quick_cli_summary() {
    println!(
        "\
ncue {} (Node + CUE) — top + gpustat + SSH multi-node dashboard
  ncue                  Launch native X11 GUI (detached, non-blocking)
  ncue top              Top memory commands (HOST | GPU split + C/G type)
  ncue gpu              GPU utilization, VRAM & Compute/Graphics processes
  ncue ssh [HOST|H/N]   Inspect SSH nodes, Slurm clusters, or H/N via ProxyJump
  ncue web [--port N]   Start embedded TypeScript web dashboard (:8792)
  ncue tui              Live interactive terminal dashboard
  ncue once | json      One-shot full terminal or JSON snapshot
  ncue help             Full options & flags",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_help() {
    println!(
        "\
ncue {} — Node + CUE (ultra-light native X11 + Web + CLI top/gpustat/SSH dashboard)

COMMANDS:
  ncue                     Launch native X11 GUI detached & return immediately
  ncue top | mem           Print HOST | GPU split top memory commands & exit
  ncue gpu                 Print gpustat-style GPU + C/G process breakdown & exit
  ncue ssh [HOST|H/N]      Probe & print SSH/Slurm nodes (or H/N via ProxyJump)
  ncue web | --web         Start TypeScript web dashboard (detached by default)
  ncue tui | --tui         Live interactive terminal dashboard
  ncue once | --once       One-shot full terminal snapshot & exit
  ncue json | --json       One-shot JSON snapshot & exit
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
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_cli() -> Result<Cli, String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let mut mode = Mode::Gui;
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
            "-V" | "--version" => {
                println!("ncue {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "top" | "mem" => mode = Mode::Top,
            "gpu" => mode = Mode::Gpu,
            "ssh" => {
                let host = raw_args
                    .get(i + 1)
                    .filter(|s| !s.starts_with('-'))
                    .cloned();
                if host.is_some() {
                    i += 1;
                }
                mode = Mode::Ssh(host);
            }
            "web" | "--web" => mode = Mode::Web,
            "tui" | "--tui" => mode = Mode::Tui,
            "once" | "--once" => mode = Mode::Once,
            "json" | "--json" => mode = Mode::Json,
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
            other => return Err(format!("unknown argument: {other} (try `ncue help`)")),
        }
        i += 1;
    }

    let resolved_probe = probe_ssh.unwrap_or(matches!(mode, Mode::Gui | Mode::Web));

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

fn spawn_detached(extra_args: &[&str], passthrough: &[String]) -> Result<u32, String> {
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
    let child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    Ok(child.id())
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
            ssh_mgr.probe_one_async(h);
            // Wait briefly for single-host probe
            for _ in 0..35 {
                thread::sleep(Duration::from_millis(100));
                if let Some(n) = ssh_mgr.snapshot_list().into_iter().find(|n| n.alias == h) {
                    if n.status != "probing" && n.status != "idle" {
                        break;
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
        if !gui::has_display() {
            println!("\n(no X11 DISPLAY found; run `ncue tui`, `ncue top`, or `ncue web --no-open`)");
            return;
        }
        match spawn_detached(&["--fg"], &cli.raw_args) {
            Ok(pid) => {
                #[cfg(windows)]
                println!("\n-> Native Windows GUI opened in background (pid {pid})");
                #[cfg(unix)]
                println!("\n-> Native X11 GUI opened in background (pid {pid})");
            }
            Err(e) => {
                eprintln!("ncue: failed to launch GUI: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if matches!(cli.mode, Mode::Web) && !cli.fg {
        print_quick_cli_summary();
        match spawn_detached(&["--fg"], &cli.raw_args) {
            Ok(pid) => {
                let host = if cli.bind == "0.0.0.0" {
                    "127.0.0.1"
                } else {
                    &cli.bind
                };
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
                cli.probe_ssh || host.is_none(),
                host.as_deref(),
                true,
            );
            print!("{}", tui::render_ssh_cli(&snap, host.as_deref()));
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
                false,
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
            if let Err(e) = x11_gui::run_native_x11_gui(cli.interval_ms, Arc::clone(&ssh_mgr)) {
                eprintln!(
                    "ncue: native X11 GUI unavailable ({e}); run `ncue tui`, `ncue top`, or `ncue web`"
                );
                std::process::exit(1);
            }
            #[cfg(windows)]
            if let Err(e) = win_gui::run_native_win_gui(cli.interval_ms, Arc::clone(&ssh_mgr)) {
                eprintln!(
                    "ncue: native Windows GUI unavailable ({e}); run `ncue tui`, `ncue top`, or `ncue web`"
                );
                std::process::exit(1);
            }
        }
    }
}
