# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | **日本語** | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**1 MiB 以下の単一バイナリ（RSS 5 MiB 以下）で動作するリアルタイム `top` + `gpustat` + SSH / Slurm クラスターダッシュボード。**

`ncue` を実行するとネイティブデスクトップウィンドウ（Linux は純粋 X11、Windows は純粋 Win32 GDI — Electron / WebView 不使用）が開きます。`ncue web` で組み込み TypeScript Web ダッシュボード、`ncue tui` でターミナルダッシュボードも利用できます。外部 Rust クレートはゼロ（`std` + OS FFI のみ）。

![ncue 概要](../assets/ncue-demo.gif)

## インストール

[GitHub Releases](https://github.com/abysslover/ncue/releases) から `ncue-linux-x86_64` または `ncue-windows-x86_64.exe` と `SHA256SUMS.txt` をダウンロードします。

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

## クイックスタート

```sh
ncue                  # ネイティブ GUI をバックグラウンド起動 (Linux X11 / Windows Win32)
ncue web [--port N]   # 組み込み TypeScript Web ダッシュボード (:8792)
ncue tui              # インタラクティブ TUI ダッシュボード (Linux & Windows VT100)
ncue top              # HOST | GPU 分割メモリ上位コマンド (C / G / C+G)
ncue gpu              # gpustat 風 GPU + Compute/Graphics プロセス一覧
ncue ssh [HOST|H/N]   # SSH ノード・Slurm クラスター・ProxyJump (H/N) を確認
ncue once | json      # ワンショットのターミナル / JSON スナップショット出力
ncue help             # すべての CLI コマンドとオプション
```

## ホスト RAM + GPU VRAM と折りたたみ可能なプロセスツリー

コマンド別にプロセスを集約し、**HOST（シアン）| GPU（パープル）** の分割バー、`C` / `G` / `C+G` バッジ、`[+]`/`[-]` 折りたたみツリー、`PID/PPID`・`cwd`・フル `cmd` ホバーツールチップを表示します。Windows では `nvidia-smi` がない場合に Intel/AMD GPU 向け **DXGI** へ自動フォールバックします。

![ローカル RAM・CPU・GPU・プロセスツリー](../assets/ncue-local.png)

## 組み込みストレージ（`df`）タブ

ネイティブ GUI・Web UI・TUI のすべてで `d` キーにより **Tree** / **Flat** / **Storage** を切り替え、ローカルおよびリモートマウント（`/dev/shm` を含む）をインライン検索付きで確認できます。

![ストレージ df タブ](../assets/ncue-storage.png)

## SSH マルチノードと Slurm クラスター自動検出

アクティブな `ssh` セッションと `~/.ssh/config` のホストを自動検出します（読み取り専用、`BatchMode=yes`、`ConnectTimeout=2`）。リモートノードを選択するとローカルと同じ完全ダッシュボードを表示し、Slurm（`scontrol` + `squeue`）を検出した場合は **SLURM NODES** + **SLURM JOBS** パネルと GPU ノード集計テレメトリを追加、ワンクリックの **ProxyJump**（`ssh -J <head> <compute>`）ドリルダウンにも対応します。

![SSH および Slurm クラスター画面](../assets/ncue-slurm.png)

## キーボードショートカット (GUI / TUI / Web UI)

| キー | 動作 |
|---|---|
| `/` | PID・コマンド・cmdline・`cwd`・ユーザー・マウントで絞り込み |
| `?` / `h` | ショートカット一覧の表示切り替え |
| `1` / `2` | LOCAL ダッシュボードと SSH 概要の切り替え (GUI) |
| `m` / `c` / `g` / `p` | MEM / CPU / GPU / PID で並び替え |
| `t` / `e` | Tree / Flat 切り替え、全展開 / 全折りたたみ |
| `d` | Storage（`df`）表示の切り替え |
| `s` / `r` | SSH ノードを再プローブ（`r` は TUI の即時更新も実行） |
| `Space` | ライブ更新の一時停止 / 再開 |
| `w` | GUI から組み込み Web ダッシュボードを開く |
| `Backspace` | フィルター解除または ProxyJump ノードから戻る |
| `Esc` / `q` | ヘルプ・検索を閉じる、またはウィンドウ終了 / TUI 終了 |

## ソースからビルド

必要なツール: 組み込み Web UI バンドル用の [Bun](https://bun.sh/) (`>= 1.1`)、**Rust**（開発・テストは `stable`、`< 1 MiB` `-Z build-std` リリースビルドは `nightly` + `rust-src`）。

```sh
bun run typecheck
bun run build          # cargo build の前に Web UI をバンドル
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release        # Linux + Windows x86_64 ビルド & <= 1 MiB 検証
```

## サポート & ライセンス

- **スポンサー:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **ライセンス:** [MIT](../../LICENSE)
