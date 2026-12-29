use std::process::{Command, Stdio};

#[cfg(unix)]
use std::env;

/// Checks if a graphical X11 display is actually available for the native X11 GUI.
/// Never returns `true` for pure Wayland sessions without XWayland (`DISPLAY`).
#[cfg(unix)]
pub fn has_x11_display() -> bool {
    if env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        // Pure Wayland session without XWayland DISPLAY cannot open X11 windows.
        return false;
    }
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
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
                    if matches!(k, "DISPLAY" | "XAUTHORITY") && !v.is_empty() {
                        env::set_var(k, v);
                    }
                }
            }
        }
    }
    env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(windows)]
pub fn has_x11_display() -> bool {
    true
}

/// Checks if any graphical desktop display (X11 or Wayland) is available (e.g., for opening a browser).
#[cfg(unix)]
pub fn has_display() -> bool {
    if env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    {
        return true;
    }
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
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
    env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(windows)]
pub fn has_display() -> bool {
    true
}

/// Opens the URL in the user's normal web browser (`web` mode).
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
