use std::env;
use std::path::PathBuf;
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
use ncue::x11_gui;
use ncue::DashboardSnapshot;

enum Mode {
    Gui,
    Web,
    Tui,
    Once,
    Json,
}

struct Cli {
    mode: Mode,
    bind: String,
    port: u16,
    interval_ms: u64,
    no_open: bool,
    probe_ssh: bool,
    ssh_config: Option<PathBuf>,
    nodes: Vec<String>,
}

fn print_help() {
    println!(
        "\
ncue {} — Node + CUE (ultra-light native X11 + Web top/gpustat/SSH dashboard)

USAGE:
  ncue                     Open native X11 GUI dashboard directly (default, no browser)
  ncue --web [OPTIONS]     Serve TypeScript web dashboard on HTTP/SSE and open in browser
  ncue --tui [OPTIONS]     Live terminal top + gpustat + SSH dashboard
  ncue --once [OPTIONS]    Print one terminal snapshot and exit
  ncue --json [OPTIONS]    Print one JSON snapshot and exit

OPTIONS:
  --port <N>               HTTP port for --web mode (default: 8792)
  --bind <ADDR>            Bind address for --web mode (default: 127.0.0.1)
  --interval <MS>          Refresh interval in ms (default: 1000, range: 250..10000)
  --nodes <H1,H2,...>      Extra SSH node aliases to monitor
  --ssh-config <PATH>      Custom SSH config path (default: ~/.ssh/config)
  --no-probe-ssh           Skip automatic startup probing of idle ~/.ssh/config hosts
  --probe-ssh              Probe all discovered SSH nodes immediately (default in GUI/Web)
  --no-open                Do not auto-open browser in --web mode
  -V, --version            Show version
  -h, --help               Show this help",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_cli() -> Result<Cli, String> {
    let mut mode = Mode::Gui;
    let mut bind = "127.0.0.1".to_string();
    let mut port: u16 = 8792;
    let mut interval_ms: u64 = 1000;
    let mut no_open = false;
    let mut probe_ssh: Option<bool> = None;
    let mut ssh_config: Option<PathBuf> = None;
    let mut nodes: Vec<String> = Vec::new();

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("ncue {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--web" => mode = Mode::Web,
            "--tui" => mode = Mode::Tui,
            "--once" => mode = Mode::Once,
            "--json" => mode = Mode::Json,
            "--no-open" => no_open = true,
            "--probe-ssh" => probe_ssh = Some(true),
            "--no-probe-ssh" => probe_ssh = Some(false),
            "--port" => {
                let v = args.next().ok_or("--port requires a value")?;
                port = v.parse().map_err(|_| format!("invalid --port: {v}"))?;
            }
            "--bind" => {
                bind = args.next().ok_or("--bind requires a value")?;
            }
            "--interval" => {
                let v = args.next().ok_or("--interval requires a value")?;
                interval_ms = v.parse().map_err(|_| format!("invalid --interval: {v}"))?;
            }
            "--ssh-config" => {
                let v = args.next().ok_or("--ssh-config requires a path")?;
                ssh_config = Some(PathBuf::from(v));
            }
            "--nodes" => {
                let v = args.next().ok_or("--nodes requires comma-separated hosts")?;
                for item in v.split(',') {
                    let t = item.trim();
                    if !t.is_empty() {
                        nodes.push(t.to_string());
                    }
                }
            }
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
    }

    // GUI/Web auto-probe all SSH nodes in background; one-shot CLI defaults to active SSH only
    let resolved_probe = probe_ssh.unwrap_or(matches!(mode, Mode::Gui | Mode::Web));

    Ok(Cli {
        mode,
        bind,
        port,
        interval_ms: interval_ms.clamp(250, 10_000),
        no_open,
        probe_ssh: resolved_probe,
        ssh_config,
        nodes,
    })
}

fn collect_once(interval_ms: u64, ssh_mgr: &SshManager, probe_ssh: bool) -> DashboardSnapshot {
    let mut proc = ProcCollector::new();
    let mut gpu = GpuCollector::new();
    proc.prime();
    ssh_mgr.probe_blocking_targets(probe_ssh);
    thread::sleep(Duration::from_millis(120));
    let (gpus, gpu_pid_mem) = gpu.sample();
    let local = proc.sample(&gpu_pid_mem);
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

    let ssh_mgr = Arc::new(SshManager::new(cli.ssh_config, cli.nodes));

    match cli.mode {
        Mode::Json => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, cli.probe_ssh);
            println!("{}", snap.to_json());
        }
        Mode::Once => {
            let snap = collect_once(cli.interval_ms, &ssh_mgr, cli.probe_ssh);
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
            if let Err(e) = x11_gui::run_native_x11_gui(cli.interval_ms, Arc::clone(&ssh_mgr)) {
                eprintln!(
                    "ncue: native X11 GUI unavailable ({e}); falling back to --tui (or use --web)"
                );
                tui::run_tui(cli.interval_ms, ssh_mgr, cli.probe_ssh);
            }
        }
    }
}
