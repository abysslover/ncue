# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | **Português** | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Painel em tempo real de `top` + `gpustat` + clusters SSH e Slurm em um único binário <= 1 MiB (<= 5 MiB RSS).**

Execute `ncue` para abrir a janela nativa (X11 puro no Linux, Win32 GDI puro no Windows — sem Electron nem WebView), `ncue web` para o painel web TypeScript embutido ou `ncue tui` no terminal. Zero crates Rust externos (apenas `std` + OS FFI).

![Visão geral do ncue](../assets/ncue-demo.gif)

## Instalação

Baixe `ncue-linux-x86_64` ou `ncue-windows-x86_64.exe` e `SHA256SUMS.txt` em [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Início rápido

```sh
ncue                  # GUI nativa em segundo plano (Linux X11 / Windows Win32)
ncue web [--port N]   # Painel web TypeScript embutido (:8792)
ncue tui              # Painel interativo de terminal (Linux e Windows VT100)
ncue top              # Top memória HOST | GPU por comando (C / G / C+G)
ncue gpu              # Visão GPU estilo gpustat + processos Compute/Graphics
ncue ssh [HOST|H/N]   # Inspecionar nós SSH, Slurm ou H/N via ProxyJump
ncue once | json      # Snapshot único no terminal ou em JSON
ncue help             # Todos os comandos e opções CLI
```

## RAM do host + VRAM da GPU e árvore de processos

Agrupa processos por comando com barras **HOST (ciano) | GPU (roxo)**, emblemas `C`/`G`/`C+G`, árvore recolhível `[+]`/`[-]` e tooltips com `PID/PPID`, `cwd` e linha de comando completa. No Windows, alterna automaticamente de `nvidia-smi` para **DXGI** em GPUs Intel/AMD.

![RAM local, CPU, GPU e árvore de processos](../assets/ncue-local.png)

## Aba de armazenamento (`df`)

Alterne entre **Tree**, **Flat** e **Storage** (`d`) na GUI nativa, Web UI e TUI para monitorar montagens locais e remotas (incluindo `/dev/shm`).

![Aba Storage df](../assets/ncue-storage.png)

## Multi-nó SSH e detecção automática do Slurm

Descobre sessões `ssh` ativas e hosts em `~/.ssh/config` automaticamente (somente leitura, `BatchMode=yes`, `ConnectTimeout=2`). Ao detectar Slurm (`scontrol` + `squeue`), adiciona **SLURM NODES** + **SLURM JOBS**, agrega telemetria de GPU e oferece drill-down com um clique via **ProxyJump** (`ssh -J <head> <compute>`).

![Visão SSH e cluster Slurm](../assets/ncue-slurm.png)

## Atalhos de teclado (GUI, TUI e Web UI)

| Tecla | Ação |
|---|---|
| `/` | Filtrar por PID, comando, cmdline, `cwd`, usuário ou montagem |
| `?` / `h` | Alternar ajuda de atalhos |
| `1` / `2` | Alternar entre painel LOCAL e visão geral SSH (GUI) |
| `m` / `c` / `g` / `p` | Ordenar por MEM / CPU / GPU / PID |
| `t` / `e` | Alternar Tree / Flat e expandir ou recolher tudo |
| `d` | Alternar aba Storage (`df`) |
| `s` / `r` | Re-sondar nós SSH (`r` também atualiza TUI) |
| `Space` | Pausar / retomar atualizações |
| `w` | Abrir painel web embutido a partir da GUI |
| `Backspace` | Limpar filtro ou voltar de um nó ProxyJump |
| `Esc` / `q` | Fechar overlay/busca ou sair |

## Compilar a partir do código-fonte

Pré-requisitos: [Bun](https://bun.sh/) (`>= 1.1`) e **Rust** (`stable` para desenvolvimento/testes; `nightly` + `rust-src` para builds release `< 1 MiB` com `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Apoio e licença

- **Patrocinar:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Licença:** [MIT](../../LICENSE)
