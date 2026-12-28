# ncue (`Node + CUE`)

Ultra-lightweight **Rust + TypeScript** real-time `top` + `gpustat` + **SSH multi-node** resource dashboard.

Designed around strict resource budgets:
- **Zero external Rust crates** (`std` only; out-of-process `nvidia-smi` GPU queries to avoid mapping ~25 MiB of `libcuda.so` into `ncue`'s resident memory)
- **Single release binary ≤ 1 MiB** (with embedded gzipped TypeScript dashboard)
- **Runtime memory ≤ 5 MiB RSS**

## Features

- **Memory-first command breakdown (`TOP MEMORY COMMANDS`)**: Aggregates `/proc` processes by command so you immediately see which commands consume the most RAM, Swap, CPU, and GPU VRAM — click any command group to filter the process table.
- **`top` + `gpustat` combined live view**:
  - Total & per-core CPU heatmap, load average, RAM/Cached/Swap bars.
  - NVIDIA GPU utilization, VRAM used/total, temperature, power draw/limit, fan speed, and per-PID GPU VRAM (Compute + Graphics via `nvidia-smi pmon`).
  - Live process table with instant search and 1-click sorting by **MEM / CPU / GPU / PID**.
- **SSH multi-node inspection**:
  - Automatically detects **active SSH sessions** from `/proc` plus configured hosts in `~/.ssh/config` (and optional `--nodes host1,host2`).
  - Probes remote Linux nodes over non-interactive SSH (`BatchMode=yes`, read-only POSIX shell one-liner — no remote agent required) for CPU, RAM, top memory commands, and NVIDIA GPUs.
  - Switch between Local, individual SSH nodes, or the side-by-side **Cluster** comparison view.
- **Multiple modes from one tiny binary**:
  - `ncue` — Opens a standalone GUI dashboard window directly (Chrome/Chromium `--app` mode, auto-exits cleanly when closed).
  - `ncue --web [--port 8792] [--no-open]` — Serves the live HTTP/SSE web dashboard and opens your browser.
  - `ncue --tui` — Interactive terminal `top` + `gpustat` + SSH view (`m`/`c`/`g` sort, `p` probe SSH, `q` quit).
  - `ncue --once` / `ncue --json` — One-shot terminal summary or JSON snapshot.

## Quick Start

```sh
./view_ncue.sh              # Build if needed & open standalone GUI window
./view_ncue.sh --web        # Open in browser on http://127.0.0.1:8792
./view_ncue.sh --tui        # Terminal dashboard
./view_ncue.sh --once       # One-shot summary
./view_ncue.sh --probe-ssh  # Probe all ~/.ssh/config nodes at startup
```

## Build & Verify

```sh
bun run build
bun run test
cargo test
cargo build --release
bun run scripts/budget.ts
```

## License

MIT
