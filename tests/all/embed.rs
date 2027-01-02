use std::io::{Read, Write};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ncue::cli::{parse_cli_args, CliAction, Mode};
use ncue::embed::{encode_frame, parse_flat_object, EmbedSurface, JsonValue, Theme};
use ncue::gui::common::DrawSurface;

#[test]
fn embed_cli_arguments_are_parsed_and_validated() {
    let parse = |args: &[&str]| parse_cli_args(args.iter().map(|s| s.to_string()).collect());
    let Ok(CliAction::Run(cli)) = parse(&[
        "--embed", "--width", "900", "--height", "600", "--scale", "1.5", "--theme", "light",
    ]) else {
        panic!("embed args must parse");
    };
    assert_eq!(cli.mode, Mode::Embed);
    assert_eq!((cli.embed.width, cli.embed.height), (900, 600));
    assert!(cli.embed.light && cli.probe_ssh);
    assert_eq!(cli.embed.scale, 1.5);
    assert!(parse(&["--embed", "--theme", "blue"]).is_err());
    assert!(parse(&["--embed", "--scale", "0"]).is_err());
}

#[test]
fn flat_json_and_frame_encodings() {
    let fields = parse_flat_object(r#"{"op":"key","text":"a\"\u0041","ctrl":false,"x":-3}"#)
        .expect("valid object");
    assert_eq!(fields[0], ("op".into(), JsonValue::Str("key".into())));
    assert_eq!(fields[1], ("text".into(), JsonValue::Str("a\"A".into())));
    assert_eq!(fields[2], ("ctrl".into(), JsonValue::Bool(false)));
    assert_eq!(fields[3], ("x".into(), JsonValue::Num(-3.0)));
    for bad in ["", "[1]", "{\"op\"", "{\"op\":{}}"] {
        assert!(parse_flat_object(bad).is_none(), "{bad:?}");
    }

    let solid = encode_frame(4, 2, &[0xff11_2233; 8]);
    assert_eq!(&solid[..6], b"LCEM\x01\x02");
    assert_eq!(decode(2, &solid[12..]), (4, 2, vec![0xff11_2233; 8]));

    let noisy: Vec<u32> = (0..8).map(|i| 0xff00_0000 | i).collect();
    let raw = encode_frame(4, 2, &noisy);
    assert_eq!(raw[5], 1, "raw when run-length pairs would be larger");
    assert_eq!(decode(1, &raw[12..]), (4, 2, noisy));
}

#[test]
fn software_surface_scales_glyphs_and_remaps_theme() {
    let light = Theme {
        light: true,
        accent: Some(0x123456),
        ..Theme::default()
    };
    assert_eq!(light.color(ncue::gui::common::BG), 0xfff6_f8fa);
    assert_eq!(light.color(ncue::gui::common::ACCENT), 0xff12_3456);
    assert_eq!(Theme::default().color(0x0b0f14), 0xff0b_0f14);

    for scale in [1.0, 1.5, 2.0] {
        let (w, h) = ((800.0 * scale) as u32, (500.0 * scale) as u32);
        let mut surf = EmbedSurface::new(w, h, scale, Theme::default());
        assert_eq!(surf.logical_size(), (800, 500));
        surf.text(10, 20, "M", 0xffffff);
        let lit = surf.pixels.iter().filter(|&&p| p != 0xff0b_0f14).count();
        assert!(lit as f64 > 15.0 * scale * scale, "scale {scale}: {lit}");
    }
    // A tab smaller than the layout minimum is scaled down instead of clipped.
    let small = EmbedSurface::new(380, 480, 2.0, Theme::default());
    assert_eq!(small.logical_size().0, 760);
}

fn decode(kind: u8, payload: &[u8]) -> (u32, u32, Vec<u32>) {
    let word = |o: usize| u32::from_le_bytes(payload[o..o + 4].try_into().unwrap());
    let pixels = if kind == 1 {
        (8..payload.len()).step_by(4).map(word).collect()
    } else {
        (8..payload.len())
            .step_by(8)
            .flat_map(|o| std::iter::repeat_n(word(o + 4), word(o) as usize))
            .collect()
    };
    (word(0), word(4), pixels)
}

fn packets(mut out: ChildStdout) -> Receiver<(u8, Vec<u8>)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut head = [0u8; 12];
        while out.read_exact(&mut head).is_ok() {
            assert_eq!(&head[..5], b"LCEM\x01", "stdout carries only packets");
            let mut body = vec![0; u32::from_le_bytes(head[8..].try_into().unwrap()) as usize];
            if out.read_exact(&mut body).is_err() || tx.send((head[5], body)).is_err() {
                break;
            }
        }
    });
    rx
}

/// Next packet for which `want` returns a value; other packets are skipped.
fn wait<T>(rx: &Receiver<(u8, Vec<u8>)>, mut want: impl FnMut(u8, &[u8]) -> Option<T>) -> T {
    loop {
        let (kind, body) = rx.recv_timeout(Duration::from_secs(20)).expect("packet");
        if let Some(v) = want(kind, &body) {
            return v;
        }
    }
}

fn frame_of(rx: &Receiver<(u8, Vec<u8>)>, w: u32, corner: u32) {
    wait(rx, |kind, body| {
        if kind == 3 {
            return None;
        }
        let (fw, fh, pixels) = decode(kind, body);
        assert_eq!(pixels.len(), (fw * fh) as usize);
        (fw == w && pixels[pixels.len() - 1] == corner).then_some(())
    });
}

#[test]
fn embed_session_speaks_the_protocol_end_to_end() {
    let dir = std::env::temp_dir().join(format!("ncue-embed-{}", std::process::id()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_ncue"))
        .args(["--embed", "--width", "800", "--height", "600", "--interval", "250"])
        .args(["--no-probe-ssh", "--ssh-config", "/nonexistent/ncue_embed_test"])
        // Keeps the test off the socket and policy of the person running it.
        .env("NCUE_CACHE_SOCK", dir.join("cache.sock"))
        .env("NCUE_POLICY_PATH", dir.join("policy.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn embed");
    let mut stdin = child.stdin.take().unwrap();
    let rx = packets(child.stdout.take().unwrap());
    let mut send = |line: &str| writeln!(stdin, "{line}").unwrap();

    let (kind, body) = rx.recv_timeout(Duration::from_secs(20)).expect("ready");
    assert_eq!(kind, 3);
    let ready = String::from_utf8(body).unwrap();
    assert!(ready.starts_with(r#"{"ev":"ready","name":"ncue""#), "{ready}");
    frame_of(&rx, 800, 0xff0b_0f14);

    send("not json");
    send(r#"{"op":"resize","w":1000,"h":700,"scale":1.25}"#);
    send(r#"{"op":"theme","mode":"light"}"#);
    frame_of(&rx, 1000, 0xfff6_f8fa);
    send(r#"{"op":"theme","mode":"dark","bg":4278190335}"#);
    frame_of(&rx, 1000, 0xff00_00ff);

    // Parked: nothing is painted until focus returns.
    send(r#"{"op":"focus","focused":false}"#);
    std::thread::sleep(Duration::from_millis(600));
    while rx.try_recv().is_ok() {}
    assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
    send(r#"{"op":"focus","focused":true}"#);
    frame_of(&rx, 1000, 0xff00_00ff);

    // Top-level Escape asks the host to close; ncue keeps running.
    send(r#"{"op":"key","key":"Escape"}"#);
    wait(&rx, |kind, body| {
        (kind == 3 && body == br#"{"ev":"close"}"#).then_some(())
    });
    assert!(child.try_wait().unwrap().is_none());
    send(r#"{"op":"close"}"#);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn embed_exits_cleanly_on_stdin_eof() {
    let out = Command::new(env!("CARGO_BIN_EXE_ncue"))
        .args(["--embed", "--no-probe-ssh"])
        .stdin(Stdio::null())
        .output()
        .expect("run embed");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(&out.stdout[..4], b"LCEM");
}

#[test]
fn every_palette_color_has_a_light_replacement() {
    let light = Theme {
        light: true,
        ..Theme::default()
    };
    let mut checked = 0;
    for line in include_str!("../../src/gui.rs").lines() {
        let Some((name, value)) = line
            .trim()
            .strip_prefix("pub const ")
            .and_then(|l| l.split_once(": u32 = 0x"))
        else {
            continue;
        };
        let dark = u32::from_str_radix(value.trim_end_matches(';'), 16).expect("hex color");
        assert_ne!(light.color(dark), 0xff00_0000 | dark, "{name} stays dark");
        checked += 1;
    }
    assert!(checked >= 40, "palette scan found only {checked} colors");
}

/// `ncue --embed` against a stand-in `nvidia-smi` whose process query is slow.
#[cfg(unix)]
struct SlowProcessQuery {
    child: std::process::Child,
    rx: Receiver<(u8, Vec<u8>)>,
    dir: std::path::PathBuf,
    spawned: std::time::Instant,
}

#[cfg(unix)]
impl SlowProcessQuery {
    fn spawn(tag: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ncue-slow-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let smi = dir.join("nvidia-smi");
        std::fs::write(
            &smi,
            "#!/bin/sh\ncase \"$1\" in\n\
             --query-gpu=*) echo '0, Fake GPU, 7, 3, 100, 1000, 30, 10.0, 100.0, 30, GPU-x' ;;\n\
             pmon) sleep 1.8; echo '    0     1    C    100     0    fake' ;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&smi, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let spawned = std::time::Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_ncue"))
            // No periodic tick: every frame comes from the start-up collection.
            .args(["--embed", "--width", "800", "--height", "600", "--interval", "60000"])
            .args(["--no-probe-ssh", "--ssh-config", "/nonexistent/ncue_embed_test"])
            .env("PATH", format!("{}:{path}", dir.display()))
            .env("NCUE_CACHE_SOCK", dir.join("cache.sock"))
            .env("NCUE_POLICY_PATH", dir.join("policy.json"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn embed");
        let rx = packets(child.stdout.take().unwrap());
        Self {
            child,
            rx,
            dir,
            spawned,
        }
    }

    fn frame(&self) -> Vec<u8> {
        wait(&self.rx, |kind, body| (kind != 3).then(|| body.to_vec()))
    }

    fn finish(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
#[test]
fn embed_paints_before_the_slow_process_query_and_completes_it_without_waiting_a_tick() {
    let embed = SlowProcessQuery::spawn("first");
    let first = embed.frame();
    let waited = embed.spawned.elapsed();
    assert!(waited < Duration::from_millis(1500), "first frame took {waited:?}");
    assert_ne!(embed.frame(), first, "the full collection repaints");
    embed.finish();
}

#[cfg(unix)]
#[test]
fn embed_first_frame_does_not_block_on_slow_nvidia_smi() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("ncue-slow-gpu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let smi = dir.join("nvidia-smi");
    // Even `--query-gpu` sleeps 1.5s; frame 1 must paint without waiting for it.
    std::fs::write(
        &smi,
        "#!/bin/sh\nsleep 1.5\ncase \"$1\" in\n\
         --query-gpu=*) echo '0, Fake GPU, 7, 3, 100, 1000, 30, 10.0, 100.0, 30, GPU-x' ;;\n\
         pmon) echo '    0     1    C    100     0    fake' ;;\n\
         esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&smi, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let spawned = std::time::Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ncue"))
        .args(["--embed", "--width", "800", "--height", "600", "--interval", "60000"])
        .args(["--no-probe-ssh", "--ssh-config", "/nonexistent/ncue_embed_test"])
        .env("PATH", format!("{}:{path}", dir.display()))
        .env("NCUE_CACHE_SOCK", dir.join("cache.sock"))
        .env("NCUE_POLICY_PATH", dir.join("policy.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn embed");
    let rx = packets(child.stdout.take().unwrap());
    let first = wait(&rx, |kind, body| (kind != 3).then(|| body.to_vec()));
    let waited = spawned.elapsed();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!first.is_empty());
    assert!(
        waited < Duration::from_millis(500),
        "first frame blocked on slow nvidia-smi: {waited:?}"
    );
}

#[cfg(unix)]
#[test]
fn embed_close_does_not_wait_for_a_collection_in_progress() {
    let mut embed = SlowProcessQuery::spawn("close");
    embed.frame();
    std::thread::sleep(Duration::from_millis(600));
    let asked = std::time::Instant::now();
    writeln!(embed.child.stdin.take().unwrap(), r#"{{"op":"close"}}"#).unwrap();
    assert_eq!(embed.child.wait().unwrap().code(), Some(0));
    let waited = asked.elapsed();
    assert!(waited < Duration::from_millis(500), "close took {waited:?}");
    embed.finish();
}
