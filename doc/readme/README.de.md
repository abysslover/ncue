# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | **Deutsch** | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Echtzeit-`top` + `gpustat` + SSH- und Slurm-Cluster-Dashboard in einer einzigen <= 1 MiB Binärdatei (<= 5 MiB RSS).**

Starte `ncue` für das native Desktop-Fenster (reines X11 unter Linux, reines Win32 GDI unter Windows — ohne Electron oder WebView), `ncue web` für das eingebettete TypeScript-Web-Dashboard oder `ncue tui` im Terminal. Null externe Rust-Crates (nur `std` + OS-FFI).

![ncue Übersicht](../assets/ncue-demo.gif)

## Installation

Lade `ncue-linux-x86_64` oder `ncue-windows-x86_64.exe` sowie `SHA256SUMS.txt` von [GitHub Releases](https://github.com/abysslover/ncue/releases) herunter:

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

## Schnellstart

```sh
ncue                  # Native GUI im Hintergrund starten (Linux X11 / Windows Win32)
ncue web [--port N]   # Eingebettetes TypeScript-Web-Dashboard (:8792)
ncue tui              # Interaktives Terminal-Dashboard (Linux & Windows VT100)
ncue top              # HOST | GPU Speicher-Top-Befehle (C / G / C+G)
ncue gpu              # GPU-Übersicht im gpustat-Stil + Compute/Graphics-Prozesse
ncue ssh [HOST|H/N]   # SSH-Knoten, Slurm-Cluster oder H/N per ProxyJump prüfen
ncue once | json      # Einmaliger Terminal- oder JSON-Schnappschuss
ncue help             # Alle CLI-Befehle und Optionen
```

## Host-RAM + GPU-VRAM & klappbarer Prozessbaum

Gruppiert Prozesse nach Befehl mit **HOST (Cyan) | GPU (Lila)**-Balken, `C`/`G`/`C+G`-Badges, klappbarem `[+]`/`[-]`-Prozessbaum und Hover-Tooltips (`PID/PPID`, `cwd`, volle Befehlszeile). Unter Windows automatischer Fallback von `nvidia-smi` auf **DXGI** für Intel/AMD-GPUs.

![Lokaler RAM, CPU, GPU und Prozessbaum](../assets/ncue-local.png)

## Integrierter Storage-(`df`)-Tab

Wechsle mit `d` in Native GUI, Web UI und TUI zwischen **Tree**, **Flat** und **Storage**, um lokale und entfernte Mounts (inkl. `/dev/shm`) mit Filter zu überwachen.

![Storage df Tab](../assets/ncue-storage.png)

## SSH Multi-Node & automatische Slurm-Cluster-Ansicht

Erkennt aktive `ssh`-Sitzungen und `~/.ssh/config`-Hosts automatisch (schreibgeschützt, `BatchMode=yes`, `ConnectTimeout=2`). Bei erkanntem Slurm (`scontrol` + `squeue`) zeigt `ncue` **SLURM NODES** + **SLURM JOBS**, aggregiert Live-GPU-Daten und bietet Ein-Klick-**ProxyJump** (`ssh -J <head> <compute>`).

![SSH- und Slurm-Cluster-Ansicht](../assets/ncue-slurm.png)

## Tastenkürzel (GUI, TUI & Web UI)

| Taste | Aktion |
|---|---|
| `/` | Filtern nach PID, Befehl, cmdline, `cwd`, Benutzer oder Mount |
| `?` / `h` | Tastenkürzel-Hilfe ein-/ausblenden |
| `1` / `2` | Zwischen LOCAL-Dashboard und SSH-Übersicht wechseln (GUI) |
| `m` / `c` / `g` / `p` | Sortieren nach MEM / CPU / GPU / PID |
| `t` / `e` | Tree / Flat umschalten, alles aus-/einklappen |
| `d` | Storage-(`df`)-Ansicht umschalten |
| `s` / `r` | SSH-Knoten neu abfragen (`r` aktualisiert TUI sofort) |
| `Space` | Live-Aktualisierung pausieren / fortsetzen |
| `w` | Eingebettetes Web-Dashboard aus der GUI öffnen |
| `Backspace` | Filter löschen oder aus ProxyJump-Knoten zurückkehren |
| `Esc` / `q` | Overlay/Suche schließen oder Fenster/TUI beenden |

## Aus dem Quellcode bauen

Voraussetzungen: [Bun](https://bun.sh/) (`>= 1.1`) und **Rust** (`stable` für Entwicklung/Tests; `nightly` + `rust-src` für `< 1 MiB` `-Z build-std` Release-Builds).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Unterstützung & Lizenz

- **Sponsor:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Lizenz:** [MIT](../../LICENSE)
