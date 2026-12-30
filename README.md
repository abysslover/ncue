# ncue

**English** | [简体中文](doc/readme/README.zh-CN.md) | [हिन्दी](doc/readme/README.hi.md) | [Español](doc/readme/README.es.md) | [العربية](doc/readme/README.ar.md) | [Français](doc/readme/README.fr.md) | [Português](doc/readme/README.pt.md) | [Bahasa Indonesia](doc/readme/README.id.md) | [Русский](doc/readme/README.ru.md) | [Deutsch](doc/readme/README.de.md) | [日本語](doc/readme/README.ja.md) | [Tiếng Việt](doc/readme/README.vi.md) | [한국어](doc/readme/README.ko.md)

**`top`, `gpustat`, and SSH/Slurm monitoring in one <= 1 MiB binary.** Native desktop window, web dashboard, or TUI — under 5 MiB RAM.

![ncue](doc/assets/ncue-demo.gif)

## Start

Get `ncue-linux-x86_64` or `ncue-windows-x86_64.exe` from [Releases](https://github.com/abysslover/ncue/releases), then:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Run `ncue` for the desktop window, `ncue web` for the browser view, or `ncue tui` in your terminal.

## See host RAM and GPU VRAM together

Processes are grouped by command with split **HOST | GPU** bars, `C`/`G`/`C+G` badges, and collapsible trees.

![Host RAM and GPU VRAM](doc/assets/ncue-local.png)

## Check storage mounts without leaving the view

Press `d` to open the **Storage (`df`)** tab for local and remote mounts, including `/dev/shm`.

![Storage tab](doc/assets/ncue-storage.png)

## Watch SSH hosts and Slurm clusters

`ncue` discovers `~/.ssh/config` hosts read-only, adds **SLURM NODES / JOBS** panels, and opens compute nodes over one-click ProxyJump.

![SSH and Slurm cluster view](doc/assets/ncue-slurm.png)

## Use it from a terminal or script

```sh
ncue top            # Host & GPU top commands
ncue gpu            # gpustat-style GPU summary
ncue ssh [HOST|H/N] # Remote node, Slurm cluster, or ProxyJump
ncue json           # One-shot JSON snapshot
```

## More

| I want to | Read |
|---|---|
| verify downloads (Linux & Windows) | [Guide — Install](doc/guide.md#install) |
| see every CLI command and shortcut | [Guide — Commands & Shortcuts](doc/guide.md#keyboard-shortcuts) |
| build it myself | [Guide — Build](doc/guide.md#build-from-source) |
| fix SSH, port, or Wayland issues | [Guide — Troubleshooting](doc/guide.md#troubleshooting) |
| support the project | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% pure Rust with zero external crates (`std` + OS FFI only; pure X11 on Linux, pure Win32 GDI on Windows, zero-JS HTTP/SSE server).

[MIT](LICENSE).
