use std::path::PathBuf;
use std::process::{Command, Stdio};

use ncue::cli::{parse_cli_args, CliAction, Mode};

#[test]
fn cli_exit_code_contracts() {
    let bin = env!("CARGO_BIN_EXE_ncue");

    // 1. `ncue version` -> exit 0
    let ver = Command::new(bin)
        .arg("version")
        .output()
        .expect("run version");
    assert_eq!(ver.status.code(), Some(0));
    let ver_out = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_out.starts_with("ncue "), "version stdout: {ver_out}");

    // 2. Conflicting modes `ncue top --json` -> exit 2
    let conflict = Command::new(bin)
        .args(["top", "--json"])
        .output()
        .expect("run top --json");
    assert_eq!(conflict.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&conflict.stderr).contains("conflicting mode"),
        "conflict stderr: {}",
        String::from_utf8_lossy(&conflict.stderr)
    );

    // 3. Offline/missing SSH host `ncue ssh __missing__` -> exit 1 with stderr
    let ssh_missing = Command::new(bin)
        .args(["ssh", "__missing__"])
        .output()
        .expect("run ssh __missing__");
    assert_eq!(ssh_missing.status.code(), Some(1));
    let ssh_err = String::from_utf8_lossy(&ssh_missing.stderr);
    assert!(
        !ssh_err.trim().is_empty() && ssh_err.contains("__missing__"),
        "expected clean stderr for offline ssh host, got stderr={ssh_err:?} stdout={:?}",
        String::from_utf8_lossy(&ssh_missing.stdout)
    );

    // 4. Non-TTY `ncue tui` -> exit 2
    let tui_non_tty = Command::new(bin)
        .arg("tui")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run tui");
    assert_eq!(tui_non_tty.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&tui_non_tty.stderr).contains("interactive terminal"),
        "tui stderr: {}",
        String::from_utf8_lossy(&tui_non_tty.stderr)
    );

    // 5. Detached `ncue web --port 0` without `--fg` -> exit 2
    let web_port0 = Command::new(bin)
        .args(["web", "--port", "0", "--no-open"])
        .output()
        .expect("run web --port 0");
    assert_eq!(web_port0.status.code(), Some(2));
    let web_err = String::from_utf8_lossy(&web_port0.stderr);
    assert!(
        web_err.contains("--fg") && web_err.contains("--port 0"),
        "web --port 0 stderr: {web_err}"
    );

    // 6. `ncue -h` still prints full help including COMMANDS:
    let help = Command::new(bin).arg("-h").output().expect("run -h");
    assert_eq!(help.status.code(), Some(0));
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(
        help_out.contains("COMMANDS:") && help_out.contains("OPTIONS:"),
        "help stdout: {help_out}"
    );

    // 7. Headless `DISPLAY="" WAYLAND_DISPLAY="" ncue` prints a single concise line mentioning `ncue -h`
    #[cfg(unix)]
    {
        let headless = Command::new(bin)
            .env("DISPLAY", "")
            .env("WAYLAND_DISPLAY", "")
            .env("SSH_TTY", "/dev/pts/0")
            .output()
            .expect("run headless ncue");
        assert_eq!(headless.status.code(), Some(0));
        let out = String::from_utf8_lossy(&headless.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "expected single concise startup line, got {} lines: {out:?}",
            lines.len()
        );
        assert!(
            lines[0].contains("no X11 DISPLAY found")
                && lines[0].contains("ncue -h")
                && !out.contains("COMMANDS:"),
            "unexpected headless output: {out:?}"
        );

        let wayland = Command::new(bin)
            .env("DISPLAY", "")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .output()
            .expect("run wayland-only ncue");
        assert_eq!(wayland.status.code(), Some(0));
        let wout = String::from_utf8_lossy(&wayland.stdout);
        let wlines: Vec<&str> = wout.lines().collect();
        assert_eq!(
            wlines.len(),
            1,
            "expected single concise wayland line, got {} lines: {wout:?}",
            wlines.len()
        );
        assert!(
            wlines[0].contains("Wayland-only")
                && wlines[0].contains("ncue -h")
                && !wout.contains("COMMANDS:"),
            "unexpected wayland output: {wout:?}"
        );
    }
}

fn parse(args: &[&str]) -> Result<CliAction, String> {
    parse_cli_args(args.iter().map(|s| s.to_string()).collect())
}

#[test]
fn cli_parser_defaults_and_probe_ssh_matrix() {
    let CliAction::Run(gui) = parse(&[]).expect("default gui") else {
        panic!("expected Run");
    };
    assert_eq!(gui.mode, Mode::Gui);
    assert_eq!(gui.bind, "127.0.0.1");
    assert_eq!(gui.port, 8792);
    assert_eq!(gui.interval_ms, 1000);
    assert!(!gui.fg);
    assert!(!gui.no_open);
    assert!(gui.probe_ssh);
    assert!(gui.ssh_config.is_none());
    assert!(gui.nodes.is_empty());

    let cases: &[(&[&str], Mode, bool)] = &[
        (&["web"], Mode::Web, true),
        (&["serve"], Mode::Web, true),
        (&["--serve", "--no-probe-ssh"], Mode::Web, false),
        (&["--web", "--no-probe-ssh"], Mode::Web, false),
        (&["ssh"], Mode::Ssh(None), true),
        (&["ssh", "gpu1/node02"], Mode::Ssh(Some("gpu1/node02".into())), false),
        (
            &["ssh", "gpu1", "--probe-ssh"],
            Mode::Ssh(Some("gpu1".into())),
            true,
        ),
        (&["top"], Mode::Top, false),
        (&["mem"], Mode::Top, false),
        (&["gpu"], Mode::Gpu, false),
        (&["tui"], Mode::Tui, false),
        (&["--tui", "--probe-ssh"], Mode::Tui, true),
        (&["once"], Mode::Once, false),
        (&["--once"], Mode::Once, false),
        (&["json"], Mode::Json, false),
        (&["--json"], Mode::Json, false),
    ];

    for (args, expected_mode, expected_probe) in cases {
        let CliAction::Run(cli) = parse(args).expect("parse args") else {
            panic!("expected Run for {args:?}");
        };
        assert_eq!(cli.mode, *expected_mode, "mode mismatch for {args:?}");
        assert_eq!(
            cli.probe_ssh, *expected_probe,
            "probe_ssh mismatch for {args:?}"
        );
    }
}

#[test]
fn cli_parser_options_clamping_and_nodes_csv() {
    let CliAction::Run(low) = parse(&[
        "--web",
        "--gui-fg",
        "--no-open",
        "--read-only",
        "--token",
        "my-secret",
        "--bind",
        "0.0.0.0",
        "--port",
        "9001",
        "--interval",
        "50",
        "--ssh-config",
        "/etc/ssh/custom_config",
        "--nodes",
        " node-a , , node-b ,node-c ",
    ])
    .expect("parse options") else {
        panic!("expected Run");
    };
    assert_eq!(low.mode, Mode::Web);
    assert!(low.fg);
    assert!(low.no_open);
    assert!(low.read_only);
    assert_eq!(low.token.as_deref(), Some("my-secret"));
    assert_eq!(low.bind, "0.0.0.0");
    assert_eq!(low.port, 9001);
    assert_eq!(low.interval_ms, 250);
    assert_eq!(low.ssh_config, Some(PathBuf::from("/etc/ssh/custom_config")));
    assert_eq!(low.nodes, vec!["node-a", "node-b", "node-c"]);

    let CliAction::Run(high) = parse(&["--interval", "99999", "--fg"]).expect("parse high interval")
    else {
        panic!("expected Run");
    };
    assert_eq!(high.interval_ms, 10_000);
    assert!(high.fg);
}

#[test]
fn cli_parser_help_version_and_error_cases() {
    assert_eq!(parse(&["help"]), Ok(CliAction::Help));
    assert_eq!(parse(&["-h"]), Ok(CliAction::Help));
    assert_eq!(parse(&["--help"]), Ok(CliAction::Help));
    assert_eq!(parse(&["version"]), Ok(CliAction::Version));
    assert_eq!(parse(&["-V"]), Ok(CliAction::Version));
    assert_eq!(parse(&["--version"]), Ok(CliAction::Version));

    let err_cases: &[(&[&str], &str)] = &[
        (&["top", "gpu"], "conflicting mode"),
        (&["--port"], "--port requires a value"),
        (&["--port", "not-a-port"], "invalid --port"),
        (&["--token"], "--token requires a value"),
        (&["--token", "   "], "--token cannot be empty"),
        (&["--bind"], "--bind requires a value"),
        (&["--interval"], "--interval requires a value"),
        (&["--interval", "abc"], "invalid --interval"),
        (&["--ssh-config"], "--ssh-config requires a path"),
        (&["--nodes"], "--nodes requires comma-separated hosts"),
        (&["ssh", "host1", "host2"], "unknown argument: host2"),
        (&["--bogus-flag"], "unknown argument: --bogus-flag"),
    ];

    for (args, expected_substr) in err_cases {
        let err = parse(args).expect_err("expected error");
        assert!(
            err.contains(expected_substr),
            "for {args:?}: expected `{expected_substr}` in `{err}`"
        );
    }
}
