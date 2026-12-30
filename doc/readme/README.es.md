# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | **Español** | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Panel en tiempo real de `top` + `gpustat` + clústeres SSH y Slurm en un único binario <= 1 MiB (<= 5 MiB RSS).**

Ejecuta `ncue` para abrir la ventana nativa (X11 puro en Linux, Win32 GDI puro en Windows — sin Electron ni WebView), `ncue web` para el panel web TypeScript integrado o `ncue tui` en la terminal. Cero crates externos en Rust (solo `std` + OS FFI).

![Vista general de ncue](../assets/ncue-demo.gif)

## Instalación

Descarga `ncue-linux-x86_64` o `ncue-windows-x86_64.exe` y `SHA256SUMS.txt` desde [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Inicio rápido

```sh
ncue                  # GUI nativa en segundo plano (Linux X11 / Windows Win32)
ncue web [--port N]   # Panel web TypeScript integrado (:8792)
ncue tui              # Panel interactivo de terminal (Linux y Windows VT100)
ncue top              # Comandos con mayor memoria dividida HOST | GPU (C / G / C+G)
ncue gpu              # Vista estilo gpustat de GPU y procesos Compute/Graphics
ncue ssh [HOST|H/N]   # Inspeccionar nodos SSH, Slurm o H/N vía ProxyJump
ncue once | json      # Captura puntual en terminal o JSON
ncue help             # Todos los comandos y opciones CLI
```

## RAM del host + VRAM de GPU y árbol de procesos

Agrupa procesos por comando con barras divididas **HOST (cian) | GPU (púrpura)**, insignias `C` / `G` / `C+G`, árbol plegable `[+]`/`[-]` y descripciones flotantes con `PID/PPID`, `cwd` y línea de comandos completa. En Windows usa **DXGI** automáticamente si no hay `nvidia-smi`.

![RAM local, CPU, GPU y árbol de procesos](../assets/ncue-local.png)

## Pestaña de almacenamiento (`df`)

Alterna entre **Tree**, **Flat** y **Storage** (`d`) en la GUI nativa, la Web UI y la TUI para supervisar montajes locales y remotos (incluido `/dev/shm`) con filtro instantáneo.

![Pestaña Storage df](../assets/ncue-storage.png)

## Multi-nodo SSH y vista automática de Slurm

Descubre sesiones `ssh` activas y hosts de `~/.ssh/config` automáticamente (solo lectura, `BatchMode=yes`, `ConnectTimeout=2`). Al detectar Slurm (`scontrol` + `squeue`), añade paneles **SLURM NODES** + **SLURM JOBS**, agrega telemetría GPU en vivo y permite inspección directa por **ProxyJump** (`ssh -J <head> <compute>`).

![Vista SSH y clúster Slurm](../assets/ncue-slurm.png)

## Atajos de teclado (GUI, TUI y Web UI)

| Tecla | Acción |
|---|---|
| `/` | Filtrar por PID, comando, cmdline, `cwd`, usuario o montaje |
| `?` / `h` | Mostrar u ocultar ayuda de atajos |
| `1` / `2` | Alternar entre panel LOCAL y vista general SSH (GUI) |
| `m` / `c` / `g` / `p` | Ordenar por MEM / CPU / GPU / PID |
| `t` / `e` | Alternar Tree / Flat y expandir o contraer todo |
| `d` | Alternar vista Storage (`df`) |
| `s` / `r` | Re-sondear nodos SSH (`r` también refresca TUI) |
| `Space` | Pausar o reanudar actualizaciones en vivo |
| `w` | Abrir panel web integrado desde la GUI |
| `Backspace` | Limpiar filtro o volver del nodo ProxyJump |
| `Esc` / `q` | Cerrar ayuda/búsqueda o salir |

## Compilar desde el código fuente

Requisitos: [Bun](https://bun.sh/) (`>= 1.1`) y **Rust** (`stable` para desarrollo/pruebas; `nightly` + `rust-src` para compilación release `< 1 MiB` con `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Apoyo y licencia

- **Patrocinar:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Licencia:** [MIT](../../LICENSE)
