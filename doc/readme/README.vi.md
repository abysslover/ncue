# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | **Tiếng Việt** | [한국어](README.ko.md)

**Bảng điều khiển thời gian thực `top` + `gpustat` + cụm SSH & Slurm trong một tệp nhị phân <= 1 MiB (<= 5 MiB RSS).**

Chạy `ncue` để mở cửa sổ gốc (X11 thuần trên Linux, Win32 GDI thuần trên Windows — không Electron, không WebView), `ncue web` cho giao diện web TypeScript tích hợp, hoặc `ncue tui` ngay trong terminal. Không phụ thuộc crate Rust ngoài (chỉ `std` + OS FFI).

![Tổng quan ncue](../assets/ncue-demo.gif)

## Cài đặt

Tải `ncue-linux-x86_64` hoặc `ncue-windows-x86_64.exe` cùng `SHA256SUMS.txt` từ [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## Bắt đầu nhanh

```sh
ncue                  # Mở GUI gốc chạy nền (Linux X11 / Windows Win32)
ncue web [--port N]   # Bảng điều khiển web TypeScript tích hợp (:8792)
ncue tui              # Giao diện terminal tương tác (Linux & Windows VT100)
ncue top              # Top bộ nhớ chia HOST | GPU theo lệnh (C / G / C+G)
ncue gpu              # Xem GPU kiểu gpustat và tiến trình Compute/Graphics
ncue ssh [HOST|H/N]   # Xem nút SSH, cụm Slurm hoặc H/N qua ProxyJump
ncue once | json      # Chụp nhanh một lần ra terminal hoặc JSON
ncue help             # Toàn bộ lệnh và tùy chọn CLI
```

## RAM máy chủ + VRAM GPU & Cây tiến trình thu gọn

Nhóm tiến trình theo lệnh với thanh chia **HOST (xanh lơ) | GPU (tím)**, nhãn `C`/`G`/`C+G`, cây tiến trình `[+]`/`[-]` và chú thích khi di chuột (`PID/PPID`, `cwd`, dòng lệnh đầy đủ). Trên Windows tự động chuyển từ `nvidia-smi` sang **DXGI** cho GPU Intel/AMD.

![RAM cục bộ, CPU, GPU và cây tiến trình](../assets/ncue-local.png)

## Thẻ Lưu trữ (`df`) tích hợp

Chuyển giữa **Tree**, **Flat** và **Storage** (`d`) trên cả Native GUI, Web UI và TUI để theo dõi các phân vùng cục bộ và từ xa (gồm `/dev/shm`) kèm lọc nhanh.

![Thẻ Storage df](../assets/ncue-storage.png)

## Đa nút SSH & Tự động hiển thị cụm Slurm

Tự động phát hiện các phiên `ssh` đang chạy và máy chủ trong `~/.ssh/config` (chỉ đọc, `BatchMode=yes`, `ConnectTimeout=2`). Khi phát hiện Slurm (`scontrol` + `squeue`), `ncue` thêm bảng **SLURM NODES** + **SLURM JOBS**, tổng hợp thông số GPU trực tiếp và hỗ trợ truy cập một chạm qua **ProxyJump** (`ssh -J <head> <compute>`).

![Giao diện SSH và cụm Slurm](../assets/ncue-slurm.png)

## Phím tắt (GUI, TUI & Web UI)

| Phím | Tác dụng |
|---|---|
| `/` | Lọc theo PID, lệnh, cmdline, `cwd`, người dùng hoặc điểm gắn kết |
| `?` / `h` | Bật / tắt bảng phím tắt |
| `1` / `2` | Chuyển giữa LOCAL và tổng quan SSH (GUI) |
| `m` / `c` / `g` / `p` | Sắp xếp theo MEM / CPU / GPU / PID |
| `t` / `e` | Chuyển Tree / Flat hoặc mở / thu gọn tất cả |
| `d` | Bật / tắt chế độ Storage (`df`) |
| `s` / `r` | Quét lại các nút SSH (`r` cũng làm mới TUI ngay) |
| `Space` | Tạm dừng / tiếp tục cập nhật trực tiếp |
| `w` | Mở bảng điều khiển web tích hợp từ GUI |
| `Backspace` | Xóa bộ lọc hoặc quay lại từ nút ProxyJump |
| `Esc` / `q` | Đóng trợ giúp/tìm kiếm hoặc thoát |

## Biên dịch từ mã nguồn

Yêu cầu: [Bun](https://bun.sh/) (`>= 1.1`) và **Rust** (`stable` để phát triển/kiểm thử; `nightly` + `rust-src` cho bản phát hành `< 1 MiB` với `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## Hỗ trợ & Giấy phép

- **Tài trợ:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **Giấy phép:** [MIT](../../LICENSE)
