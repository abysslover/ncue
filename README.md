# ncue (`Node + CUE`)

Ultra-lightweight **Rust + TypeScript** real-time `top` + `gpustat` + **SSH multi-node** resource dashboard for **Linux** and **Windows**.

Run `ncue` directly to open the **native GUI window** (pure X11 on Linux, pure Win32 GDI on Windows — zero Chrome / zero WebView), or `ncue web` for the embedded TypeScript web dashboard.

Designed around strict resource budgets:
- **Zero external Rust crates** (`std` + OS FFI only: `libX11.so.6` on Linux, Win32 `user32`/`gdi32`/`psapi`/`ntdll`/`dxgi` on Windows)
- **Single release binary ≤ 1 MiB** (both `ncue-linux-x86_64` and `ncue-windows-x86_64.exe`, with embedded gzipped TypeScript web UI)
- **Runtime memory ≤ 5 MiB RSS**

## Features

- **Native Desktop GUI by default (`ncue`, non-blocking)**:
  - Prints a quick CLI summary, spawns the native GUI detached in the background, and returns immediately to your shell.
  - **Linux**: double-buffered `libX11.so.6` window. **Windows**: double-buffered ClearType Win32 GDI window (`Consolas`).
- **HOST | GPU split `TOP MEMORY COMMANDS`**:
  - Groups processes by command and ranks by combined Host RAM + GPU VRAM with Cyan (`HOST`) | Purple (`GPU`) split bars and GPU usage mode badges (`C` Compute, `G` Graphics, `C+G` Both).
- **Collapsed-by-default Process Tree + Hover Tooltips**:
  - Right panel shows a collapsible `[+]`/`[-]` process tree with subtree Host/GPU/CPU rollups, `TREE`/`FLAT` toggle, and `+ALL`/`-ALL`.
  - Hovering any command group or process row displays a floating tooltip with `PID/PPID`, `HOST | GPU`, `cwd:` working directory, and full `cmd:` command line.
- **Unified SSH Multi-Node Perspective & Automatic Slurm Cluster View**:
  - Automatically discovers active `ssh` / `ssh.exe` sessions and `~/.ssh/config` hosts (zero hardcoded hosts).
  - Selecting any SSH node (from the bottom node bar or `SSH` overview tab) renders **the exact same full dashboard perspective** for that remote node — including multi-GPU grids (up to 8 GPUs), remote `nvidia-smi pmon` `C`/`G` VRAM per process, `TOP MEMORY (HOST | GPU)` split bars, collapsed remote `PROCESS TREE`, and `cwd`/`cmd` hover tooltips, with live 3s auto-refresh.
  - When a remote host runs **Slurm** (`scontrol` + `squeue` auto-detected, read-only), `ncue` automatically enriches its view with a `slurm-top`-style **SLURM NODES** + **SLURM JOBS** cluster panel, aggregates live `nvidia-smi` GPU telemetry from reachable Slurm GPU nodes into the GPU card, and supports **one-click ProxyJump drill-down** (`ssh -J <head> <compute>`) into any compute node to view its full local-style dashboard.
- **Windows GPU & Process Telemetry**:
  - Queries NVIDIA GPUs via `nvidia-smi` (with `CREATE_NO_WINDOW`) and automatically falls back to **DXGI** (`dxgi.dll`) for Intel/AMD integrated/discrete GPUs.
  - Reads Windows per-process WorkingSet, CPU %, threads, username, full command line, and working directory (`cwd`) via Win32/PEB APIs.

## Quick Start

```sh
ncue                  # Quick CLI summary + detached native GUI (Linux X11 / Windows Win32)
ncue top              # HOST | GPU split top memory commands (C / G / C+G)
ncue gpu              # gpustat-style GPU + Compute/Graphics process breakdown
ncue ssh [HOST|H/N]   # Inspect SSH nodes, Slurm clusters, or H/N via ProxyJump
ncue web [--port N]   # Start embedded TypeScript web dashboard (:8792, detached)
ncue tui              # Live interactive terminal dashboard (Linux & Windows VT100)
ncue once | json      # One-shot full terminal or JSON snapshot
ncue help             # Full CLI options
```

## Installation (Prebuilt Releases)

Download `ncue-linux-x86_64` or `ncue-windows-x86_64.exe` plus `SHA256SUMS.txt` from GitHub Releases:

```sh
# Linux x86_64
sha256sum -c SHA256SUMS.txt --ignore-missing
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
```

```powershell
# Windows x86_64 (PowerShell)
Get-FileHash .\ncue-windows-x86_64.exe -Algorithm SHA256
Copy-Item .\ncue-windows-x86_64.exe "$env:USERPROFILE\bin\ncue.exe"
```

## Keyboard Shortcuts (Native GUI & Web UI)

| Key | Action |
|---|---|
| `/` | Inline search across PID, command, cmdline, and `cwd` |
| `?` / `h` | Toggle shortcut reference overlay |
| `1` / `2` | Switch between LOCAL dashboard and SSH overview (GUI) |
| `m` / `c` / `g` / `p` | Sort by MEM / CPU / GPU / PID (GUI) |
| `t` / `e` | Toggle TREE vs FLAT / Expand or collapse all |
| `s` | Discover and re-probe all SSH nodes (GUI) |
| `Space` | Pause / resume live telemetry |
| `w` | Open embedded TypeScript Web dashboard (GUI) |
| `Backspace` | Clear filter/search or return from ProxyJump node (GUI) |
| `Up` / `Down` / Wheel | Scroll hovered panel (Groups, Slurm Nodes/Jobs, Process Tree, TUI) |
| `Esc` / `q` | Close help/search modal, or close window / quit TUI |

## SSH & Slurm Notes

- Remote probes run read-only over OpenSSH with `BatchMode=yes` and `ConnectTimeout=2` (configure passwordless SSH keys in `~/.ssh/config`).
- Wayland-only sessions without XWayland (`DISPLAY` unset) safely guide you to `ncue web` or `ncue tui` instead of spawning a failed X11 process.

## Build, Cross-Release & Verify

```sh
bun run typecheck      # Strict TypeScript type checking
bun run build          # Bundle & gzip TypeScript web dashboard
bun run test           # TypeScript unit tests
cargo test             # Rust unit & integration tests
bun run release        # Build Linux + Windows x86_64 releases & verify <= 1 MiB budget
```

## License

MIT
