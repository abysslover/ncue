# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | **Tiếng Việt** | [한국어](README.ko.md)

**Giám sát `top`, `gpustat` và SSH/Slurm trong một tệp thực thi duy nhất <= 1 MiB.** Cửa sổ native, bảng điều khiển web hoặc TUI — dưới 5 MiB RAM.

![ncue](../assets/ncue-demo.gif)

## Bắt đầu

Tải `ncue-linux-x86_64` hoặc `ncue-windows-x86_64.exe` từ [Releases](https://github.com/abysslover/ncue/releases), sau đó chạy:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Chạy `ncue` cho cửa sổ desktop, `ncue web` cho giao diện trình duyệt, hoặc `ncue tui` trong terminal.

## Xem đồng thời RAM máy chủ và VRAM GPU

Tiến trình được nhóm theo lệnh với thanh chia **HOST | GPU**, nhãn `C`/`G`/`C+G` và cây tiến trình có thể thu gọn.

![RAM máy chủ và VRAM GPU](../assets/ncue-local.png)

## Kiểm tra ổ đĩa ngay trong cùng giao diện

Nhấn `d` để mở tab **Storage (`df`)** cho các điểm gắn kết cục bộ và từ xa, bao gồm `/dev/shm`.

![Tab Storage](../assets/ncue-storage.png)

## Theo dõi máy chủ SSH và cụm Slurm

`ncue` tự động phát hiện máy chủ `~/.ssh/config` ở chế độ chỉ đọc, thêm bảng **SLURM NODES / JOBS** và mở node tính toán qua ProxyJump chỉ với một cú nhấp.

![Giao diện SSH và Slurm](../assets/ncue-slurm.png)

## Dùng từ terminal hoặc script

```sh
ncue top            # Các lệnh dùng nhiều Host & GPU nhất
ncue gpu            # Tóm tắt GPU kiểu gpustat
ncue ssh [HOST|H/N] # Node từ xa, cụm Slurm hoặc ProxyJump
ncue json           # Ảnh chụp JSON một lần
```

## Xem thêm

| Tôi muốn | Đọc |
|---|---|
| kiểm tra tải xuống (Linux & Windows) | [Hướng dẫn — Cài đặt](../guide.md#install) |
| xem mọi lệnh CLI và phím tắt | [Hướng dẫn — Phím tắt](../guide.md#keyboard-shortcuts) |
| tự biên dịch từ mã nguồn | [Hướng dẫn — Biên dịch](../guide.md#build-from-source) |
| xử lý lỗi SSH, cổng hoặc Wayland | [Hướng dẫn — Khắc phục sự cố](../guide.md#troubleshooting) |
| ủng hộ dự án | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust thuần không dùng crate bên ngoài (chỉ `std` + OS FFI; X11 thuần trên Linux, Win32 GDI thuần trên Windows, máy chủ HTTP/SSE không JS).

[MIT](../../LICENSE).
