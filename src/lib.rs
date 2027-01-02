pub mod broker;
#[cfg(any(unix, windows))]
pub mod cache_sock;
pub mod compute_cli;
pub mod compute_view;
pub mod embed;
mod embed_font;
pub mod gpu;
pub mod gui;
pub mod gui_sampler;
pub mod json;
pub mod policy;
pub mod procfs;
pub mod schedule;
pub mod server;
pub mod ssh;
pub mod tree;
pub mod tui;
pub mod web_ssr;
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

pub mod cli {
    use std::path::PathBuf;

    use crate::embed::EmbedOptions;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Mode {
        Gui,
        Embed,
        Web,
        Tui,
        Top,
        Gpu,
        Ssh(Option<String>),
        Once,
        Json,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Cli {
        pub mode: Mode,
        pub embed: EmbedOptions,
        pub fg: bool,
        pub bind: String,
        pub port: u16,
        pub interval_ms: u64,
        pub no_open: bool,
        pub read_only: bool,
        pub token: Option<String>,
        pub probe_ssh: bool,
        pub ssh_config: Option<PathBuf>,
        pub nodes: Vec<String>,
        pub raw_args: Vec<String>,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum CliAction {
        Help,
        Version,
        Run(Cli),
    }

    pub fn native_gui_label() -> &'static str {
        #[cfg(windows)]
        {
            "native Win32 GUI"
        }
        #[cfg(not(windows))]
        {
            "native X11 GUI"
        }
    }

    pub fn print_help() {
        let gui_lbl = native_gui_label();
        println!(
            "\
ncue {} — Node + CUE (100% pure Rust {} + HTTP/SSE API + TUI/CLI dashboard)

COMMANDS:
  ncue                     Launch {} detached & return immediately
  ncue top | mem           Print HOST | GPU split top memory commands & exit
  ncue gpu                 Print gpustat-style GPU + C/G process breakdown & exit
  ncue ssh [HOST|H/N]      Probe & print SSH/Slurm nodes (or H/N via ProxyJump)
  ncue web | serve         Start pure Rust HTTP/SSE API & zero-JS web dashboard
  ncue tui | --tui         Live interactive terminal dashboard
  ncue once | --once       One-shot full terminal snapshot & exit
  ncue json | --json       One-shot JSON snapshot & exit
  ncue --embed             Host tab protocol on stdin/stdout (no window or server)
  ncue pool | pick         Resource broker: cached state / claim a CPU or GPU
  ncue release | policy    Give a lease back / reserve hosts and GPUs (`ncue pool -h`)
  ncue daemon [--fg]       Serve the broker socket without a window
  ncue version | -V        Show version
  ncue help | -h | --help  Show this help

OPTIONS:
  --fg                     Run GUI or HTTP server in foreground (do not detach)
  --port <N>               HTTP port for web/serve mode (default: 8792)
  --bind <ADDR>            Bind address for web/serve mode (default: 127.0.0.1)
  --read-only              Reject mutating POST endpoints (auto-on for non-loopback without token)
  --token <SECRET>         Require Bearer / X-NCUE-Token auth (or set NCUE_TOKEN env)
  --interval <MS>          Refresh interval in ms (default: 1000, range: 250..10000)
  --nodes <H1,H2,...>      Extra SSH node aliases to monitor
  --ssh-config <PATH>      Custom SSH config path (default: ~/.ssh/config)
  --probe-ssh              Probe all ~/.ssh/config nodes at startup
  --no-probe-ssh           Skip startup probing of idle ~/.ssh/config nodes
  --no-open                Do not auto-open browser in web/serve mode
  --width/--height <PX>    Embed mode: initial tab size (default: 1200x800)
  --scale <S>              Embed mode: UI scale factor (default: 1.0)
  --theme <dark|light>     Embed mode: initial theme (default: dark)
  -V, --version            Show version",
            env!("CARGO_PKG_VERSION"),
            gui_lbl,
            gui_lbl
        );
    }

    fn set_mode(slot: &mut Option<Mode>, next: Mode, label: &str) -> Result<(), String> {
        if slot.is_some() {
            return Err(format!(
                "conflicting mode argument `{label}` (specify only one command)"
            ));
        }
        *slot = Some(next);
        Ok(())
    }

    pub fn parse_cli_args(raw_args: Vec<String>) -> Result<CliAction, String> {
        let mut mode_opt: Option<Mode> = None;
        let mut ssh_target: Option<String> = None;
        let mut fg = false;
        let mut bind = "127.0.0.1".to_string();
        let mut port: u16 = 8792;
        let mut interval_ms: u64 = 1000;
        let mut no_open = false;
        let mut read_only = false;
        let mut token: Option<String> = None;
        let mut probe_ssh: Option<bool> = None;
        let mut ssh_config: Option<PathBuf> = None;
        let mut nodes: Vec<String> = Vec::new();
        let mut embed = EmbedOptions::default();

        let mut i = 0;
        while i < raw_args.len() {
            let arg = &raw_args[i];
            match arg.as_str() {
                "help" | "-h" | "--help" => return Ok(CliAction::Help),
                "version" | "-V" | "--version" => return Ok(CliAction::Version),
                "top" | "mem" => set_mode(&mut mode_opt, Mode::Top, arg)?,
                "gpu" => set_mode(&mut mode_opt, Mode::Gpu, arg)?,
                "ssh" => set_mode(&mut mode_opt, Mode::Ssh(None), arg)?,
                "web" | "--web" | "serve" | "--serve" => set_mode(&mut mode_opt, Mode::Web, arg)?,
                "tui" | "--tui" => set_mode(&mut mode_opt, Mode::Tui, arg)?,
                "once" | "--once" => set_mode(&mut mode_opt, Mode::Once, arg)?,
                "json" | "--json" => set_mode(&mut mode_opt, Mode::Json, arg)?,
                "--embed" => set_mode(&mut mode_opt, Mode::Embed, arg)?,
                "--width" | "--height" => {
                    i += 1;
                    let v = raw_args.get(i).ok_or(format!("{arg} requires a value"))?;
                    let px: u32 = v.parse().map_err(|_| format!("invalid {arg}: {v}"))?;
                    if arg == "--width" {
                        embed.width = px;
                    } else {
                        embed.height = px;
                    }
                }
                "--scale" => {
                    i += 1;
                    let v = raw_args.get(i).ok_or("--scale requires a value")?;
                    embed.scale = v
                        .parse()
                        .ok()
                        .filter(|s: &f64| s.is_finite() && *s > 0.0)
                        .ok_or(format!("invalid --scale: {v}"))?;
                }
                "--theme" => {
                    i += 1;
                    embed.light = match raw_args.get(i).map(String::as_str) {
                        Some("light") => true,
                        Some("dark") => false,
                        _ => return Err("--theme requires `dark` or `light`".to_string()),
                    };
                }
                "--fg" | "--gui-fg" => fg = true,
                "--no-open" => no_open = true,
                "--read-only" => read_only = true,
                "--probe-ssh" => probe_ssh = Some(true),
                "--no-probe-ssh" => probe_ssh = Some(false),
                "--token" => {
                    i += 1;
                    let v = raw_args.get(i).ok_or("--token requires a value")?.trim();
                    if v.is_empty() {
                        return Err("--token cannot be empty".to_string());
                    }
                    token = Some(v.to_string());
                }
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
                other
                    if !other.starts_with('-')
                        && matches!(mode_opt, Some(Mode::Ssh(_)))
                        && ssh_target.is_none() =>
                {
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
            probe_ssh.unwrap_or(matches!(mode, Mode::Gui | Mode::Embed | Mode::Web | Mode::Ssh(None)));

        Ok(CliAction::Run(Cli {
            mode,
            embed,
            fg,
            bind,
            port,
            interval_ms: interval_ms.clamp(250, 10_000),
            no_open,
            read_only,
            token,
            probe_ssh: resolved_probe,
            ssh_config,
            nodes,
            raw_args,
        }))
    }
}
