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
- **Collapsed-by-default Process Tree, Storage (`df`) Tab & Hover Tooltips**:
  - Right panel shows a collapsible `[+]`/`[-]` process tree with subtree Host/GPU/CPU rollups, `TREE`/`FLAT`/`STORAGE` tabs, and `+ALL`/`-ALL`.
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

Download `ncue-linux-x86_64` or `ncue-windows-x86_64.exe` plus `SHA256SUMS.txt` from [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Keyboard Shortcuts (Native GUI, TUI & Web UI)

| Key | Action |
|---|---|
| `/` | Inline search across PID, command, cmdline, `cwd`, user, and storage mounts |
| `?` / `h` | Toggle shortcut reference overlay |
| `1` / `2` | Switch between LOCAL dashboard and SSH overview (GUI) |
| `m` / `c` / `g` / `p` | Sort by MEM / CPU / GPU / PID (GUI & TUI) |
| `t` / `e` | Toggle TREE vs FLAT / Expand or collapse all |
| `d` | Toggle Storage (`df`) view — Native GUI (`TREE \| FLAT \| STORAGE` tab + `d`), Web UI (`Tree \| Flat \| Storage` + `d`), and TUI (`d`) |
| `Enter` | Commit active search; in TUI Tree mode, expand/collapse selected row |
| `s` / `r` | Discover & re-probe all SSH nodes (`r` also forces immediate TUI refresh) |
| `Space` | Pause / resume live telemetry |
| `w` | Open embedded TypeScript Web dashboard (GUI) |
| `Backspace` | Clear active search/filter or return from ProxyJump node (GUI) |
| `Up` / `Down` / `PgUp` / `PgDn` / Wheel | Navigate / scroll hovered panel or TUI process / storage list |
| `Esc` / `q` | Close help/search modal, or close window / quit TUI |

## Prerequisites (Building from Source)

- **Runtime (Linux native GUI)**: `libX11.so.6` (dynamically loaded at runtime; not required for `ncue web`, `ncue tui`, `ncue top`, `ncue gpu`, `ncue ssh`, `ncue once`, or `ncue json`).
- **Build tools**:
  - [Bun](https://bun.sh/) (`>= 1.1`) for bundling/testing the embedded TypeScript web UI (`web/dist/*.gz`). **Run `bun run build` before `cargo build`** whenever `web/` changes (or on a fresh clone without prebuilt `web/dist/*.gz`).
  - **Rust** (`stable` for development/tests; `nightly` with the `rust-src` component via `rustup component add --toolchain nightly rust-src` for `< 1 MiB` `-Z build-std` release builds).

## SSH & Slurm Notes

- Remote probes run read-only over OpenSSH with `BatchMode=yes` and `ConnectTimeout=2` (configure passwordless SSH keys in `~/.ssh/config`).
- Wayland-only sessions without XWayland (`DISPLAY` unset) safely guide you to `ncue web` or `ncue tui` instead of spawning a failed X11 process.

## Day-2 Troubleshooting

- **Web port `:8792` already in use**:
  - If another `ncue web` instance is already listening on `:8792`, running `ncue web` detects `/api/health` and reuses/opens the existing dashboard.
  - If a different service occupies `:8792`, choose another port (`ncue web --port 8793`) or run ephemerally in the foreground (`ncue web --fg --port 0`).
- **SSH node shows `offline` or times out**:
  - `ncue` probes non-interactively (`BatchMode=yes`, `ConnectTimeout=2`, 6s hard timeout) and never prompts for passwords or host-key confirmation.
  - Debug connectivity directly with `ssh -vvv -o BatchMode=yes -o ConnectTimeout=2 <host> hostname`, then retry `ncue ssh <host>` (or skip probing idle hosts via `ncue ssh --no-probe-ssh`).
- **Wayland-only Linux & WSL2**:
  - On pure Wayland without XWayland (`DISPLAY` unset) or over SSH (`SSH_TTY` set), `ncue` skips spawning X11 and recommends `ncue web` or `ncue tui`.
  - On WSL2 without WSLg (`DISPLAY` unset), run `ncue web --no-open` and open `http://127.0.0.1:8792` from your Windows browser, or use `ncue tui` / `ncue top`.

## Build, Cross-Release & Verify

```sh
bun run typecheck      # Strict TypeScript type checking
bun run build          # Bundle & gzip TypeScript web dashboard (run before cargo build)
bun run test           # TypeScript unit tests
cargo clippy --all-targets -- -D warnings
cargo test             # Rust unit & integration tests
bun run release        # Build Linux + Windows x86_64 releases & verify <= 1 MiB budget
```

## License

MIT
