# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | **한국어**

**`top`, `gpustat`, SSH·Slurm 모니터링을 1 MiB 이하 단일 실행 파일 하나로.** 네이티브 데스크톱 창, 웹 대시보드, TUI 모두 메모리 5 MiB 이하로 동작합니다.

![ncue](../assets/ncue-demo.gif)

## 시작하기

[Releases](https://github.com/abysslover/ncue/releases)에서 `ncue-linux-x86_64` 또는 `ncue-windows-x86_64.exe`를 내려받은 뒤 실행합니다.

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

`ncue`는 데스크톱 창, `ncue web`은 웹 대시보드, `ncue tui`는 터미널 화면을 엽니다.

## 호스트 RAM과 GPU VRAM을 한눈에

명령 단위로 프로세스를 묶어 **HOST | GPU** 분할 막대, `C`/`G`/`C+G` 배지, 접이식 트리로 보여 줍니다.

![호스트 RAM 및 GPU VRAM](../assets/ncue-local.png)

## 화면을 벗어나지 않고 스토리지 확인

`d` 키를 누르면 **Storage (`df`)** 탭에서 `/dev/shm`을 포함한 로컬·원격 마운트를 바로 확인합니다.

![스토리지 탭](../assets/ncue-storage.png)

## SSH 호스트와 Slurm 클러스터 감시

`~/.ssh/config` 호스트를 읽기 전용으로 자동 탐색하고, **SLURM NODES / JOBS** 패널과 원클릭 ProxyJump 계산 노드 진입을 지원합니다.

![SSH 및 Slurm 클러스터 화면](../assets/ncue-slurm.png)

## 터미널·스크립트에서 쓰기

```sh
ncue top            # Host & GPU 상위 명령
ncue gpu            # gpustat 스타일 GPU 요약
ncue ssh [HOST|H/N] # 원격 노드, Slurm 클러스터, ProxyJump 조회
ncue json           # 1회성 JSON 스냅샷
```

## 더 보기

| 하고 싶은 것 | 문서 |
|---|---|
| Linux·Windows 내려받기 및 체크섬 검증 | [가이드 — 설치](../guide.md#install) |
| 전체 CLI 명령과 단축키 보기 | [가이드 — 단축키](../guide.md#keyboard-shortcuts) |
| 직접 빌드하기 | [가이드 — 빌드](../guide.md#build-from-source) |
| SSH·포트·Wayland 문제 해결 | [가이드 — 문제 해결](../guide.md#troubleshooting) |
| 프로젝트 후원하기 | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% 순수 Rust, 외부 Rust 크레이트 0개(`std` + OS FFI만 사용; Linux 순수 X11, Windows 순수 Win32 GDI, 제로-JS HTTP/SSE 서버).

[MIT](../../LICENSE).
