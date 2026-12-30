# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | **Deutsch** | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`, `gpustat` und SSH/Slurm-Monitoring in einer <= 1 MiB Binary.** Natives Desktop-Fenster, Web-Dashboard oder TUI — unter 5 MiB RAM.

![ncue](../assets/ncue-demo.gif)

## Start

Lade `ncue-linux-x86_64` oder `ncue-windows-x86_64.exe` aus [Releases](https://github.com/abysslover/ncue/releases) herunter und starte:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Starte `ncue` für das Desktop-Fenster, `ncue web` für das Browser-Dashboard oder `ncue tui` im Terminal.

## Host-RAM und GPU-VRAM gemeinsam sehen

Prozesse werden pro Befehl gruppiert — mit geteilten **HOST | GPU**-Balken, `C`/`G`/`C+G`-Badges und aufklappbaren Bäumen.

![Host-RAM und GPU-VRAM](../assets/ncue-local.png)

## Speicher-Mounts direkt in derselben Ansicht prüfen

Drücke `d` für den Tab **Storage (`df`)** mit lokalen und entfernten Mounts inklusive `/dev/shm`.

![Storage-Tab](../assets/ncue-storage.png)

## SSH-Hosts und Slurm-Cluster beobachten

`ncue` erkennt `~/.ssh/config`-Hosts schreibgeschützt, zeigt **SLURM NODES / JOBS** an und öffnet Compute-Knoten per Klick über ProxyJump.

![SSH- und Slurm-Ansicht](../assets/ncue-slurm.png)

## Im Terminal oder Skript nutzen

```sh
ncue top            # Host- & GPU-Top-Befehle
ncue gpu            # GPU-Übersicht im gpustat-Stil
ncue ssh [HOST|H/N] # Remote-Node, Slurm-Cluster oder ProxyJump
ncue json           # Einmaliger JSON-Snapshot
```

## Mehr

| Ich möchte | Lesen |
|---|---|
| Downloads prüfen (Linux & Windows) | [Guide — Installation](../guide.md#install) |
| alle CLI-Befehle und Tastenkürzel sehen | [Guide — Tastenkürzel](../guide.md#keyboard-shortcuts) |
| selbst kompilieren | [Guide — Build](../guide.md#build-from-source) |
| SSH-, Port- oder Wayland-Probleme lösen | [Guide — Fehlerbehebung](../guide.md#troubleshooting) |
| das Projekt unterstützen | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% reines Rust ohne externe Crates (nur `std` + OS-FFI; reines X11 unter Linux, reines Win32 GDI unter Windows, Zero-JS-HTTP/SSE-Server).

[MIT](../../LICENSE).
