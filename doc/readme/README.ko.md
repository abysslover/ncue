# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | **한국어**

**1 MiB 이하 단일 실행 파일(메모리 5 MiB 이하)로 동작하는 실시간 `top` + `gpustat` + SSH·Slurm 클러스터 대시보드.**

`ncue`를 실행하면 네이티브 데스크톱 창(Linux 순수 X11, Windows 순수 Win32 GDI — Electron·WebView 없음)이 열립니다. `ncue web`으로 내장 TypeScript 웹 대시보드를, `ncue tui`로 터미널 대시보드를 쓸 수 있습니다. 외부 Rust 크레이트 0개(`std` + OS FFI만 사용).

![ncue 전체 화면](../assets/ncue-demo.gif)

## 설치

[GitHub Releases](https://github.com/abysslover/ncue/releases)에서 `ncue-linux-x86_64` 또는 `ncue-windows-x86_64.exe`와 `SHA256SUMS.txt`를 내려받습니다.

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

## 빠른 시작

```sh
ncue                  # 네이티브 GUI 백그라운드 실행 (Linux X11 / Windows Win32)
ncue web [--port N]   # 내장 TypeScript 웹 대시보드 (:8792, 백그라운드)
ncue tui              # 대화형 터미널 대시보드 (Linux & Windows VT100)
ncue top              # HOST | GPU 분할 메모리 상위 명령 (C / G / C+G)
ncue gpu              # gpustat 스타일 GPU + 연산/그래픽 프로세스 요약
ncue ssh [HOST|H/N]   # SSH 노드·Slurm 클러스터·ProxyJump(H/N) 조회
ncue once | json      # 1회성 터미널 또는 JSON 스냅샷 출력
ncue help             # 전체 CLI 명령 및 옵션 보기
```

## 호스트 RAM + GPU VRAM & 접이식 프로세스 트리

명령 단위로 프로세스를 묶어 **HOST(하늘색) | GPU(보라색)** 분할 막대, `C` / `G` / `C+G` GPU 사용 배지, `[+]`/`[-]` 접이식 프로세스 트리, `PID/PPID`·작업 경로(`cwd`)·전체 명령줄 호버 툴팁을 보여 줍니다. Windows에서는 `nvidia-smi`가 없을 때 Intel/AMD GPU용 **DXGI**로 자동 전환됩니다.

![로컬 RAM, CPU, GPU 및 프로세스 트리](../assets/ncue-local.png)

## 내장 스토리지(`df`) 탭

네이티브 GUI, 웹 UI, TUI 모두에서 `d` 키 또는 탭 클릭으로 **Tree** · **Flat** · **Storage**를 전환하며 로컬 및 원격 마운트(`/dev/shm` 포함)를 실시간으로 확인하고 필터링할 수 있습니다.

![스토리지 df 탭](../assets/ncue-storage.png)

## SSH 멀티 노드 및 자동 Slurm 클러스터 보기

실행 중인 `ssh` 세션과 `~/.ssh/config` 호스트를 자동으로 탐색합니다(읽기 전용, `BatchMode=yes`, `ConnectTimeout=2`). 원격 노드를 선택하면 로컬과 동일한 전체 대시보드로 보여 주며, Slurm(`scontrol` + `squeue`)이 감지되면 **SLURM NODES** + **SLURM JOBS** 패널과 GPU 노드 집계 텔레메트리를 자동으로 추가하고 원클릭 **ProxyJump**(`ssh -J <head> <compute>`) 드릴다운을 지원합니다.

![SSH 및 Slurm 클러스터 화면](../assets/ncue-slurm.png)

## 단축키 (네이티브 GUI, TUI, 웹 UI)

| 키 | 동작 |
|---|---|
| `/` | PID, 명령어, cmdline, `cwd`, 사용자, 마운트 경로 검색 |
| `?` / `h` | 단축키 도움말 토글 |
| `1` / `2` | LOCAL 대시보드 / SSH 전체 보기 전환 (GUI) |
| `m` / `c` / `g` / `p` | MEM / CPU / GPU / PID 기준 정렬 |
| `t` / `e` | Tree · Flat 전환 / 전체 펼치기·접기 |
| `d` | Storage(`df`) 보기 전환 |
| `s` / `r` | SSH 노드 다시 조회 (`r`은 TUI 즉시 새로고침 포함) |
| `Space` | 실시간 갱신 일시 정지 / 재개 |
| `w` | GUI에서 내장 웹 대시보드 열기 |
| `Backspace` | 검색어 지우기 또는 ProxyJump 계산 노드에서 복귀 |
| `Esc` / `q` | 도움말·검색 닫기, 또는 창 닫기·TUI 종료 |

## 소스에서 빌드하기

사전 준비: 내장 웹 UI 번들용 [Bun](https://bun.sh/) (`>= 1.1`), **Rust** (개발·테스트용 `stable`, `<= 1 MiB` `-Z build-std` 릴리즈 빌드용 `nightly` + `rust-src`).

```sh
bun run typecheck      # TypeScript 엄격 타입 검사
bun run build          # 웹 UI 번들 및 gzip 압축 (cargo build 전 실행)
bun run test           # TypeScript 단위 테스트
cargo clippy --all-targets -- -D warnings
cargo test             # Rust 단위·통합 테스트
bun run release        # Linux + Windows x86_64 크로스 빌드 및 <= 1 MiB 검증
```

## 문제 해결

- **`:8792` 포트가 이미 사용 중일 때:** 기존 `ncue web`이 떠 있으면 자동으로 재사용합니다. 다른 프로그램이 점유 중이면 `ncue web --port 8793` 또는 `ncue web --fg --port 0`을 사용하세요.
- **SSH 노드가 `offline`으로 나올 때:** `ncue`는 비대화형(`BatchMode=yes`, `ConnectTimeout=2`)으로만 조회하므로 암호를 묻지 않습니다. `ssh -vvv -o BatchMode=yes -o ConnectTimeout=2 <host> hostname`으로 연결을 확인하거나 `--no-probe-ssh`로 유휴 호스트 조회를 건너뛰세요.
- **Wayland 전용 Linux 및 WSL2:** `DISPLAY`가 없는 환경에서는 `ncue web --no-open` 또는 `ncue tui`를 사용하세요.

## 후원 및 라이선스

- **후원:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **라이선스:** [MIT](../../LICENSE)
