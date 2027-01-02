use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ncue::cli::{native_gui_label, parse_cli_args, print_help, CliAction, Mode};
use ncue::compute_cli;
use ncue::gpu::GpuCollector;
use ncue::gui;
use ncue::procfs::{self_rss_kib, ProcCollector};
use ncue::server::{start_server_with_security, ServerSecurity};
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

fn probe_existing_ncue_web(host: &str, port: u16, token: Option<&str>) -> bool {
    if port == 0 {
        return false;
    }
    let addr = format!("{host}:{port}");
    let Ok(mut s) = TcpStream::connect(&addr) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(300)));
    let req = match token {
        Some(t) => format!(
            "GET /api/health HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {t}\r\nConnection: close\r\n\r\n"
        ),
        None => "GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".to_string(),
    };
    if s.write_all(req.as_bytes()).is_err() {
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
    let args: Vec<String> = env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|a| compute_cli::COMMANDS.contains(&a.as_str()))
    {
        std::process::exit(compute_cli::run(&args));
    }
    let cli = match parse_cli_args(args) {
        Ok(CliAction::Help) => {
            print_help();
            return;
        }
        Ok(CliAction::Version) => {
            println!("ncue {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(CliAction::Run(c)) => c,
        Err(e) => {
            eprintln!("ncue: {e}");
            std::process::exit(2);
        }
    };

    // Non-blocking detached launch for default `ncue` GUI and `ncue web`
    if matches!(cli.mode, Mode::Gui) && !cli.fg {
        if !gui::has_x11_display() {
            #[cfg(unix)]
            if env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
                println!(
                    "ncue: Wayland-only session without X11 DISPLAY; run 'ncue web', 'ncue tui', or 'ncue -h'."
                );
                return;
            }
            println!("ncue: no X11 DISPLAY found; run 'ncue tui', 'ncue web --no-open', or 'ncue -h'.");
            return;
        }
        #[cfg(unix)]
        if let Some(existing) = x11_gui::focus_existing_gui_if_running() {
            println!(
                "ncue: {} already running (pid {}); focused existing window.",
                native_gui_label(),
                existing.pid
            );
            return;
        }
        #[cfg(windows)]
        if win_gui::focus_existing_gui_if_running() {
            println!(
                "ncue: {} already running; focused existing window.",
                native_gui_label()
            );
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
                            "ncue: {} exited immediately ({status}); run `ncue --fg` for diagnostics or use `ncue tui` / `ncue web`",
                            native_gui_label()
                        );
                        std::process::exit(1);
                    }
                    println!(
                        "ncue: {} already running; focused existing window.",
                        native_gui_label()
                    );
                    return;
                }
                println!(
                    "ncue: {} opened (pid {pid}). Run 'ncue -h' for CLI commands.",
                    native_gui_label()
                );
            }
            Err(e) => {
                eprintln!("ncue: failed to launch GUI: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let resolved_token = cli.token.clone().or_else(|| {
        env::var("NCUE_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });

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
        if probe_existing_ncue_web(host, cli.port, resolved_token.as_deref()) {
            let url = format!("http://{host}:{}", cli.port);
            println!("ncue: web dashboard already running at {url}");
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
        match spawn_detached(&["--fg"], &cli.raw_args) {
            Ok(mut child) => {
                let pid = child.id();
                thread::sleep(Duration::from_millis(120));
                if let Ok(Some(status)) = child.try_wait() {
                    if !status.success() {
                        eprintln!(
                            "ncue: web server exited immediately ({status}); run `ncue web --fg` for details"
                        );
                        std::process::exit(1);
                    }
                }
                let sec = ServerSecurity::for_bind(&cli.bind, cli.read_only, resolved_token);
                let mut tags = Vec::new();
                if sec.read_only {
                    tags.push(if sec.auto_read_only {
                        "read-only(auto)"
                    } else {
                        "read-only"
                    });
                }
                if sec.auth_token.is_some() {
                    tags.push("auth=bearer");
                }
                let sec_note = if tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", tags.join(", "))
                };
                println!(
                    "ncue: HTTP/SSE dashboard running at http://{host}:{}{} (pid {pid}). Run 'ncue -h' for CLI commands.",
                    cli.port, sec_note
                );
            }
            Err(e) => {
                eprintln!("ncue: failed to start web dashboard: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let ssh_mgr = Arc::new(if matches!(cli.mode, Mode::Embed | Mode::Gui) {
        SshManager::new_deferred(cli.ssh_config, cli.nodes)
    } else {
        SshManager::new(cli.ssh_config, cli.nodes)
    });

    match cli.mode {
        Mode::Embed => {
            if let Err(e) = ncue::embed::run_embed(cli.interval_ms, ssh_mgr, cli.probe_ssh, cli.embed)
            {
                eprintln!("ncue embed: {e}");
                std::process::exit(1);
            }
        }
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
            let sec = ServerSecurity::for_bind(&cli.bind, cli.read_only, resolved_token);
            if sec.auto_read_only {
                eprintln!(
                    "ncue: non-loopback bind `{}` without --token/NCUE_TOKEN -> read-only mode enabled automatically",
                    cli.bind
                );
            }
            let srv = match start_server_with_security(
                &cli.bind,
                cli.port,
                cli.interval_ms,
                ssh_mgr,
                cli.probe_ssh,
                sec.clone(),
            ) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("ncue: {e}");
                    std::process::exit(1);
                }
            };
            println!(
                "ncue HTTP/SSE server listening on {} (read_only={}, auth={}, self RSS {:.2} MiB)",
                srv.addr,
                sec.read_only,
                if sec.auth_token.is_some() { "bearer" } else { "none" },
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
