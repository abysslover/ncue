//! `ncue pool | pick | release | policy | daemon`. Every answer is one line of
//! JSON; exit code 0 means `"ok":true`.

use std::path::PathBuf;
use std::sync::Arc;

use crate::broker::{error_json, lease_path, Broker};
use crate::json::{parse, Json, Value};
use crate::policy::policy_path;
use crate::ssh::SshManager;

pub const COMMANDS: [&str; 5] = ["pool", "pick", "release", "policy", "daemon"];

const USAGE: &str = "\
Resource broker (answers are JSON):
  ncue pool                              Cached HW spec, CPU/GPU/RAM/storage, reservations, leases
  ncue pick --kind gpu|cpu [--vram-gb N] [--ram-gb N] [--cores N] [--storage-gb N]
            [--host H] [--role R] [--gpu-model TEXT] [--strategy spread|pack|best-fit]
            [--allow-slurm] [--claim] [--owner ID] [--ttl-secs N] [--purpose TEXT]
  ncue release [--owner ID] [--lease LEASE_ID]
  ncue policy list
  ncue policy reserve|unreserve --host H [--gpu N] [--reason TEXT]
  ncue policy block|unblock --host H [--reason TEXT]
                                         No automatic SSH connection to H
                                         from windows, tabs or the broker
  ncue policy role --host H --role NAME  Set an explicit role label on H
  ncue policy unrole --host H            Clear the explicit role label on H
  ncue daemon [--fg]                     Serve the broker IPC endpoint (exits after 30 idle minutes)

OPTIONS:
  --owner defaults to $LICO_SESSION. `local` names this machine.
  --strategy defaults to `spread` (spreads leases across eligible nodes).
  --ssh-config <PATH>, --nodes <H1,H2>, --no-ssh   Which hosts a new broker watches";

#[derive(Default)]
struct Options {
    command: String,
    action: Option<String>,
    kind: Option<String>,
    vram_gb: Option<f64>,
    ram_gb: Option<f64>,
    storage_gb: Option<f64>,
    cores: Option<u64>,
    host: Option<String>,
    role: Option<String>,
    gpu_model: Option<String>,
    strategy: Option<String>,
    gpu: Option<u64>,
    reason: Option<String>,
    owner: Option<String>,
    ttl_secs: Option<u64>,
    purpose: Option<String>,
    lease: Option<String>,
    claim: bool,
    allow_slurm: bool,
    fg: bool,
    no_ssh: bool,
    ssh_config: Option<String>,
    nodes: Option<String>,
}

fn number<T: std::str::FromStr>(flag: &str, text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("invalid {flag}: {text}"))
}

fn parse_options(args: &[String]) -> Result<Option<Options>, String> {
    let mut o = Options {
        command: args.first().cloned().unwrap_or_default(),
        ..Options::default()
    };
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| format!("{arg} requires a value"))
        };
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(None),
            // Output is always JSON.
            "--json" => {}
            "--claim" => o.claim = true,
            "--allow-slurm" => o.allow_slurm = true,
            "--fg" => o.fg = true,
            "--no-ssh" => o.no_ssh = true,
            "--kind" => o.kind = Some(value()?),
            "--vram-gb" => o.vram_gb = Some(number(arg, &value()?)?),
            "--ram-gb" => o.ram_gb = Some(number(arg, &value()?)?),
            "--storage-gb" => o.storage_gb = Some(number(arg, &value()?)?),
            "--cores" => o.cores = Some(number(arg, &value()?)?),
            "--host" => o.host = Some(value()?),
            "--role" => o.role = Some(value()?),
            "--gpu-model" => o.gpu_model = Some(value()?),
            "--strategy" => o.strategy = Some(value()?),
            "--gpu" => o.gpu = Some(number(arg, &value()?)?),
            "--reason" => o.reason = Some(value()?),
            "--owner" => o.owner = Some(value()?),
            "--ttl-secs" => o.ttl_secs = Some(number(arg, &value()?)?),
            "--purpose" => o.purpose = Some(value()?),
            "--lease" => o.lease = Some(value()?),
            "--ssh-config" => o.ssh_config = Some(value()?),
            "--nodes" => o.nodes = Some(value()?),
            other if o.command == "policy" && o.action.is_none() && !other.starts_with('-') => {
                o.action = Some(other.to_string());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(o))
}

fn request_line(o: &Options) -> Result<String, String> {
    let op = match (o.command.as_str(), o.action.as_deref()) {
        ("pool", _) => "pool",
        ("pick", _) => "pick",
        ("release", _) => "release",
        ("policy", Some("list")) => "policy_list",
        ("policy", Some("reserve" | "unreserve")) => "policy_set",
        ("policy", Some("block" | "unblock")) if o.gpu.is_none() => "policy_set",
        ("policy", Some("role")) if o.gpu.is_none() && o.role.is_some() => "policy_set",
        ("policy", Some("unrole")) if o.gpu.is_none() => "policy_set",
        _ => return Err("use: ncue policy list|reserve|unreserve|block|unblock|role|unrole".to_string()),
    };
    let owner = o.owner.clone().or_else(|| {
        std::env::var("LICO_SESSION")
            .ok()
            .filter(|s| !s.is_empty())
    });
    let mut j = Json::with_capacity(256);
    j.obj_begin();
    j.field_str("op", op);
    for (key, value) in [
        ("kind", &o.kind),
        ("host", &o.host),
        ("role", &o.role),
        ("gpu_model", &o.gpu_model),
        ("strategy", &o.strategy),
        ("reason", &o.reason),
        ("owner", &owner),
        ("purpose", &o.purpose),
        ("lease_id", &o.lease),
    ] {
        if let Some(v) = value {
            j.field_str(key, v);
        }
    }
    for (key, value) in [("cores", o.cores), ("gpu", o.gpu), ("ttl_secs", o.ttl_secs)] {
        if let Some(v) = value {
            j.field_u64(key, v);
        }
    }
    for (key, value) in [
        ("vram_gb", o.vram_gb),
        ("ram_gb", o.ram_gb),
        ("storage_gb", o.storage_gb),
    ] {
        if let Some(v) = value {
            j.field_f64_2(key, v);
        }
    }
    if op == "pick" {
        j.field_bool("claim", o.claim);
        if o.allow_slurm {
            j.field_bool("allow_slurm", true);
        }
    }
    match o.action.as_deref() {
        Some(a @ ("reserve" | "unreserve")) => j.field_bool("reserved", a == "reserve"),
        Some(a @ ("block" | "unblock")) => j.field_bool("blocked", a == "block"),
        Some("unrole") => j.field_bool("clear_role", true),
        _ => {}
    }
    j.obj_end();
    Ok(j.finish())
}

fn ssh_manager(o: &Options) -> Option<Arc<SshManager>> {
    if o.no_ssh {
        return None;
    }
    let nodes = o.nodes.as_deref().unwrap_or_default();
    Some(Arc::new(SshManager::new(
        o.ssh_config.as_ref().map(PathBuf::from),
        nodes
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    )))
}

/// Answers without a running broker. It cannot claim or release.
fn one_shot(o: &Options, line: &str) -> String {
    let Some(policy) = policy_path() else {
        return error_json("policy_invalid", "no home directory");
    };
    let ssh = if o.command == "policy" {
        None
    } else {
        ssh_manager(o)
    };
    Broker::new(ssh, policy, lease_path(), false).handle(line)
}

#[cfg(any(unix, windows))]
mod transport {
    use std::io::ErrorKind;
    #[cfg(unix)]
    use std::os::unix::process::CommandExt;
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use super::{one_shot, ssh_manager, Options};
    use crate::broker::{error_json, lease_path, socket_path, Broker};
    use crate::cache_sock::{request, serve};
    use crate::policy::policy_path;

    const IDLE_EXIT: Duration = Duration::from_secs(30 * 60);

    fn not_running(e: &std::io::Error) -> bool {
        matches!(
            e.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    }

    fn spawn_daemon(o: &Options) -> std::io::Result<()> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["daemon", "--fg"]);
        if let Some(p) = &o.ssh_config {
            cmd.args(["--ssh-config", p]);
        }
        if let Some(n) = &o.nodes {
            cmd.args(["--nodes", n]);
        }
        if o.no_ssh {
            cmd.arg("--no-ssh");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            extern "C" {
                fn setsid() -> i32;
            }
            cmd.current_dir("/");
            // SAFETY: setsid is async-signal-safe and touches no memory.
            unsafe {
                cmd.pre_exec(|| {
                    let _ = setsid();
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
            const DETACHED_FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
            cmd.creation_flags(DETACHED_FLAGS);
        }
        cmd.spawn().map(drop)
    }

    /// Waits up to three seconds for a just started daemon to answer.
    fn retry(path: &Path, line: &str) -> Option<std::io::Result<String>> {
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(30));
            match request(path, line) {
                Err(e) if not_running(&e) => {}
                other => return Some(other),
            }
        }
        None
    }

    pub fn send(o: &Options, line: &str) -> String {
        let path = socket_path();
        let mut result = request(&path, line);
        if result.as_ref().is_err_and(not_running) {
            // Policy edits only touch the file; no need to start anything.
            if o.command != "policy" && spawn_daemon(o).is_ok() {
                if let Some(next) = retry(&path, line) {
                    result = next;
                }
            }
        }
        match result {
            Ok(response) => response,
            Err(e) if not_running(&e) => one_shot(o, line),
            // The request may have been carried out, so it is not repeated.
            Err(e) => error_json("broker_error", &e.to_string()),
        }
    }

    pub fn daemon(o: &Options) -> i32 {
        let path = socket_path();
        if !o.fg {
            let ping = "{\"op\":\"policy_list\"}";
            let up = request(&path, ping).is_ok()
                || (spawn_daemon(o).is_ok() && retry(&path, ping).is_some_and(|r| r.is_ok()));
            if up {
                println!("ncue daemon: serving {}", path.display());
                return 0;
            }
            eprintln!("ncue daemon: could not start; run `ncue daemon --fg` for details");
            return 1;
        }
        let Some(policy) = policy_path() else {
            eprintln!("ncue daemon: no home directory");
            return 1;
        };
        let ssh = ssh_manager(o);
        let broker = Arc::new(Broker::new(ssh, policy, lease_path(), true));
        let server = match serve(Arc::clone(&broker), &path) {
            Ok(Some(s)) => s,
            Ok(None) => {
                println!("ncue daemon: another process already serves {}", path.display());
                return 0;
            }
            Err(e) => {
                eprintln!("ncue daemon: {}: {e}", path.display());
                return 1;
            }
        };
        println!("ncue daemon: serving {}", path.display());
        broker.start_refresher();
        broker.warm_up();
        while broker.idle_for() < IDLE_EXIT {
            thread::sleep(Duration::from_secs(30));
        }
        drop(server);
        0
    }
}

#[cfg(not(any(unix, windows)))]
mod transport {
    use super::{one_shot, Options};

    pub fn send(o: &Options, line: &str) -> String {
        one_shot(o, line)
    }

    pub fn daemon(_: &Options) -> i32 {
        eprintln!("ncue daemon: unsupported platform");
        1
    }
}

pub fn run(args: &[String]) -> i32 {
    let usage_error = |message: String| {
        eprintln!("ncue: {message} (try `ncue {} -h`)", args[0]);
        2
    };
    let options = match parse_options(args) {
        Ok(Some(o)) => o,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => return usage_error(e),
    };
    if options.command == "daemon" {
        return transport::daemon(&options);
    }
    let line = match request_line(&options) {
        Ok(l) => l,
        Err(e) => return usage_error(e),
    };
    let response = transport::send(&options, &line);
    println!("{response}");
    let ok = parse(&response)
        .and_then(|v| v.get("ok").and_then(Value::as_bool))
        .unwrap_or(false);
    i32::from(!ok)
}
