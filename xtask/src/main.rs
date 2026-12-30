//! Pure Rust zero-dependency build, quality gate, parallel cross-release, and budget runner
//! for `ncue` (`cargo xtask gate | release | budget`).

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_BIN_BYTES: u64 = 1024 * 1024; // 1 MiB
const MAX_RSS_KIB: u64 = 5 * 1024; // 5 MiB

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let root = repo_root();
    let res = match args.first().map(String::as_str) {
        Some("gate") => cmd_gate(&root, &args[1..]),
        Some("release") => cmd_release(&root, &args[1..]),
        Some("budget") => cmd_budget(&root, &args[1..]),
        Some("-h" | "--help" | "help") | None => {
            print_help();
            Ok(())
        }
        Some(other) => Err(format!("unknown xtask command `{other}` (try `cargo xtask help`)")),
    };
    if let Err(e) = res {
        eprintln!("xtask error: {e}");
        std::process::exit(1);
    }
}

fn print_help() {
    println!(
        "\
ncue xtask (100% pure Rust, zero external crates)

USAGE:
  cargo xtask gate [--fast | --budget | --full]
      --fast    (default) cargo clippy -D warnings + cargo test
      --budget  include fast Linux release build + <=1 MiB / <=5 MiB RSS check
      --full    include parallel Linux+Windows release build + budget check

  cargo xtask release [--fast] [--linux-only | --win-only] [--sequential]
      Build ultra-slim Linux/Windows binaries in parallel, enforce <=1 MiB, write SHA256SUMS.txt

  cargo xtask budget [--bin <PATH>] [--fast | --profile <NAME>]
      Verify <=1 MiB binary size and <=5 MiB runtime RSS"
    );
}

fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or(manifest_dir)
}

fn detect_real_home() -> PathBuf {
    #[cfg(unix)]
    {
        if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
            let uid_str = Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if !uid_str.is_empty() {
                for line in passwd.lines() {
                    let cols: Vec<&str> = line.split(':').collect();
                    if cols.len() >= 6 && cols[2] == uid_str && Path::new(cols[5]).exists() {
                        return PathBuf::from(cols[5]);
                    }
                }
            }
        }
    }
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

struct ToolchainInfo {
    rustup_home: PathBuf,
    cargo_home: PathBuf,
    path_env: String,
    use_nightly_build_std: bool,
    rust_lld: PathBuf,
    gcc_ld_dir: PathBuf,
    has_linux_lld: bool,
}

fn resolve_toolchain() -> ToolchainInfo {
    let real_home = detect_real_home();
    let rustup_home = env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| real_home.join(".rustup"));
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| real_home.join(".cargo"));
    let cur_path = env::var("PATH").unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    let path_env = format!("{}{sep}{cur_path}", cargo_home.join("bin").display());

    let nightly_tc = rustup_home.join("toolchains/nightly-x86_64-unknown-linux-gnu");
    let nightly_std = nightly_tc.join("lib/rustlib/src/rust/library/std");
    let use_nightly_build_std =
        env::var("NCUE_STABLE_ONLY").as_deref() != Ok("1") && nightly_std.exists();

    let active_tc = if use_nightly_build_std {
        nightly_tc
    } else {
        rustup_home.join("toolchains/stable-x86_64-unknown-linux-gnu")
    };
    let bin_dir = active_tc.join("lib/rustlib/x86_64-unknown-linux-gnu/bin");
    let rust_lld = bin_dir.join("rust-lld");
    let gcc_ld_dir = bin_dir.join("gcc-ld");
    let has_linux_lld = gcc_ld_dir.join("ld.lld").exists();

    ToolchainInfo {
        rustup_home,
        cargo_home,
        path_env,
        use_nightly_build_std,
        rust_lld,
        gcc_ld_dir,
        has_linux_lld,
    }
}

fn base_cmd(program: &str, root: &Path, tc: &ToolchainInfo) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(root)
        .env("RUSTUP_HOME", &tc.rustup_home)
        .env("CARGO_HOME", &tc.cargo_home)
        .env("PATH", &tc.path_env);
    cmd
}

struct StepResult {
    name: &'static str,
    ok: bool,
    elapsed: Duration,
    detail: String,
    stdout: String,
    stderr: String,
}

fn run_step(
    name: &'static str,
    mut cmd: Command,
    summarize: impl FnOnce(&str, &str) -> String,
) -> StepResult {
    let t0 = Instant::now();
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let ok = out.status.success();
            let detail = if ok {
                summarize(&stdout, &stderr)
            } else {
                format!("exit={}", out.status.code().unwrap_or(-1))
            };
            StepResult {
                name,
                ok,
                elapsed: t0.elapsed(),
                detail,
                stdout,
                stderr,
            }
        }
        Err(e) => StepResult {
            name,
            ok: false,
            elapsed: t0.elapsed(),
            detail: format!("spawn error: {e}"),
            stdout: String::new(),
            stderr: String::new(),
        },
    }
}

fn summarize_cargo_test(stdout: &str, stderr: &str) -> String {
    let mut passed = 0u64;
    let mut failed = 0u64;
    let mut ignored = 0u64;
    let mut suites = 0u64;
    for line in stdout.lines().chain(stderr.lines()) {
        if let Some(rest) = line.strip_prefix("test result:") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            for w in parts.windows(2) {
                if let Ok(n) = w[0].parse::<u64>() {
                    if w[1].starts_with("passed") {
                        passed += n;
                    } else if w[1].starts_with("failed") {
                        failed += n;
                    } else if w[1].starts_with("ignored") {
                        ignored += n;
                    }
                }
            }
            suites += 1;
        }
    }
    if suites > 0 {
        format!("{passed} passed, {failed} failed, {ignored} ignored ({suites} suites)")
    } else {
        "ok".to_string()
    }
}

fn cmd_gate(root: &Path, args: &[String]) -> Result<(), String> {
    let t0 = Instant::now();
    let mut full = false;
    let mut budget = false;
    for a in args {
        match a.as_str() {
            "--fast" => {}
            "--budget" => budget = true,
            "--full" => {
                full = true;
                budget = true;
            }
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            other => return Err(format!("unknown gate arg: {other}")),
        }
    }

    let tc = resolve_toolchain();
    let mut results: Vec<StepResult> = Vec::new();

    let mut clippy_cmd = base_cmd("cargo", root, &tc);
    clippy_cmd.args(["clippy", "--all-targets", "--", "-D", "warnings"]);
    let clippy = run_step("rust-clippy", clippy_cmd, |_, _| "0 warnings".into());
    let clippy_ok = clippy.ok;
    results.push(clippy);

    if clippy_ok {
        let mut test_cmd = base_cmd("cargo", root, &tc);
        test_cmd.arg("test");
        results.push(run_step("rust-test", test_cmd, summarize_cargo_test));
    }

    if results.iter().all(|r| r.ok) && budget {
        let rel_t0 = Instant::now();
        let rel_args: Vec<String> = if full {
            Vec::new()
        } else {
            vec!["--fast".into(), "--linux-only".into()]
        };
        let rel_res = run_release_inner(root, &rel_args, false);
        match rel_res {
            Ok(summary) => {
                results.push(StepResult {
                    name: if full { "release-full" } else { "release-fast" },
                    ok: true,
                    elapsed: rel_t0.elapsed(),
                    detail: summary,
                    stdout: String::new(),
                    stderr: String::new(),
                });
                let bud_t0 = Instant::now();
                let bud_args: Vec<String> = if full {
                    Vec::new()
                } else {
                    vec!["--fast".into()]
                };
                match run_budget_inner(root, &bud_args, true) {
                    Ok(bsum) => results.push(StepResult {
                        name: "budget",
                        ok: true,
                        elapsed: bud_t0.elapsed(),
                        detail: bsum,
                        stdout: String::new(),
                        stderr: String::new(),
                    }),
                    Err(e) => results.push(StepResult {
                        name: "budget",
                        ok: false,
                        elapsed: bud_t0.elapsed(),
                        detail: e,
                        stdout: String::new(),
                        stderr: String::new(),
                    }),
                }
            }
            Err(e) => results.push(StepResult {
                name: if full { "release-full" } else { "release-fast" },
                ok: false,
                elapsed: rel_t0.elapsed(),
                detail: e,
                stdout: String::new(),
                stderr: String::new(),
            }),
        }
    }

    let mode_tag = if full {
        "full"
    } else if budget {
        "fast+budget"
    } else {
        "fast"
    };
    println!("\n==> ncue gate summary (pure Rust, mode={mode_tag})");
    for r in &results {
        let tag = if r.ok { "PASS" } else { "FAIL" };
        println!(
            "  {tag}  {:<13} {:>5.2}s  {}",
            r.name,
            r.elapsed.as_secs_f64(),
            r.detail
        );
    }
    println!(
        "  TOTAL {:<12} {:>5.2}s",
        "",
        t0.elapsed().as_secs_f64()
    );

    let failed: Vec<&StepResult> = results.iter().filter(|r| !r.ok).collect();
    if !failed.is_empty() {
        for f in failed {
            eprintln!("\n--- FAIL: {} ---", f.name);
            if !f.stdout.trim().is_empty() {
                eprintln!("{}", f.stdout.trim_end());
            }
            if !f.stderr.trim().is_empty() {
                eprintln!("{}", f.stderr.trim_end());
            }
        }
        return Err("one or more gate checks failed".into());
    }
    Ok(())
}

struct TargetBuildResult {
    name: &'static str,
    size_bytes: u64,
    sha256_hex: String,
    elapsed: Duration,
}

fn cmd_release(root: &Path, args: &[String]) -> Result<(), String> {
    let _ = run_release_inner(root, args, true)?;
    Ok(())
}

fn run_release_inner(root: &Path, args: &[String], verbose: bool) -> Result<String, String> {
    let total_t0 = Instant::now();
    let mut fast = false;
    let mut linux_only = false;
    let mut win_only = false;
    let mut sequential = false;

    for a in args {
        match a.as_str() {
            "--fast" => fast = true,
            "--linux-only" => linux_only = true,
            "--win-only" => win_only = true,
            "--sequential" => sequential = true,
            "-h" | "--help" => {
                print_help();
                return Ok("help".into());
            }
            other => return Err(format!("unknown release arg: {other}")),
        }
    }
    if linux_only && win_only {
        return Err("--linux-only and --win-only are mutually exclusive".into());
    }
    let build_linux = !win_only;
    let build_win = !linux_only;

    let dist_dir = root.join("dist");
    fs::create_dir_all(&dist_dir).map_err(|e| format!("mkdir dist failed: {e}"))?;

    let tc = resolve_toolchain();
    let target_root = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let profile_name = if fast { "release-fast" } else { "release" };
    let run_parallel = build_linux && build_win && !sequential;

    let (linux_res, win_res) = if run_parallel {
        if verbose {
            println!("==> Running Linux + Windows builds in parallel (profile={profile_name})");
        }
        thread::scope(|s| {
            let l_handle = s.spawn(|| {
                build_linux_target(root, &dist_dir, &target_root, &tc, fast, false)
            });
            let w_handle = s.spawn(|| {
                build_win_target(root, &dist_dir, &target_root, &tc, fast, false)
            });
            let l = l_handle
                .join()
                .map_err(|_| "linux build thread panicked".to_string())??;
            let w = w_handle
                .join()
                .map_err(|_| "windows build thread panicked".to_string())??;
            Ok::<_, String>((Some(l), Some(w)))
        })?
    } else {
        let l = if build_linux {
            Some(build_linux_target(
                root,
                &dist_dir,
                &target_root,
                &tc,
                fast,
                verbose,
            )?)
        } else {
            None
        };
        let w = if build_win {
            Some(build_win_target(
                root,
                &dist_dir,
                &target_root,
                &tc,
                fast,
                verbose,
            )?)
        } else {
            None
        };
        (l, w)
    };

    let mut summary_parts = Vec::new();
    let mut built_map: Vec<(&'static str, String)> = Vec::new();
    for res in [&linux_res, &win_res].into_iter().flatten() {
        let kib = res.size_bytes as f64 / 1024.0;
        if verbose {
            println!(
                "PASS  {}: {:.1} KiB ({} bytes) <= 1024 KiB  sha256={}...",
                res.name,
                kib,
                res.size_bytes,
                &res.sha256_hex[..12]
            );
        }
        let short = if res.name.contains("linux") {
            "linux"
        } else {
            "win"
        };
        summary_parts.push(format!("{short} {kib:.1} KiB"));
        built_map.push((res.name, res.sha256_hex.clone()));
    }

    // Write dist/SHA256SUMS.txt
    let mut sums = Vec::new();
    for name in ["ncue-linux-x86_64", "ncue-windows-x86_64.exe"] {
        let p = dist_dir.join(name);
        if p.exists() {
            let h = if let Some((_, hex)) = built_map.iter().find(|(n, _)| *n == name) {
                hex.clone()
            } else {
                sha256_file(&p)?
            };
            sums.push(format!("{h}  {name}"));
        }
    }
    fs::write(dist_dir.join("SHA256SUMS.txt"), format!("{}\n", sums.join("\n")))
        .map_err(|e| format!("write SHA256SUMS.txt failed: {e}"))?;

    if verbose {
        println!(
            "\n==> Timing breakdown (profile={profile_name}, parallel={}, linker={})",
            if run_parallel { "yes" } else { "no" },
            if tc.has_linux_lld { "rust-lld" } else { "default" }
        );
        if let Some(ref l) = linux_res {
            println!(
                "    linux   : {:.2}s  ({:.1} KiB)",
                l.elapsed.as_secs_f64(),
                l.size_bytes as f64 / 1024.0
            );
        }
        if let Some(ref w) = win_res {
            println!(
                "    windows : {:.2}s  ({:.1} KiB)",
                w.elapsed.as_secs_f64(),
                w.size_bytes as f64 / 1024.0
            );
        }
        println!("    total   : {:.2}s", total_t0.elapsed().as_secs_f64());
        println!("==> Release artifacts ready in {}", dist_dir.display());
    }

    Ok(summary_parts.join(", "))
}

fn build_linux_target(
    root: &Path,
    dist_dir: &Path,
    target_root: &Path,
    tc: &ToolchainInfo,
    fast: bool,
    stream_direct: bool,
) -> Result<TargetBuildResult, String> {
    let t0 = Instant::now();
    let target = "x86_64-unknown-linux-gnu";
    let profile_name = if fast { "release-fast" } else { "release" };

    let mut flags: Vec<String> = Vec::new();
    if tc.use_nightly_build_std {
        flags.extend([
            "-Z".into(),
            "unstable-options".into(),
            "-C".into(),
            "panic=immediate-abort".into(),
            "-Z".into(),
            "location-detail=none".into(),
            "-Z".into(),
            "fmt-debug=none".into(),
        ]);
    }
    flags.extend(["-C".into(), "force-unwind-tables=no".into()]);
    if tc.has_linux_lld {
        flags.extend([
            "-C".into(),
            format!("link-arg=-B{}", tc.gcc_ld_dir.display()),
            "-C".into(),
            "link-arg=-fuse-ld=lld".into(),
        ]);
    }
    flags.extend(["-C".into(), "link-arg=-Wl,--gc-sections,--as-needed".into()]);

    let mut cmd = base_cmd("cargo", root, tc);
    if tc.use_nightly_build_std {
        cmd.arg("+nightly");
    }
    cmd.arg("build");
    if fast {
        cmd.args(["--profile", "release-fast"]);
    } else {
        cmd.arg("--release");
    }
    cmd.args(["--target", target]);
    if tc.use_nightly_build_std {
        cmd.args([
            "-Z",
            "build-std=std,panic_abort",
            "-Z",
            "build-std-features=optimize_for_size",
        ]);
    }
    cmd.env("CARGO_TARGET_DIR", target_root)
        .env("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", flags.join(" "));

    run_build_cmd("linux", cmd, stream_direct)?;

    let src = target_root.join(target).join(profile_name).join("ncue");
    let dst = dist_dir.join("ncue-linux-x86_64");
    copy_atomic(&src, &dst)?;

    let mirror_dir = target_root.join("release");
    let _ = fs::create_dir_all(&mirror_dir);
    let _ = copy_atomic(&src, &mirror_dir.join("ncue"));

    let size_bytes = fs::metadata(&dst)
        .map_err(|e| format!("stat {} failed: {e}", dst.display()))?
        .len();
    if size_bytes > MAX_BIN_BYTES {
        return Err(format!(
            "ncue-linux-x86_64 exceeds 1 MiB budget: {size_bytes} bytes"
        ));
    }
    Ok(TargetBuildResult {
        name: "ncue-linux-x86_64",
        size_bytes,
        sha256_hex: sha256_file(&dst)?,
        elapsed: t0.elapsed(),
    })
}

fn build_win_target(
    root: &Path,
    dist_dir: &Path,
    target_root: &Path,
    tc: &ToolchainInfo,
    fast: bool,
    stream_direct: bool,
) -> Result<TargetBuildResult, String> {
    let t0 = Instant::now();
    let target = "x86_64-pc-windows-gnu";
    let profile_name = if fast { "release-fast" } else { "release" };
    let win_target_dir = target_root.join("win-cross");

    let mingw_root = env::var_os("NCUE_MINGW_SYSROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| detect_real_home().join(".local/share/ncue-mingw-sysroot/root"));
    let mingw_bin = mingw_root.join("usr/bin");
    let mingw_lib = mingw_root.join("usr/x86_64-w64-mingw32/lib");
    let gcc_lib = mingw_root.join("usr/lib/gcc/x86_64-w64-mingw32/13-win32");

    let mut flags: Vec<String> = Vec::new();
    if tc.use_nightly_build_std {
        flags.extend([
            "-Z".into(),
            "unstable-options".into(),
            "-C".into(),
            "panic=immediate-abort".into(),
            "-Z".into(),
            "location-detail=none".into(),
            "-Z".into(),
            "fmt-debug=none".into(),
        ]);
    }
    if tc.rust_lld.exists() && mingw_lib.exists() && gcc_lib.exists() {
        flags.extend([
            "-C".into(),
            "linker-flavor=ld.lld".into(),
            "-C".into(),
            format!("linker={}", tc.rust_lld.display()),
            "-C".into(),
            "link-self-contained=yes".into(),
            "-L".into(),
            format!("native={}", mingw_lib.display()),
            "-L".into(),
            format!("native={}", gcc_lib.display()),
        ]);
    }

    let mut cmd = base_cmd("cargo", root, tc);
    if tc.use_nightly_build_std {
        cmd.arg("+nightly");
    }
    cmd.arg("build");
    if fast {
        cmd.args(["--profile", "release-fast"]);
    } else {
        cmd.arg("--release");
    }
    cmd.args(["--target", target]);
    if tc.use_nightly_build_std {
        cmd.args([
            "-Z",
            "build-std=std,panic_abort",
            "-Z",
            "build-std-features=optimize_for_size",
        ]);
    }
    cmd.env("CARGO_TARGET_DIR", &win_target_dir);
    if mingw_bin.exists() {
        cmd.env("PATH", format!("{}:{}", mingw_bin.display(), tc.path_env));
    }
    if !flags.is_empty() {
        cmd.env("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS", flags.join(" "));
    }

    run_build_cmd("windows", cmd, stream_direct)?;

    let src = win_target_dir.join(target).join(profile_name).join("ncue.exe");
    let dst = dist_dir.join("ncue-windows-x86_64.exe");
    copy_atomic(&src, &dst)?;

    let size_bytes = fs::metadata(&dst)
        .map_err(|e| format!("stat {} failed: {e}", dst.display()))?
        .len();
    if size_bytes > MAX_BIN_BYTES {
        return Err(format!(
            "ncue-windows-x86_64.exe exceeds 1 MiB budget: {size_bytes} bytes"
        ));
    }
    Ok(TargetBuildResult {
        name: "ncue-windows-x86_64.exe",
        size_bytes,
        sha256_hex: sha256_file(&dst)?,
        elapsed: t0.elapsed(),
    })
}

fn run_build_cmd(label: &str, mut cmd: Command, stream_direct: bool) -> Result<(), String> {
    if stream_direct {
        let status = cmd
            .status()
            .map_err(|e| format!("[{label}] spawn failed: {e}"))?;
        if !status.success() {
            return Err(format!("[{label}] build failed ({status})"));
        }
    } else {
        let out = cmd
            .output()
            .map_err(|e| format!("[{label}] spawn failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("[{label}] build failed ({}):\n{}", out.status, err.trim()));
        }
    }
    Ok(())
}

fn copy_atomic(src: &Path, dst: &Path) -> Result<(), String> {
    let tmp = dst.with_extension(format!("tmp.{}", std::process::id()));
    fs::copy(src, &tmp).map_err(|e| format!("copy {} -> {} failed: {e}", src.display(), tmp.display()))?;
    fs::rename(&tmp, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {} failed: {e}", tmp.display(), dst.display())
    })
}

fn cmd_budget(root: &Path, args: &[String]) -> Result<(), String> {
    let _ = run_budget_inner(root, args, false)?;
    Ok(())
}

fn run_budget_inner(root: &Path, args: &[String], quiet: bool) -> Result<String, String> {
    let t0 = Instant::now();
    let mut bin_path: Option<PathBuf> = env::var_os("NCUE_BIN").map(PathBuf::from);
    let mut profile = "release".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fast" => profile = "release-fast".to_string(),
            "--profile" => {
                i += 1;
                profile = args
                    .get(i)
                    .ok_or("--profile requires a value")?
                    .clone();
            }
            "--bin" => {
                i += 1;
                bin_path = Some(PathBuf::from(args.get(i).ok_or("--bin requires a path")?));
            }
            "-h" | "--help" => {
                print_help();
                return Ok("help".into());
            }
            other => return Err(format!("unknown budget arg: {other}")),
        }
        i += 1;
    }

    let bin = resolve_budget_bin(root, bin_path, &profile);
    let size = fs::metadata(&bin)
        .map_err(|e| format!("cannot stat binary {}: {e}", bin.display()))?
        .len();
    if !quiet {
        println!(
            "release binary ({}): {:.1} KiB ({size} bytes) [budget <= {MAX_BIN_BYTES} bytes]",
            bin.display(),
            size as f64 / 1024.0
        );
    }
    if size > MAX_BIN_BYTES {
        return Err(format!("binary exceeds 1 MiB budget by {} bytes", size - MAX_BIN_BYTES));
    }

    let mut summary = format!("bin {:.1} KiB", size as f64 / 1024.0);

    #[cfg(target_os = "linux")]
    {
        let port = pick_free_port()?;
        let mut child = Command::new(&bin)
            .args([
                "--web",
                "--fg",
                "--no-open",
                "--no-probe-ssh",
                "--port",
                &port.to_string(),
                "--interval",
                "500",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn ncue --web failed: {e}"))?;

        let web_res = (|| -> Result<(u64, u64), String> {
            let mut healthy = false;
            for _ in 0..40 {
                thread::sleep(Duration::from_millis(80));
                if let Ok(resp) = http_get_local(port, "/api/health") {
                    if resp.starts_with("HTTP/1.1 200 OK") {
                        healthy = true;
                        break;
                    }
                }
            }
            if !healthy {
                return Err("--web server did not become healthy".into());
            }
            // Verify Pure Rust SSR HTML root and 4 snapshots
            let html = http_get_local(port, "/")?;
            if !html.starts_with("HTTP/1.1 200 OK") || !html.contains("PURE RUST") {
                return Err("GET / did not return expected Pure Rust SSR HTML".into());
            }
            for _ in 0..4 {
                let snap = http_get_local(port, "/api/snapshot")?;
                if !snap.starts_with("HTTP/1.1 200 OK") || !snap.contains("\"local\":{") {
                    return Err("/api/snapshot failed during budget check".into());
                }
                thread::sleep(Duration::from_millis(200));
            }
            read_proc_rss(child.id())
        })();

        let _ = child.kill();
        let _ = child.wait();

        let (rss_kib, hwm_kib) = web_res?;
        if !quiet {
            println!(
                "--web RSS: {:.2} MiB ({rss_kib} KiB), peak VmHWM: {:.2} MiB [budget <= {MAX_RSS_KIB} KiB]",
                rss_kib as f64 / 1024.0,
                hwm_kib as f64 / 1024.0
            );
        }
        if rss_kib == 0 || rss_kib > MAX_RSS_KIB {
            return Err(format!("--web RSS {rss_kib} KiB exceeds 5 MiB budget"));
        }
        summary.push_str(&format!(", web RSS {:.2} MiB", rss_kib as f64 / 1024.0));

        if !quiet && env::var("DISPLAY").is_ok_and(|d| !d.is_empty()) {
            let mut gui = Command::new(&bin)
                .args(["--fg", "--no-probe-ssh", "--interval", "500"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("spawn native X11 GUI failed: {e}"))?;
            thread::sleep(Duration::from_millis(1200));
            let gui_rss = read_proc_rss(gui.id());
            let _ = gui.kill();
            let _ = gui.wait();
            if let Ok((grss, ghwm)) = gui_rss {
                println!(
                    "native X11 GUI RSS: {:.2} MiB ({grss} KiB), peak VmHWM: {:.2} MiB [budget <= {MAX_RSS_KIB} KiB]",
                    grss as f64 / 1024.0,
                    ghwm as f64 / 1024.0
                );
                if grss == 0 || grss > MAX_RSS_KIB {
                    return Err(format!("native X11 GUI RSS {grss} KiB exceeds 5 MiB budget"));
                }
            }
        }
    }

    if !quiet {
        println!(
            "PASS: binary size <= 1 MiB and runtime RSS <= 5 MiB ({:.2}s)",
            t0.elapsed().as_secs_f64()
        );
    }
    Ok(summary)
}

fn resolve_budget_bin(root: &Path, explicit: Option<PathBuf>, profile: &str) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    let target_root = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let candidates = if profile == "release" {
        vec![
            target_root.join("release/ncue"),
            target_root.join("x86_64-unknown-linux-gnu/release/ncue"),
            root.join("dist/ncue-linux-x86_64"),
        ]
    } else {
        vec![
            target_root.join(format!("x86_64-unknown-linux-gnu/{profile}/ncue")),
            target_root.join(format!("{profile}/ncue")),
            root.join("dist/ncue-linux-x86_64"),
        ]
    };
    for c in &candidates {
        if c.exists() {
            return c.clone();
        }
    }
    candidates[0].clone()
}

#[cfg(target_os = "linux")]
fn pick_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("bind port 0: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("local_addr: {e}"))
}

#[cfg(target_os = "linux")]
fn http_get_local(port: u16, path: &str) -> Result<String, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(target_os = "linux")]
fn read_proc_rss(pid: u32) -> Result<(u64, u64), String> {
    let txt = fs::read_to_string(format!("/proc/{pid}/status"))
        .map_err(|e| format!("read /proc/{pid}/status failed: {e}"))?;
    let mut rss = 0u64;
    let mut hwm = 0u64;
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
    }
    Ok((rss, hwm))
}

// -----------------------------------------------------------------------------
// Zero-dependency Pure Rust SHA-256 (FIPS 180-4)
// -----------------------------------------------------------------------------

fn sha256_file(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("read {} for sha256: {e}", path.display()))?;
    let digest = sha256_bytes(&data);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

fn sha256_bytes(msg: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (msg.len() as u64) * 8;
    let mut padded = Vec::with_capacity(msg.len() + 72);
    padded.extend_from_slice(msg);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
