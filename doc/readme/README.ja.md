# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | **日本語** | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`、`gpustat`、SSH/Slurm 監視を 1 MiB 以下の単一バイナリに。** ネイティブウィンドウ、Web ダッシュボード、TUI のすべてが 5 MiB 未満のメモリで動作します。

![ncue](../assets/ncue-demo.gif)

## はじめる

[Releases](https://github.com/abysslover/ncue/releases) から `ncue-linux-x86_64` または `ncue-windows-x86_64.exe` を取得して実行します。

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

デスクトップ画面は `ncue`、ブラウザ画面は `ncue web`、ターミナル画面は `ncue tui` で開きます。

## ホスト RAM と GPU VRAM をまとめて表示

コマンド単位でプロセスを集約し、**HOST | GPU** 分割バー、`C`/`G`/`C+G` バッジ、折りたたみツリーで表示します。

![ホスト RAM と GPU VRAM](../assets/ncue-local.png)

## 画面を切り替えずにストレージを確認

`d` キーで **Storage (`df`)** タブを開き、`/dev/shm` を含むローカル・リモートマウントを一覧できます。

![ストレージタブ](../assets/ncue-storage.png)

## SSH ホストと Slurm クラスタを監視

`~/.ssh/config` のホストを読み取り専用で自動検出し、**SLURM NODES / JOBS** パネルとワンクリック ProxyJump に対応します。

![SSH と Slurm クラスタ表示](../assets/ncue-slurm.png)

## ターミナルやスクリプトから使う

```sh
ncue top            # Host・GPU 上位コマンド
ncue gpu            # gpustat 形式の GPU サマリー
ncue ssh [HOST|H/N] # リモートノード、Slurm、ProxyJump
ncue json           # ワンショット JSON スナップショット
```

## 詳細

| やりたいこと | 参照 |
|---|---|
| ダウンロード検証（Linux・Windows） | [ガイド — インストール](../guide.md#install) |
| 全 CLI コマンドとショートカット | [ガイド — ショートカット](../guide.md#keyboard-shortcuts) |
| ソースからビルドする | [ガイド — ビルド](../guide.md#build-from-source) |
| SSH・ポート・Wayland のトラブル対応 | [ガイド — トラブルシューティング](../guide.md#troubleshooting) |
| プロジェクトを支援する | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% 純粋な Rust・外部 Rust クレートゼロ（`std` + OS FFI のみ、Linux 純粋 X11、Windows 純粋 Win32 GDI、ゼロ JS HTTP/SSE サーバー）。

[MIT](../../LICENSE).
