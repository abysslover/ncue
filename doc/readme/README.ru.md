# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | **Русский** | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Панель мониторинга `top` + `gpustat` + SSH и Slurm в реальном времени в одном бинарном файле <= 1 МиБ (<= 5 МиБ RSS).**

Запустите `ncue`, чтобы открыть нативное окно (чистый X11 в Linux, чистый Win32 GDI в Windows — без Electron и WebView), `ncue web` для встроенного TypeScript веб-интерфейса или `ncue tui` в терминале. Ноль внешних Rust-крейтов (только `std` + OS FFI).

![Обзор ncue](../assets/ncue-demo.gif)

## Установка

Скачайте `ncue-linux-x86_64` или `ncue-windows-x86_64.exe` и `SHA256SUMS.txt` из [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Быстрый старт

```sh
ncue                  # Нативный GUI в фоне (Linux X11 / Windows Win32)
ncue web [--port N]   # Встроенная TypeScript веб-панель (:8792)
ncue tui              # Интерактивный терминальный интерфейс (VT100)
ncue top              # Топ памяти HOST | GPU по командам (C / G / C+G)
ncue gpu              # Сводка GPU в стиле gpustat и процессов Compute/Graphics
ncue ssh [HOST|H/N]   # Проверка узлов SSH, Slurm или H/N через ProxyJump
ncue once | json      # Разовый снимок в терминал или JSON
ncue help             # Все команды и опции CLI
```

## Хост RAM + GPU VRAM и сворачиваемое дерево процессов

Группирует процессы по командам со шкалами **HOST (голубой) | GPU (фиолетовый)**, метками `C`/`G`/`C+G`, сворачиваемым деревом `[+]`/`[-]` и всплывающими подсказками (`PID/PPID`, `cwd`, полная команда). В Windows автоматически переключается с `nvidia-smi` на **DXGI** для GPU Intel/AMD.

![Локальные RAM, CPU, GPU и дерево процессов](../assets/ncue-local.png)

## Вкладка хранилища (`df`)

Переключайтесь между **Tree**, **Flat** и **Storage** (`d`) в GUI, веб-интерфейсе и TUI для контроля локальных и удалённых разделов (включая `/dev/shm`) с мгновенным фильтром.

![Вкладка Storage df](../assets/ncue-storage.png)

## Мульти-узлы SSH и автоматический обзор Slurm

Автоматически находит активные сессии `ssh` и хосты из `~/.ssh/config` (только чтение, `BatchMode=yes`, `ConnectTimeout=2`). При обнаружении Slurm (`scontrol` + `squeue`) добавляет панели **SLURM NODES** + **SLURM JOBS**, агрегирует телеметрию GPU и поддерживает переход в один клик через **ProxyJump** (`ssh -J <head> <compute>`).

![Обзор SSH и кластера Slurm](../assets/ncue-slurm.png)

## Горячие клавиши (GUI, TUI и Web UI)

| Клавиша | Действие |
|---|---|
| `/` | Фильтр по PID, команде, cmdline, `cwd`, пользователю или разделу |
| `?` / `h` | Показать / скрыть справку по клавишам |
| `1` / `2` | Переключение между LOCAL и обзором SSH (GUI) |
| `m` / `c` / `g` / `p` | Сортировка по MEM / CPU / GPU / PID |
| `t` / `e` | Переключить Tree / Flat и развернуть / свернуть всё |
| `d` | Переключить вкладку Storage (`df`) |
| `s` / `r` | Повторно опросить узлы SSH (`r` также обновляет TUI) |
| `Space` | Пауза / возобновление обновлений |
| `w` | Открыть встроенную веб-панель из GUI |
| `Backspace` | Очистить фильтр или вернуться из узла ProxyJump |
| `Esc` / `q` | Закрыть окно справки/поиска или выйти |

## Сборка из исходников

Требования: [Bun](https://bun.sh/) (`>= 1.1`) и **Rust** (`stable` для разработки/тестов; `nightly` + `rust-src` для релизных сборок `< 1 МиБ` с `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Поддержка и лицензия

- **Спонсорство:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Лицензия:** [MIT](../../LICENSE)
