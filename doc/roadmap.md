# ncue Roadmap

## Role

| Tool | Owns |
|---|---|
| `ncue` | Hardware: what each node has, what is free, and where a job should run |
| `dcue` | Software: projects, repositories, datasets, models and their search |
| `lico` | Orchestration: connects both for agents |

Node names match the `host` key that `dcue` records, so the two can be joined.

## Planned

1. **Hardware spec**: `pool` and `pick` describe each node as hardware (GPU model,
   VRAM and free VRAM, CPU model, usable cores, RAM, storage, reservation and role).
2. **Load balancer**: pick and lease a node from stated minimums (VRAM, RAM, cores),
   spreading jobs across the nodes that satisfy them.
3. **Windows**: once each feature above works on Linux, port it (local IPC for the
   broker and embedded tab, hardware metrics, policy and routing).

## Known gaps

- The Windows desktop window still collects everything before its first paint.
