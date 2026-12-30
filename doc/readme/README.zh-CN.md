# ncue (`Node + CUE`)

[English](../../README.md) | **简体中文** | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**单个 <= 1 MiB 二进制文件（内存 <= 5 MiB RSS）中的实时 `top` + `gpustat` + SSH 与 Slurm 集群监控面板。**

直接运行 `ncue` 打开原生桌面窗口（Linux 纯 X11，Windows 纯 Win32 GDI — 无 Electron、无 WebView），运行 `ncue web` 打开内置 TypeScript Web 面板，或运行 `ncue tui` 使用终端界面。零外部 Rust 依赖（仅 `std` + OS FFI）。

![ncue 总览](../assets/ncue-demo.gif)

## 安装

从 [GitHub Releases](https://github.com/abysslover/ncue/releases) 下载 `ncue-linux-x86_64` 或 `ncue-windows-x86_64.exe` 与 `SHA256SUMS.txt`：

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

## 快速开始

```sh
ncue                  # 后台启动原生 GUI (Linux X11 / Windows Win32)
ncue web [--port N]   # 启动内置 TypeScript Web 面板 (:8792)
ncue tui              # 交互式终端面板 (Linux & Windows VT100)
ncue top              # 按 HOST | GPU 拆分的内存占用排行 (C / G / C+G)
ncue gpu              # gpustat 风格 GPU 与计算/图形进程详情
ncue ssh [HOST|H/N]   # 查看 SSH 节点、Slurm 集群或经 ProxyJump 访问 H/N
ncue once | json      # 单次终端或 JSON 快照输出
ncue help             # 查看所有 CLI 命令与选项
```

## 主机内存 + GPU 显存与可折叠进程树

按命令聚合进程，以 **HOST（青色）| GPU（紫色）** 分段条、`C` / `G` / `C+G` 标识、`[+]`/`[-]` 折叠进程树及悬停提示（`PID/PPID`、`cwd`、完整 `cmd`）清晰展示资源占用。Windows 下缺少 `nvidia-smi` 时自动回退到 Intel/AMD GPU 的 **DXGI**。

![本地 RAM、CPU、GPU 与进程树](../assets/ncue-local.png)

## 内置存储（`df`）标签页

在原生 GUI、Web UI 与 TUI 中按 `d` 即可在 **Tree**、**Flat**、**Storage** 间切换，实时查看本地与远程挂载点（包含 `/dev/shm`）并支持过滤。

![存储 df 标签页](../assets/ncue-storage.png)

## SSH 多节点与自动 Slurm 集群视图

自动发现活跃 `ssh` 会话与 `~/.ssh/config` 主机（只读、`BatchMode=yes`、`ConnectTimeout=2`）。选中任意远程节点即可看到与本地一致的完整面板；检测到 Slurm（`scontrol` + `squeue`）时自动附加 **SLURM NODES** + **SLURM JOBS** 面板与 GPU 聚合监控，并支持一键 **ProxyJump**（`ssh -J <head> <compute>`）钻取计算节点。

![SSH 与 Slurm 集群视图](../assets/ncue-slurm.png)

## 快捷键 (原生 GUI、TUI、Web UI)

| 按键 | 功能 |
|---|---|
| `/` | 按 PID、命令、cmdline、`cwd`、用户或挂载点搜索 |
| `?` / `h` | 切换快捷键帮助面板 |
| `1` / `2` | 切换 LOCAL 面板与 SSH 总览 (GUI) |
| `m` / `c` / `g` / `p` | 按 MEM / CPU / GPU / PID 排序 |
| `t` / `e` | 切换 Tree / Flat，或全部展开 / 折叠 |
| `d` | 切换 Storage（`df`）视图 |
| `s` / `r` | 重新探测 SSH 节点（`r` 同时立即刷新 TUI） |
| `Space` | 暂停 / 恢复实时刷新 |
| `w` | 从 GUI 打开内置 Web 面板 |
| `Backspace` | 清除过滤或从 ProxyJump 节点返回 |
| `Esc` / `q` | 关闭弹窗/搜索，或退出窗口/TUI |

## 从源码构建

需要 [Bun](https://bun.sh/) (`>= 1.1`) 打包内置 Web UI，以及 **Rust**（开发/测试用 `stable`，`< 1 MiB` `-Z build-std` 发布构建用 `nightly` + `rust-src`）。

```sh
bun run typecheck
bun run build          # cargo build 前先打包 Web UI
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release        # 交叉构建 Linux + Windows x86_64 并校验 <= 1 MiB
```

## 赞助与许可

- **赞助:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **许可证:** [MIT](../../LICENSE)
