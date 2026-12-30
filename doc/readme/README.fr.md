# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | **Français** | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`, `gpustat` et supervision SSH/Slurm dans un seul binaire <= 1 MiB.** Fenêtre native, tableau de bord web ou TUI — sous 5 MiB de RAM.

![ncue](../assets/ncue-demo.gif)

## Démarrer

Téléchargez `ncue-linux-x86_64` ou `ncue-windows-x86_64.exe` depuis [Releases](https://github.com/abysslover/ncue/releases), puis :

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Lancez `ncue` pour la fenêtre native, `ncue web` pour la vue navigateur ou `ncue tui` dans votre terminal.

## Voir RAM hôte et VRAM GPU ensemble

Les processus sont regroupés par commande avec barres **HOST | GPU**, badges `C`/`G`/`C+G` et arborescence pliable.

![RAM hôte et VRAM GPU](../assets/ncue-local.png)

## Vérifier les montages disque sans quitter la vue

Appuyez sur `d` pour ouvrir l'onglet **Storage (`df`)** pour les montages locaux et distants, y compris `/dev/shm`.

![Onglet Stockage](../assets/ncue-storage.png)

## Surveiller hôtes SSH et clusters Slurm

`ncue` découvre `~/.ssh/config` en lecture seule, ajoute les panneaux **SLURM NODES / JOBS** et ouvre les nœuds de calcul en un clic via ProxyJump.

![Vue SSH et Slurm](../assets/ncue-slurm.png)

## Utiliser depuis un terminal ou un script

```sh
ncue top            # Principales commandes Host & GPU
ncue gpu            # Résumé GPU façon gpustat
ncue ssh [HOST|H/N] # Nœud distant, cluster Slurm ou ProxyJump
ncue json           # Instantané JSON ponctuel
```

## Plus

| Je souhaite | Lire |
|---|---|
| vérifier les téléchargements (Linux & Windows) | [Guide — Installation](../guide.md#install) |
| voir toutes les commandes et raccourcis | [Guide — Raccourcis](../guide.md#keyboard-shortcuts) |
| compiler depuis les sources | [Guide — Compilation](../guide.md#build-from-source) |
| résoudre un souci SSH, port ou Wayland | [Guide — Dépannage](../guide.md#troubleshooting) |
| soutenir le projet | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust pur avec zéro crate externe (`std` + FFI système uniquement ; X11 pur sur Linux, Win32 GDI pur sur Windows, serveur HTTP/SSE sans JS).

[MIT](../../LICENSE).
