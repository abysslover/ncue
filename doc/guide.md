# ncue Guide

Detailed installation, CLI commands, keyboard shortcuts, source build, and troubleshooting reference for `ncue`.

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

## CLI Commands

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

On Windows, GPU monitoring falls back automatically from `nvidia-smi` to **DXGI** for Intel and AMD GPUs.

## Keyboard Shortcuts

Works across Native GUI, TUI, and Web UI:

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

Prerequisites: [Bun](https://bun.sh/) (`>= 1.1`) for bundling the embedded web UI (`web/dist/*.gz`), and **Rust** (`stable` for development/tests; `nightly` + `rust-src` for `<= 1 MiB` `-Z build-std` release builds).

```sh
bun run typecheck      # Strict TypeScript type checking
bun run build          # Bundle & gzip web UI (run before cargo build)
bun run test           # TypeScript unit tests
cargo clippy --all-targets -- -D warnings
cargo test             # Rust unit & integration tests
bun run release        # Cross-build Linux + Windows x86_64 & verify <= 1 MiB budget
```

## Troubleshooting

- **Port `:8792` already in use:** `ncue web` reuses an existing `ncue web` instance automatically; if another app owns `:8792`, pass `ncue web --port 8793` or `ncue web --fg --port 0`.
- **SSH node shows `offline`:** `ncue` runs non-interactively (`BatchMode=yes`, `ConnectTimeout=2`) and never prompts for passwords. Verify with `ssh -vvv -o BatchMode=yes -o ConnectTimeout=2 <host> hostname`, or skip idle hosts with `--no-probe-ssh`.
- **Wayland-only Linux & WSL2:** When `DISPLAY` is unset (pure Wayland without XWayland, SSH, or WSL2 without WSLg), use `ncue web --no-open` or `ncue tui`.
