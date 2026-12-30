# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | **Bahasa Indonesia** | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**Dasbor real-time `top` + `gpustat` + klaster SSH & Slurm dalam satu biner <= 1 MiB (<= 5 MiB RSS).**

Jalankan `ncue` untuk membuka jendela desktop native (X11 murni di Linux, Win32 GDI murni di Windows — tanpa Electron, tanpa WebView), `ncue web` untuk dasbor web TypeScript bawaan, atau `ncue tui` di terminal. Nol crate Rust eksternal (hanya `std` + OS FFI).

![Ringkasan ncue](../assets/ncue-demo.gif)

## Instalasi

Unduh `ncue-linux-x86_64` atau `ncue-windows-x86_64.exe` beserta `SHA256SUMS.txt` dari [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Mulai Cepat

```sh
ncue                  # GUI native di latar belakang (Linux X11 / Windows Win32)
ncue web [--port N]   # Dasbor web TypeScript bawaan (:8792)
ncue tui              # Dasbor terminal interaktif (Linux & Windows VT100)
ncue top              # Daftar perintah teratas memori HOST | GPU (C / G / C+G)
ncue gpu              # Ringkasan GPU ala gpustat + proses Compute/Graphics
ncue ssh [HOST|H/N]   # Pantau node SSH, klaster Slurm, atau H/N lewat ProxyJump
ncue once | json      # Snapshot sekali jalan di terminal atau JSON
ncue help             # Semua perintah dan opsi CLI
```

## RAM Host + VRAM GPU & Pohon Proses

Mengelompokkan proses berdasarkan perintah dengan bilah **HOST (cyan) | GPU (ungu)**, lencana `C`/`G`/`C+G`, pohon proses `[+]`/`[-]`, serta tooltip (`PID/PPID`, `cwd`, perintah lengkap). Di Windows otomatis beralih dari `nvidia-smi` ke **DXGI** untuk GPU Intel/AMD.

![RAM lokal, CPU, GPU, dan pohon proses](../assets/ncue-local.png)

## Tab Penyimpanan (`df`) Bawaan

Berpindah antara **Tree**, **Flat**, dan **Storage** (`d`) di GUI Native, Web UI, dan TUI untuk memantau mount lokal maupun jarak jauh (termasuk `/dev/shm`) dengan pencarian cepat.

![Tab Storage df](../assets/ncue-storage.png)

## Multi-Node SSH & Tampilan Klaster Slurm Otomatis

Menemukan sesi `ssh` aktif dan host `~/.ssh/config` secara otomatis (hanya-baca, `BatchMode=yes`, `ConnectTimeout=2`). Saat Slurm (`scontrol` + `squeue`) terdeteksi, `ncue` menampilkan **SLURM NODES** + **SLURM JOBS**, menggabungkan telemetri GPU, dan mendukung drill-down sekali klik lewat **ProxyJump** (`ssh -J <head> <compute>`).

![Tampilan SSH dan klaster Slurm](../assets/ncue-slurm.png)

## Pintasan Keyboard (GUI, TUI & Web UI)

| Tombol | Aksi |
|---|---|
| `/` | Filter berdasarkan PID, perintah, cmdline, `cwd`, pengguna, atau mount |
| `?` / `h` | Tampilkan / sembunyikan bantuan pintasan |
| `1` / `2` | Beralih antara dasbor LOCAL dan ringkasan SSH (GUI) |
| `m` / `c` / `g` / `p` | Urutkan berdasarkan MEM / CPU / GPU / PID |
| `t` / `e` | Ubah Tree / Flat, atau buka / lipat semua |
| `d` | Beralih ke tampilan Storage (`df`) |
| `s` / `r` | Pindai ulang node SSH (`r` juga menyegarkan TUI segera) |
| `Space` | Jeda / lanjutkan pembaruan langsung |
| `w` | Buka dasbor web bawaan dari GUI |
| `Backspace` | Hapus filter atau kembali dari node ProxyJump |
| `Esc` / `q` | Tutup bantuan/pencarian atau keluar |

## Bangun dari Kode Sumber

Prasyarat: [Bun](https://bun.sh/) (`>= 1.1`) dan **Rust** (`stable` untuk pengembangan/tes; `nightly` + `rust-src` untuk build rilis `< 1 MiB` dengan `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Dukungan & Lisensi

- **Sponsor:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Lisensi:** [MIT](../../LICENSE)
