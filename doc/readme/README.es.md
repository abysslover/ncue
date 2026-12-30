# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | **Español** | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`, `gpustat` y monitorización SSH/Slurm en un solo binario <= 1 MiB.** Ventana nativa, panel web o TUI con menos de 5 MiB de RAM.

![ncue](../assets/ncue-demo.gif)

## Empezar

Descarga `ncue-linux-x86_64` o `ncue-windows-x86_64.exe` desde [Releases](https://github.com/abysslover/ncue/releases) y ejecuta:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Usa `ncue` para la ventana nativa, `ncue web` para el panel web o `ncue tui` en tu terminal.

## Ver RAM del host y VRAM de GPU juntas

Agrupa procesos por comando con barras divididas **HOST | GPU**, insignias `C`/`G`/`C+G` y árboles plegables.

![RAM del host y VRAM de GPU](../assets/ncue-local.png)

## Revisar almacenamiento sin salir de la vista

Pulsa `d` para abrir la pestaña **Storage (`df`)** con montajes locales y remotos, incluido `/dev/shm`.

![Pestaña de almacenamiento](../assets/ncue-storage.png)

## Supervisar hosts SSH y clústeres Slurm

Descubre hosts de `~/.ssh/config` en modo solo lectura, añade paneles **SLURM NODES / JOBS** y abre nodos de cómputo con ProxyJump en un clic.

![Vista SSH y Slurm](../assets/ncue-slurm.png)

## Usar desde la terminal o un script

```sh
ncue top            # Comandos con mayor uso de Host y GPU
ncue gpu            # Resumen de GPU al estilo gpustat
ncue ssh [HOST|H/N] # Nodo remoto, clúster Slurm o ProxyJump
ncue json           # Instantánea JSON única
```

## Más

| Quiero | Leer |
|---|---|
| verificar descargas (Linux y Windows) | [Guía — Instalación](../guide.md#install) |
| ver todos los comandos y atajos | [Guía — Atajos](../guide.md#keyboard-shortcuts) |
| compilar desde el código fuente | [Guía — Compilación](../guide.md#build-from-source) |
| resolver problemas de SSH, puerto o Wayland | [Guía — Solución de problemas](../guide.md#troubleshooting) |
| apoyar el proyecto | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust puro con cero crates externos (solo `std` + FFI del SO; X11 puro en Linux, Win32 GDI puro en Windows y servidor HTTP/SSE sin JS).

[MIT](../../LICENSE).
