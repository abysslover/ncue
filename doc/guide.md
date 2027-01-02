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
ncue web | serve      # Pure Rust HTTP/SSE API + zero-JS web dashboard (:8792)
ncue tui              # Interactive terminal dashboard (Linux & Windows VT100)
ncue top              # HOST | GPU split top memory commands (C / G / C+G)
ncue gpu              # gpustat-style GPU + Compute/Graphics process breakdown
ncue ssh [HOST|H/N]   # Inspect SSH nodes, Slurm clusters, or H/N via ProxyJump
ncue once | json      # One-shot full terminal or JSON snapshot
ncue help             # All CLI commands and options
```

On Linux, multi-process command groups use kernel **PSS** (`/proc/<pid>/smaps_rollup`, cached with automatic `VmRSS` fallback) so shared binaries/libraries are not double-counted across `TOP MEMORY`, `PROCESS TREE`, and `FLAT` views. On Windows, GPU monitoring falls back automatically from `nvidia-smi` to **DXGI** for Intel and AMD GPUs.

In the native GUI, click a GPU card to show only the processes on that GPU (with their parents) in `PROCESS TREE` / `FLAT`. Click it again or press `Clear` to release. Aggregated Slurm head cards are not filterable because their processes run on other nodes.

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

## HTTP/SSE API & External Access

`ncue web` (alias `ncue serve`) exposes a 100% pure Rust HTTP/SSE server (`GET /`, `GET /api/snapshot`, `GET /api/health`, `GET /events`, `POST /api/probe`, `POST /api/probe-all`, `POST /api/config`):

- **Safe-by-default external binds:** Binding to a non-loopback address (e.g. `--bind 0.0.0.0`) automatically enables `--read-only` unless `--token <SECRET>` (or `NCUE_TOKEN`) is set.
- **Bearer / Header authentication:** Pass `--token <SECRET>` or export `NCUE_TOKEN` to require `Authorization: Bearer <SECRET>` (or `X-NCUE-Token: <SECRET>` / `?token=<SECRET>`) on all routes.
- **Explicit read-only:** Pass `--read-only` to reject all mutating `POST` requests with `403 Forbidden`, even when authenticated.

```sh
# Local read/write dashboard & API
ncue serve --no-open

# External LAN exposure with Bearer auth + read-only guard
NCUE_TOKEN="replace-me" ncue serve --bind 0.0.0.0 --port 8792 --read-only --no-open
curl -H "Authorization: Bearer replace-me" http://<server>:8792/api/snapshot
```

## Build from Source

100% pure Rust — **Rust only** (`stable` for development/tests; `nightly` + `rust-src` for `<= 1 MiB` `-Z build-std` release builds). Zero external crates, zero Node/Bun required.

```sh
cargo xtask gate          # Fast gate: clippy -D warnings + Rust unit & integration tests
cargo xtask gate --full   # Full gate: clippy + tests + parallel Linux/Win release + <=1 MiB / <=5 MiB RSS budget
cargo xtask release       # Parallel cross-build Linux + Windows x86_64 & SHA256SUMS.txt
cargo xtask budget        # Verify <= 1 MiB binary & <= 5 MiB runtime RSS
```

## Troubleshooting

- **Port `:8792` already in use:** `ncue web` reuses an existing `ncue web` instance automatically; if another app owns `:8792`, pass `ncue web --port 8793` or `ncue web --fg --port 0`.
- **SSH node shows `offline`:** `ncue` runs non-interactively (`BatchMode=yes`, `ConnectTimeout=2`) and never prompts for passwords. Verify with `ssh -vvv -o BatchMode=yes -o ConnectTimeout=2 <host> hostname`, or skip idle hosts with `--no-probe-ssh`.
- **Wayland-only Linux & WSL2:** When `DISPLAY` is unset (pure Wayland without XWayland, SSH, or WSL2 without WSLg), use `ncue web --no-open` or `ncue tui`.

## Embedded tab (`ncue --embed`)

A host application can show the dashboard inside its own tab: `ncue --embed --width <px> --height <px> --scale <s> --theme <dark|light>`. No window or web server is opened. The host sends one JSON object per line on `stdin` (`resize`, `theme`, `mouse_move`, `mouse_down`, `wheel`, `key`, `focus`, `close`) and reads packets from `stdout`: a 12-byte header (`LCEM`, version `1`, kind, two reserved bytes, payload length as `u32` LE) followed by a raw XRGB32 frame (kind 1), a run-length frame (kind 2) or a JSON event (kind 3). `stderr` carries logs only. Collection stops completely while the tab is unfocused, and `ncue` exits on `close` or end of input.

## Resource broker (`pool` / `pick` / `release` / `policy`)

Scripts and agents can query full hardware specs and route jobs across eligible hosts, GPUs, and Slurm nodes. Every answer is one line of JSON and exit code `0` means `"ok":true`.

```sh
ncue pool                                                   # Cached HW specs, reservations, leases, recommendations
ncue pick --kind gpu --vram-gb 8 --ram-gb 16 --cores 4 \
          --strategy spread --claim --owner job1            # Load-balance and lease (default TTL 1800 s, max 14400 s)
ncue pick --kind cpu --cores 8 --ram-gb 16 --allow-slurm    # Overflow to least-loaded Slurm compute slot if needed
ncue release --owner job1                                   # Give the leases back
ncue policy reserve --host box --gpu 7 --reason "llm"       # Never hand out this GPU
ncue policy reserve --host box --reason "video"             # Never run jobs there (still monitored)
ncue policy block --host shared-pc --reason "ask first"     # No automatic SSH connection at all
ncue policy role --host box --role gpu-server               # Label a host role for `--role` routing
ncue policy unrole --host box                               # Remove an explicit role label
```

`--owner` defaults to `$LICO_SESSION`. `--strategy` accepts `spread` (default: proportionally spreads leases across eligible nodes), `pack` (consolidates onto active nodes first), or `best-fit` (minimizes wasted VRAM/core/RAM headroom). Additional filters include `--ram-gb`, `--storage-gb`, `--role`, `--gpu-model`, and `--allow-slurm`.

The first request starts `ncue daemon`, which keeps host data in memory, serves a local-only IPC endpoint (`$NCUE_CACHE_SOCK`, else `/run/user/<uid>/ncue/cache.sock` on Linux, `@ncue-<hash>` abstract socket on Android, or a local-only Win32 Named Pipe under `%LOCALAPPDATA%\ncue\cache.sock` on Windows), and exits after 30 idle minutes. An open desktop window or `--embed` tab serves the endpoint itself. The same request can be sent as one JSON line with `op` set to `pool`, `pick`, `release`, `policy_list`, or `policy_set`.

Reservations, no-connect blocks, and host roles are stored in `~/.config/ncue/policy.json` (`$NCUE_POLICY_PATH` overrides it) and reservations can be toggled with the `Reserve` and `R` buttons in the window. If the file cannot be read, nothing is picked and no remote host is connected to automatically. By default `pick` never chooses Slurm heads, jump-host nodes, or hosts without metrics; pass `--allow-slurm` to allow Slurm compute-node recommendations (`submit_hint`). `reserve_cores` (default `1`) cores of every host are never handed out. A block covers other aliases of the same `HostName` and hosts reached through it with `ProxyJump`; only an explicit `Re-Probe` or `ncue ssh <HOST>` connects to a blocked host.
