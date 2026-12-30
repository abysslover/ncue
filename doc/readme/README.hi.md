# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | **हिन्दी** | [Español](README.es.md) | [العربية](README.ar.md) | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**एक ही <= 1 MiB बाइनरी में `top`, `gpustat` और SSH/Slurm मॉनिटरिंग।** नेटिव डेस्कटॉप विंडो, वेब डैशबोर्ड या TUI — 5 MiB से कम RAM में।

![ncue](../assets/ncue-demo.gif)

## शुरुआत करें

[Releases](https://github.com/abysslover/ncue/releases) से `ncue-linux-x86_64` या `ncue-windows-x86_64.exe` डाउनलोड करें और चलाएँ:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

डेस्कटॉप विंडो के लिए `ncue`, ब्राउज़र व्यू के लिए `ncue web`, या टर्मिनल के लिए `ncue tui` चलाएँ।

## होस्ट RAM और GPU VRAM एक साथ देखें

प्रोसेस कमांड के अनुसार **HOST | GPU** विभाजित बार, `C`/`G`/`C+G` बैज और फोल्ड होने वाले ट्री में दिखते हैं।

![होस्ट RAM और GPU VRAM](../assets/ncue-local.png)

## उसी व्यू में स्टोरेज माउंट जाँचें

`/dev/shm` सहित लोकल और रिमोट माउंट देखने के लिए `d` दबाकर **Storage (`df`)** टैब खोलें।

![स्टोरेज टैब](../assets/ncue-storage.png)

## SSH होस्ट और Slurm क्लस्टर की निगरानी

`ncue` रीड-ओनली मोड में `~/.ssh/config` होस्ट खोजता है, **SLURM NODES / JOBS** पैनल जोड़ता है और एक क्लिक में ProxyJump से कंप्यूट नोड खोलता है।

![SSH और Slurm क्लस्टर दृश्य](../assets/ncue-slurm.png)

## टर्मिनल या स्क्रिप्ट से उपयोग

```sh
ncue top            # Host और GPU के शीर्ष कमांड
ncue gpu            # gpustat जैसा GPU सारांश
ncue ssh [HOST|H/N] # रिमोट नोड, Slurm क्लस्टर या ProxyJump
ncue json           # वन-शॉट JSON स्नैपशॉट
```

## अधिक जानकारी

| मुझे चाहिए | पढ़ें |
|---|---|
| डाउनलोड सत्यापन (Linux और Windows) | [गाइड — इंस्टॉल](../guide.md#install) |
| सभी CLI कमांड और शॉर्टकट | [गाइड — शॉर्टकट](../guide.md#keyboard-shortcuts) |
| सोर्स से बिल्ड करना | [गाइड — बिल्ड](../guide.md#build-from-source) |
| SSH, पोर्ट या Wayland समस्या समाधान | [गाइड — ट्रबलशूटिंग](../guide.md#troubleshooting) |
| प्रोजेक्ट को सपोर्ट करना | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% शुद्ध Rust और शून्य बाहरी क्रेट (केवल `std` + OS FFI; Linux पर शुद्ध X11, Windows पर शुद्ध Win32 GDI, शून्य-JS HTTP/SSE सर्वर)।

[MIT](../../LICENSE).
