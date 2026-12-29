use std::process::{Command, Stdio};

#[cfg(unix)]
use std::env;

/// Checks if a graphical desktop display is available.
#[cfg(unix)]
pub fn has_display() -> bool {
    if env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some() {
        return true;
    }
    if env::var_os("SSH_CONNECTION").is_some() {
        return false;
    }
    if let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if matches!(k, "DISPLAY" | "WAYLAND_DISPLAY" | "XAUTHORITY") && !v.is_empty() {
                        env::set_var(k, v);
                    }
                }
            }
        }
    }
    env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some()
}

#[cfg(windows)]
pub fn has_display() -> bool {
    true
}

/// Launches a standalone frameless desktop GUI window (Chrome/Chromium `--app` mode).
#[cfg(unix)]
pub fn open_gui_window(url: &str) -> Result<String, String> {
    if !has_display() {
        return Err("no DISPLAY/WAYLAND_DISPLAY available".to_string());
    }

    const APP_BROWSERS: &[&str] = &[
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
    ];

    let app_arg = format!("--app={url}");
    for &bin in APP_BROWSERS {
        if command_exists(bin) {
            let res = Command::new(bin)
                .args([
                    &app_arg,
                    "--window-size=1420,900",
                    "--class=ncue",
                    "--new-window",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if res.is_ok() {
                return Ok(bin.to_string());
            }
        }
    }

    open_in_browser(url)
}

#[cfg(windows)]
pub fn open_gui_window(url: &str) -> Result<String, String> {
    open_in_browser(url)
}

/// Opens the URL in the user's normal web browser (`--web` mode).
#[cfg(unix)]
pub fn open_in_browser(url: &str) -> Result<String, String> {
    if !has_display() {
        return Err("no DISPLAY/WAYLAND_DISPLAY available".to_string());
    }
    for bin in ["xdg-open", "google-chrome", "firefox"] {
        if command_exists(bin) {
            let res = Command::new(bin)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if res.is_ok() {
                return Ok(bin.to_string());
            }
        }
    }
    Err("no browser opener (xdg-open / chrome / firefox) found in PATH".to_string())
}

#[cfg(windows)]
pub fn open_in_browser(url: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| "cmd-start".to_string())
        .map_err(|e| format!("failed to open browser: {e}"))
}

#[cfg(unix)]
fn command_exists(name: &str) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| dir.join(name).is_file())
}
