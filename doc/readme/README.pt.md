# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | **Português** | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**`top`, `gpustat` e monitoramento SSH/Slurm em um único binário <= 1 MiB.** Janela nativa, painel web ou TUI — abaixo de 5 MiB de RAM.

![ncue](../assets/ncue-demo.gif)

## Começar

Baixe `ncue-linux-x86_64` ou `ncue-windows-x86_64.exe` em [Releases](https://github.com/abysslover/ncue/releases) e execute:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

Execute `ncue` para a janela nativa, `ncue web` para o painel web ou `ncue tui` no terminal.

## Veja RAM do host e VRAM da GPU juntos

Os processos são agrupados por comando com barras divididas **HOST | GPU**, selos `C`/`G`/`C+G` e árvores recolhíveis.

![RAM do host e VRAM da GPU](../assets/ncue-local.png)

## Verifique montagens de armazenamento na mesma tela

Pressione `d` para abrir a aba **Storage (`df`)** com montagens locais e remotas, incluindo `/dev/shm`.

![Aba Storage](../assets/ncue-storage.png)

## Monitore hosts SSH e clusters Slurm

O `ncue` descobre hosts de `~/.ssh/config` em modo somente leitura, adiciona painéis **SLURM NODES / JOBS** e abre nós de computação via ProxyJump em um clique.

![Visão SSH e Slurm](../assets/ncue-slurm.png)

## Use no terminal ou em scripts

```sh
ncue top            # Principais comandos de Host e GPU
ncue gpu            # Resumo de GPU no estilo gpustat
ncue ssh [HOST|H/N] # Nó remoto, cluster Slurm ou ProxyJump
ncue json           # Snapshot JSON único
```

## Mais

| Quero | Ler |
|---|---|
| verificar downloads (Linux e Windows) | [Guia — Instalação](../guide.md#install) |
| ver todos os comandos e atalhos | [Guia — Atalhos](../guide.md#keyboard-shortcuts) |
| compilar do código-fonte | [Guia — Build](../guide.md#build-from-source) |
| resolver problemas de SSH, porta ou Wayland | [Guia — Solução de problemas](../guide.md#troubleshooting) |
| apoiar o projeto | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust puro com zero crates externos (apenas `std` + FFI do SO; X11 puro no Linux, Win32 GDI puro no Windows, servidor HTTP/SSE sem JS).

[MIT](../../LICENSE).
