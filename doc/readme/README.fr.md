# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | **Français** | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Tableau de bord temps réel `top` + `gpustat` + SSH et Slurm dans un seul binaire <= 1 Mio (<= 5 Mio RSS).**

Lancez `ncue` pour ouvrir la fenêtre native (X11 pur sous Linux, Win32 GDI pur sous Windows — sans Electron ni WebView), `ncue web` pour le tableau de bord web TypeScript intégré ou `ncue tui` dans le terminal. Zéro crate Rust externe (`std` + OS FFI uniquement).

![Aperçu de ncue](../assets/ncue-demo.gif)

## Installation

Téléchargez `ncue-linux-x86_64` ou `ncue-windows-x86_64.exe` et `SHA256SUMS.txt` depuis [GitHub Releases](https://github.com/abysslover/ncue/releases) :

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

## Démarrage rapide

```sh
ncue                  # GUI native détachée (Linux X11 / Windows Win32)
ncue web [--port N]   # Tableau de bord web TypeScript intégré (:8792)
ncue tui              # Tableau de bord interactif dans le terminal
ncue top              # Top mémoire HOST | GPU par commande (C / G / C+G)
ncue gpu              # Vue GPU façon gpustat + processus Compute/Graphics
ncue ssh [HOST|H/N]   # Inspecter les nœuds SSH, Slurm ou H/N via ProxyJump
ncue once | json      # Instantané terminal ou JSON unique
ncue help             # Toutes les commandes et options CLI
```

## RAM hôte + VRAM GPU et arbre de processus

Regroupe les processus par commande avec barres **HOST (cyan) | GPU (violet)**, badges `C` / `G` / `C+G`, arbre repliable `[+]`/`[-]` et infobulles (`PID/PPID`, `cwd`, ligne de commande complète). Sous Windows, bascule automatiquement de `nvidia-smi` vers **DXGI** pour les GPU Intel/AMD.

![RAM locale, CPU, GPU et arbre de processus](../assets/ncue-local.png)

## Onglet Stockage (`df`)

Basculez entre **Tree**, **Flat** et **Storage** (`d`) dans la GUI native, l'interface web et la TUI pour suivre les montages locaux et distants (dont `/dev/shm`).

![Onglet Storage df](../assets/ncue-storage.png)

## Multi-nœuds SSH et détection automatique Slurm

Découvre automatiquement les sessions `ssh` actives et les hôtes de `~/.ssh/config` (lecture seule, `BatchMode=yes`, `ConnectTimeout=2`). Lorsque Slurm (`scontrol` + `squeue`) est présent, `ncue` affiche **SLURM NODES** + **SLURM JOBS**, agrège la télémétrie GPU et permet un accès en un clic par **ProxyJump** (`ssh -J <head> <compute>`).

![Vue SSH et cluster Slurm](../assets/ncue-slurm.png)

## Raccourcis clavier (GUI, TUI et Web UI)

| Touche | Action |
|---|---|
| `/` | Filtrer par PID, commande, cmdline, `cwd`, utilisateur ou montage |
| `?` / `h` | Afficher/masquer l'aide des raccourcis |
| `1` / `2` | Basculer entre LOCAL et vue d'ensemble SSH (GUI) |
| `m` / `c` / `g` / `p` | Trier par MEM / CPU / GPU / PID |
| `t` / `e` | Basculer Tree / Flat et tout déplier / replier |
| `d` | Basculer l'onglet Storage (`df`) |
| `s` / `r` | Re-sonder les nœuds SSH (`r` rafraîchit aussi la TUI) |
| `Space` | Mettre en pause / reprendre les mises à jour |
| `w` | Ouvrir le tableau de bord web intégré depuis la GUI |
| `Backspace` | Effacer le filtre ou quitter un nœud ProxyJump |
| `Esc` / `q` | Fermer l'overlay/recherche ou quitter |

## Compiler depuis les sources

Prérequis : [Bun](https://bun.sh/) (`>= 1.1`) et **Rust** (`stable` pour dev/tests ; `nightly` + `rust-src` pour les builds release `< 1 Mio` avec `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Soutien et licence

- **Sponsor :** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Licence :** [MIT](../../LICENSE)
