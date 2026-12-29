# ncue (`Node + CUE`)

Ultra-lightweight **Rust + TypeScript** real-time `top` + `gpustat` + **SSH multi-node** resource dashboard.

Run `ncue` directly to open the **native X11 GUI window** (zero Chrome / zero WebView), or `ncue --web` for the embedded TypeScript web dashboard.

Designed around strict resource budgets:
- **Zero external Rust crates** (`std` only; pure `libX11.so.6` server-side double-buffered native GUI + out-of-process `nvidia-smi` GPU queries)
- **Single release binary ≤ 1 MiB** (with embedded gzipped TypeScript web dashboard)
- **Runtime memory ≤ 5 MiB RSS** (both native X11 GUI and `--web` modes)

## Features

- **Native X11 GUI by default (`ncue`)**:
  - Opens directly as an independent dark-themed desktop window with zero browser/WebView overhead.
  - Interactive mouse + keyboard controls: click command groups to filter processes, switch `LOCAL` / `SSH` tabs, sort by `MEM` / `CPU` / `GPU` / `PID`, scroll with wheel/arrows, press `W` or click `WEB` to open the browser dashboard.
- **Memory-first command breakdown (`TOP MEMORY COMMANDS`)**: Aggregates `/proc` processes by command so you immediately see which commands consume the most RAM, Swap, CPU, and GPU VRAM.
- **`top` + `gpustat` combined live view**:
  - Total & per-core live CPU bar chart/heatmap, load average, RAM/Cached/Swap bars.
  - NVIDIA GPU utilization, VRAM used/total, temperature, power draw/limit, fan speed, and per-PID GPU VRAM (Compute + Graphics via `nvidia-smi pmon`).
- **Automatic SSH multi-node inspection**:
  - Automatically discovers **active SSH sessions** from `/proc` plus configured hosts in `~/.ssh/config` (and optional `--nodes host1,host2`).
  - Automatically probes SSH nodes in the background at startup via non-interactive SSH (`BatchMode=yes`, read-only POSIX shell one-liner — no remote agent required) for CPU, RAM, top memory commands, and NVIDIA GPUs.
- **Multiple modes from one tiny binary**:
  - `ncue` — Native X11 GUI dashboard (default).
  - `ncue --web [--port 8792] [--no-open]` — Embedded TypeScript HTTP/SSE web dashboard.
  - `ncue --tui` — Interactive terminal `top` + `gpustat` + SSH view.
  - `ncue --once` / `ncue --json` — One-shot terminal summary or JSON snapshot.

## Quick Start

```sh
ncue                  # Print quick CLI summary, open native X11 GUI detached & return immediately
ncue top              # HOST | GPU split top memory commands (with C / G / C+G GPU type)
ncue gpu              # gpustat-style GPU + Compute/Graphics process breakdown
ncue ssh [HOST]       # Discover & inspect SSH nodes (or a specific host)
ncue web [--port N]   # Start TypeScript web dashboard (:8792, detached by default; --fg for foreground)
ncue tui              # Live interactive terminal dashboard
ncue once | json      # One-shot full terminal or JSON snapshot
ncue help             # Full CLI help
```

## Build, Install & Verify

```sh
bun run build
bun run test
cargo test
cargo build --release
DISPLAY=:1 bun run scripts/budget.ts
install -m 755 target/release/ncue ~/bin/ncue
```

## License

MIT
