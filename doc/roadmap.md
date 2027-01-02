# ncue Roadmap

## Role

| Tool | Owns |
|---|---|
| `ncue` | Hardware: what each node has, what is free, and where a job should run |
| `dcue` | Software: projects, repositories, datasets, models and their search |
| `lico` | Orchestration: connects both for agents |

Node names match the `host` key that `dcue` records, so the two can be joined.

## Completed (v0.0.14)

1. **Fast non-blocking startup (`--embed` and native GUI)**:
   - Deferred SSH discovery (`SshManager::new_deferred`) so `ready` emits in `< 2 ms`.
   - Single-pass initial `/proc` / Win32 snapshot (`sample_fast_initial`) with zero
     prime sleep, zero synchronous `nvidia-smi`, progressive per-tick PSS budgeting
     (removing the 1 s frame-2 CPU spike), reusable `EmbedSurface` / RLE frame
     buffers, and post-first-frame broker socket startup (`frame 1` ~24 ms on Linux,
     well below Lico's 120 ms cold-start hint threshold).

## Completed (v0.0.13)

1. **Hardware spec**: `pool` and `pick` describe each node as hardware (`os`, `arch`,
   `kernel`, `role`, `cpu_model`, `cpu_total`/`cpu_usable`/`cpu_free`, `mem_total_mib`/
   `mem_avail_mib`/`mem_free_mib`, `storage`, `active_leases`, `slurm_nodes`, GPU
   model/VRAM/utilization/temperature/power, and reservations).
2. **Load balancer**: `pick` routes and leases across eligible nodes using stated
   minimums (`--vram-gb`, `--ram-gb`, `--cores`, `--storage-gb`, `--role`,
   `--gpu-model`) and strategies (`spread`, `pack`, `best-fit`), tracks leased RAM to
   prevent overcommit, exposes top-level `recommendations` (`gpu`, `cpu`, `slurm_cpu`,
   `slurm_gpu`) in `pool`, and supports Slurm overflow routing via `--allow-slurm`.
3. **Windows and Android parity**:
   - Windows local-only Win32 Named Pipe broker IPC (`PIPE_REJECT_REMOTE_CLIENTS`)
     with `LockFileEx` exclusive locks, `ncue daemon`, `--embed` broker serving, and
     shared `Sampler` fast first-paint in the native Win32 GUI.
   - Android (`aarch64-linux-android`) abstract Unix domain socket broker IPC and
     `/apex` storage noise filtering.

## Planned

1. **Lico / DCUE broker integration**: consume `ncue pool` HW spec and `ncue pick`
   load-balancing routing from Lico's host compute broker alongside DCUE software
   catalogs.
2. **macOS hardware backend**: native `sysctl`/`mach`/Metal metrics once macOS build
   and verification hardware is available.
