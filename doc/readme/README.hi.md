# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | **हिन्दी** | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**एकल <= 1 MiB बाइनरी (<= 5 MiB RSS) में रीयल-टाइम `top` + `gpustat` + SSH और Slurm क्लस्टर डैशबोर्ड।**

नेटिव डेस्कटॉप विंडो खोलने के लिए `ncue` चलाएँ (Linux पर शुद्ध X11, Windows पर शुद्ध Win32 GDI — बिना Electron और बिना WebView), एम्बेडेड TypeScript वेब डैशबोर्ड के लिए `ncue web`, या टर्मिनल में `ncue tui` चलाएँ। शून्य बाहरी Rust क्रेट्स (केवल `std` + OS FFI)।

![ncue अवलोकन](../assets/ncue-demo.gif)

## इंस्टॉलेशन

[GitHub Releases](https://github.com/abysslover/ncue/releases) से `ncue-linux-x86_64` या `ncue-windows-x86_64.exe` और `SHA256SUMS.txt` डाउनलोड करें:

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

## त्वरित शुरुआत

```sh
ncue                  # नेटिव GUI बैकग्राउंड में खोलें (Linux X11 / Windows Win32)
ncue web [--port N]   # एम्बेडेड TypeScript वेब डैशबोर्ड (:8792)
ncue tui              # इंटरैक्टिव टर्मिनल डैशबोर्ड (VT100)
ncue top              # HOST | GPU विभाजित शीर्ष मेमोरी कमांड (C / G / C+G)
ncue gpu              # gpustat जैसा GPU + Compute/Graphics प्रोसेस विवरण
ncue ssh [HOST|H/N]   # SSH नोड्स, Slurm क्लस्टर या ProxyJump द्वारा H/N देखें
ncue once | json      # एक-बार टर्मिनल या JSON स्नैपशॉट
ncue help             # सभी CLI कमांड और विकल्प
```

## होस्ट RAM + GPU VRAM और प्रोसेस ट्री

कमांड के अनुसार प्रोसेस को **HOST (सियान) | GPU (बैंगनी)** बार, `C`/`G`/`C+G` बैज, `[+]`/`[-]` प्रोसेस ट्री और `PID/PPID`·`cwd`·पूर्ण `cmd` होवर टूलटिप के साथ दिखाता है। Windows पर `nvidia-smi` न होने पर Intel/AMD GPU के लिए **DXGI** पर स्वतः स्विच होता है।

![स्थानीय RAM, CPU, GPU और प्रोसेस ट्री](../assets/ncue-local.png)

## अंतर्निहित स्टोरेज (`df`) टैब

नेटिव GUI, Web UI और TUI में `d` दबाकर **Tree**, **Flat** और **Storage** के बीच स्विच करें और लोकल/रिमोट माउंट (`/dev/shm` सहित) देखें।

![स्टोरेज df टैब](../assets/ncue-storage.png)

## SSH मल्टी-नोड और स्वचालित Slurm क्लस्टर दृश्य

सक्रिय `ssh` सत्र और `~/.ssh/config` होस्ट स्वतः खोजता है (रीड-ओनली, `BatchMode=yes`, `ConnectTimeout=2`)। Slurm (`scontrol` + `squeue`) मिलने पर **SLURM NODES** + **SLURM JOBS** पैनल, GPU टेलीमेट्री और वन-क्लिक **ProxyJump** (`ssh -J <head> <compute>`) जोड़ता है।

![SSH और Slurm क्लस्टर दृश्य](../assets/ncue-slurm.png)

## कीबोर्ड शॉर्टकट (GUI, TUI और Web UI)

| कुंजी | कार्य |
|---|---|
| `/` | PID, कमांड, cmdline, `cwd`, उपयोगकर्ता या माउंट से फ़िल्टर करें |
| `?` / `h` | शॉर्टकट सहायता दिखाएँ / छिपाएँ |
| `1` / `2` | LOCAL और SSH ओवरव्यू के बीच स्विच करें (GUI) |
| `m` / `c` / `g` / `p` | MEM / CPU / GPU / PID से क्रमबद्ध करें |
| `t` / `e` | Tree / Flat बदलें या सभी खोलें / बंद करें |
| `d` | Storage (`df`) दृश्य बदलें |
| `s` / `r` | SSH नोड्स पुनः जाँचें (`r` TUI को तुरंत रीफ़्रेश करता है) |
| `Space` | लाइव अपडेट रोकें / शुरू करें |
| `w` | GUI से एम्बेडेड वेब डैशबोर्ड खोलें |
| `Backspace` | फ़िल्टर साफ़ करें या ProxyJump नोड से लौटें |
| `Esc` / `q` | ओवरले/खोज बंद करें या बाहर निकलें |

## स्रोत से बिल्ड करें

आवश्यकताएँ: [Bun](https://bun.sh/) (`>= 1.1`) और **Rust** (`stable` विकास/परीक्षण के लिए; `< 1 MiB` `-Z build-std` रिलीज़ बिल्ड के लिए `nightly` + `rust-src`)।

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## समर्थन और लाइसेंस

- **स्पॉन्सर:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **लाइसेंस:** [MIT](../../LICENSE)
