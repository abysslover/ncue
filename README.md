# ncue (`Node + CUE`)

**English** | [简体中文](doc/readme/README.zh-CN.md) | [हिन्दी](doc/readme/README.hi.md) | [Español](doc/readme/README.es.md) | [العربية](doc/readme/README.ar.md) | [Français](doc/readme/README.fr.md) | [Português](doc/readme/README.pt.md) | [Bahasa Indonesia](doc/readme/README.id.md) | [Русский](doc/readme/README.ru.md) | [Deutsch](doc/readme/README.de.md) | [日本語](doc/readme/README.ja.md) | [Tiếng Việt](doc/readme/README.vi.md) | [한국어](doc/readme/README.ko.md)

**Real-time `top` + `gpustat` + SSH & Slurm cluster dashboard in a single <= 1 MiB binary (<= 5 MiB RSS).**

Run `ncue` to open the native desktop window (pure X11 on Linux, pure Win32 GDI on Windows — no Electron, no WebView), or `ncue web` for the embedded TypeScript web dashboard, or `ncue tui` in your terminal. Zero external Rust crates (`std` + OS FFI only).

![ncue overview](doc/assets/ncue-demo.gif)

## Install

Download `ncue-linux-x86_64` or `ncue-windows-x86_64.exe` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Quick Start

```sh
ncue                  # Detached native GUI (Linux X11 / Windows Win32)
ncue web [--port N]   # Embedded TypeScript web dashboard (:8792, detached)
ncue tui              # Interactive terminal dashboard (Linux & Windows VT100)
ncue top              # HOST | GPU split top memory commands (C / G / C+G)
ncue gpu              # gpustat-style GPU + Compute/Graphics process breakdown
ncue ssh [HOST|H/N]   # Inspect SSH nodes, Slurm clusters, or H/N via ProxyJump
ncue once | json      # One-shot full terminal or JSON snapshot
ncue help             # All CLI commands and options
```

## Host RAM + GPU VRAM & Collapsible Process Tree

Groups processes by command with split **HOST (cyan) | GPU (purple)** memory bars, `C` / `G` / `C+G` GPU usage badges, collapsible `[+]`/`[-]` process trees, and `PID/PPID` + `cwd` + full `cmd` hover tooltips. On Windows, falls back automatically from `nvidia-smi` to **DXGI** for Intel/AMD GPUs.

![Local RAM, CPU, GPU and process tree](doc/assets/ncue-local.png)

## Built-in Storage (`df`) Tab

Switch between **Tree**, **Flat**, and **Storage** (`d`) across Native GUI, Web UI, and TUI to monitor local and remote mounts (including `/dev/shm`) with inline filtering.

![Storage df tab](doc/assets/ncue-storage.png)

## SSH Multi-Node & Automatic Slurm Cluster View

Discovers active `ssh` sessions and `~/.ssh/config` hosts automatically (read-only, `BatchMode=yes`, `ConnectTimeout=2`). Selecting any remote node renders the same full dashboard perspective. When Slurm (`scontrol` + `squeue`) is detected, `ncue` adds a **SLURM NODES** + **SLURM JOBS** panel, aggregates live GPU telemetry from reachable GPU nodes, and supports one-click **ProxyJump** (`ssh -J <head> <compute>`) drill-down.

![SSH and Slurm cluster view](doc/assets/ncue-slurm.png)

## Keyboard Shortcuts (Native GUI, TUI & Web UI)

| Key | Action |
|---|---|
| `/` | Filter by PID, command, cmdline, `cwd`, user, or storage mount |
| `?` / `h` | Toggle shortcut reference overlay |
| `1` / `2` | Switch between LOCAL dashboard and SSH overview (GUI) |
| `m` / `c` / `g` / `p` | Sort by MEM / CPU / GPU / PID |
| `t` / `e` | Toggle Tree vs Flat / Expand or collapse all |
| `d` | Toggle Storage (`df`) view |
| `s` / `r` | Re-probe SSH nodes (`r` also forces immediate TUI refresh) |
| `Space` | Pause / resume live updates |
| `w` | Open embedded web dashboard from GUI |
| `Backspace` | Clear filter or return from ProxyJump compute node |
| `Esc` / `q` | Close overlay/search, or close window / quit TUI |

## Build from Source

Prerequisites: [Bun](https://bun.sh/) (`>= 1.1`) for bundling the embedded web UI (`web/dist/*.gz`), and **Rust** (`stable` for development/tests; `nightly` + `rust-src` for `< 1 MiB` `-Z build-std` release builds).

```sh
bun run typecheck      # Strict TypeScript type checking
bun run build          # Bundle & gzip web UI (run before cargo build)
bun run test           # TypeScript unit tests
cargo clippy --all-targets -- -D warnings
cargo test             # Rust unit & integration tests
bun run release        # Cross-build Linux + Windows x86_64 & verify <= 1 MiB budget
```

## Day-2 Troubleshooting

- **Port `:8792` already in use:** `ncue web` reuses an existing `ncue web` instance automatically; if another app owns `:8792`, pass `ncue web --port 8793` or `ncue web --fg --port 0`.
- **SSH node shows `offline`:** `ncue` runs non-interactively (`BatchMode=yes`, `ConnectTimeout=2`) and never prompts for passwords. Verify with `ssh -vvv -o BatchMode=yes -o ConnectTimeout=2 <host> hostname`, or skip idle hosts with `--no-probe-ssh`.
- **Wayland-only Linux & WSL2:** When `DISPLAY` is unset (pure Wayland without XWayland, SSH, or WSL2 without WSLg), use `ncue web --no-open` or `ncue tui`.

## Support & License

- **Sponsor:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **License:** [MIT](LICENSE)
