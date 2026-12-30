# ncue

[English](../../README.md) | **简体中文** | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**将 `top`、`gpustat` 与 SSH/Slurm 监控集于一个 <= 1 MiB 的单文件二进制中。** 原生桌面窗口、Web 面板或 TUI，内存占用均低于 5 MiB。

![ncue](../assets/ncue-demo.gif)

## 开始使用

从 [Releases](https://github.com/abysslover/ncue/releases) 下载 `ncue-linux-x86_64` 或 `ncue-windows-x86_64.exe`：

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

运行 `ncue` 打开原生窗口，`ncue web` 打开内置网页面板，`ncue tui` 在终端中使用。

## 同屏查看主机内存与 GPU 显存

按命令聚合进程，提供 **HOST | GPU** 分段内存条、`C`/`G`/`C+G` 标识和可折叠进程树。

![主机内存与 GPU 显存](../assets/ncue-local.png)

## 无需切换工具即可查看磁盘挂载

按 `d` 切换到 **Storage (`df`)** 标签页，查看包括 `/dev/shm` 在内的本地与远程挂载。

![存储标签页](../assets/ncue-storage.png)

## 监控 SSH 主机与 Slurm 集群

只读自动发现 `~/.ssh/config` 主机，检测到 Slurm 时展示 **SLURM NODES / JOBS** 面板，并支持一键 ProxyJump 进入计算节点。

![SSH 与 Slurm 集群视图](../assets/ncue-slurm.png)

## 在终端或脚本中使用

```sh
ncue top            # Host 与 GPU 内存占用排行
ncue gpu            # gpustat 风格 GPU 摘要
ncue ssh [HOST|H/N] # 远程节点、Slurm 集群或 ProxyJump
ncue json           # 单次 JSON 快照
```

## 更多

| 我想 | 查看 |
|---|---|
| 校验下载文件（Linux 与 Windows） | [指南 — 安装](../guide.md#install) |
| 查看全部 CLI 命令与快捷键 | [指南 — 快捷键](../guide.md#keyboard-shortcuts) |
| 从源码构建 | [指南 — 构建](../guide.md#build-from-source) |
| 排查 SSH、端口或 Wayland 问题 | [指南 — 故障排查](../guide.md#troubleshooting) |
| 赞助此项目 | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% 纯 Rust，零外部 Rust crate（仅 `std` + 系统 FFI；Linux 纯 X11，Windows 纯 Win32 GDI，零 JS HTTP/SSE 服务器）。

[MIT](../../LICENSE).
