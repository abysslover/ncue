# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | **Bahasa Indonesia** | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Pemantauan `top`, `gpustat`, dan SSH/Slurm dalam satu biner <= 1 MiB.** Jendela desktop native, dasbor web, atau TUI — di bawah 5 MiB RAM.

![ncue](../assets/ncue-demo.gif)

## Mulai

Unduh `ncue-linux-x86_64` atau `ncue-windows-x86_64.exe` dari [Releases](https://github.com/abysslover/ncue/releases), lalu jalankan:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Jalankan `ncue` untuk jendela desktop, `ncue web` untuk tampilan browser, atau `ncue tui` di terminal.

## Lihat RAM host dan VRAM GPU bersamaan

Proses dikelompokkan per perintah dengan bilah terpisah **HOST | GPU**, lencana `C`/`G`/`C+G`, dan pohon proses yang dapat dilipat.

![RAM host dan VRAM GPU](../assets/ncue-local.png)

## Cek mount penyimpanan tanpa pindah tampilan

Tekan `d` untuk membuka tab **Storage (`df`)** bagi mount lokal maupun remote, termasuk `/dev/shm`.

![Tab Storage](../assets/ncue-storage.png)

## Pantau host SSH dan klaster Slurm

`ncue` menemukan host `~/.ssh/config` secara baca-saja, menambahkan panel **SLURM NODES / JOBS**, dan membuka node komputasi lewat ProxyJump sekali klik.

![Tampilan SSH dan Slurm](../assets/ncue-slurm.png)

## Gunakan dari terminal atau skrip

```sh
ncue top            # Perintah teratas Host & GPU
ncue gpu            # Ringkasan GPU ala gpustat
ncue ssh [HOST|H/N] # Node remote, klaster Slurm, atau ProxyJump
ncue json           # Snapshot JSON sekali jalan
```

## Selengkapnya

| Saya ingin | Baca |
|---|---|
| memverifikasi unduhan (Linux & Windows) | [Panduan — Instalasi](../guide.md#install) |
| melihat semua perintah dan pintasan | [Panduan — Pintasan](../guide.md#keyboard-shortcuts) |
| membangun dari sumber | [Panduan — Build](../guide.md#build-from-source) |
| mengatasi masalah SSH, port, atau Wayland | [Panduan — Pemecahan Masalah](../guide.md#troubleshooting) |
| mendukung proyek ini | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust murni dengan nol crate eksternal (hanya `std` + OS FFI; X11 murni di Linux, Win32 GDI murni di Windows, server HTTP/SSE tanpa JS).

[MIT](../../LICENSE).
