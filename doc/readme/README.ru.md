# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | **Русский** | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`, `gpustat` и мониторинг SSH/Slurm в одном бинарнике <= 1 МиБ.** Нативное окно, веб-панель или TUI — меньше 5 МиБ ОЗУ.

![ncue](../assets/ncue-demo.gif)

## Быстрый старт

Скачайте `ncue-linux-x86_64` или `ncue-windows-x86_64.exe` в [Releases](https://github.com/abysslover/ncue/releases), затем:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Запустите `ncue` для нативного окна, `ncue web` для веб-панели или `ncue tui` в терминале.

## ОЗУ хоста и VRAM GPU на одном экране

Процессы группируются по командам с разделённой шкалой **HOST | GPU**, метками `C`/`G`/`C+G` и сворачиваемым деревом.

![ОЗУ хоста и VRAM GPU](../assets/ncue-local.png)

## Проверка дисков без выхода из панели

Нажмите `d`, чтобы открыть вкладку **Storage (`df`)** с локальными и удалёнными точками монтирования, включая `/dev/shm`.

![Вкладка Storage](../assets/ncue-storage.png)

## Мониторинг SSH-хостов и кластеров Slurm

`ncue` автоматически находит хосты из `~/.ssh/config` (только чтение), добавляет панели **SLURM NODES / JOBS** и открывает вычислительные узлы через ProxyJump в один клик.

![SSH и Slurm кластер](../assets/ncue-slurm.png)

## Использование из терминала и скриптов

```sh
ncue top            # Топ команд по памяти Host и GPU
ncue gpu            # Сводка GPU в стиле gpustat
ncue ssh [HOST|H/N] # Удалённый узел, кластер Slurm или ProxyJump
ncue json           # Разовый JSON-снимок
```

## Подробнее

| Мне нужно | Читать |
|---|---|
| проверить контрольные суммы (Linux и Windows) | [Руководство — Установка](../guide.md#install) |
| посмотреть все команды и горячие клавиши | [Руководство — Клавиши](../guide.md#keyboard-shortcuts) |
| собрать из исходников | [Руководство — Сборка](../guide.md#build-from-source) |
| решить проблемы с SSH, портом или Wayland | [Руководство — Устранение неполадок](../guide.md#troubleshooting) |
| поддержать проект | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% чистый Rust без внешних крейтов (только `std` + FFI ОС; чистый X11 в Linux, чистый Win32 GDI в Windows, HTTP/SSE-сервер без JS).

[MIT](../../LICENSE).
