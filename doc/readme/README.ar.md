# ncue (`Node + CUE`)

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | **العربية** | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**لوحة مراقبة فورية تجمع `top` + `gpustat` + عُقد SSH و Slurm في ملف تنفيذي واحد <= 1 MiB (ذاكرة <= 5 MiB RSS).**

شغّل `ncue` لفتح النافذة الأصلية (X11 خالص على Linux و Win32 GDI خالص على Windows — بدون Electron أو WebView)، أو `ncue web` للوحة الويب المدمجة بـ TypeScript، أو `ncue tui` في الطرفية. بدون أي حزم Rust خارجية (`std` + OS FFI فقط).

![نظرة عامة على ncue](../assets/ncue-demo.gif)

## التثبيت

نزّل `ncue-linux-x86_64` أو `ncue-windows-x86_64.exe` مع `SHA256SUMS.txt` من [GitHub Releases](https://github.com/abysslover/ncue/releases):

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

## بداية سريعة

```sh
ncue                  # تشغيل الواجهة الرسومية الأصلية في الخلفية
ncue web [--port N]   # تشغيل لوحة الويب المدمجة TypeScript (:8792)
ncue tui              # لوحة طرفية تفاعلية (Linux و Windows VT100)
ncue top              # أعلى الأوامر استهلاكاً للذاكرة HOST | GPU
ncue gpu              # عرض GPU بأسلوب gpustat وعمليات Compute/Graphics
ncue ssh [HOST|H/N]   # فحص عُقد SSH و Slurm أو H/N عبر ProxyJump
ncue once | json      # لقطة فورية في الطرفية أو JSON
ncue help             # جميع أوامر وخيارات CLI
```

## ذاكرة المضيف RAM + GPU VRAM وشجرة العمليات

يجمع العمليات حسب الأمر بأشرطة **HOST (سماوي) | GPU (بنفسجي)** وشارات `C`/`G`/`C+G` وشجرة قابلة للطي `[+]`/`[-]` وتلميحات تمرير (`PID/PPID` و `cwd` والأمر الكامل). على Windows ينتقل تلقائياً من `nvidia-smi` إلى **DXGI** لبطاقات Intel/AMD.

![الذاكرة المحلية و CPU و GPU وشجرة العمليات](../assets/ncue-local.png)

## تبويب التخزين المدمج (`df`)

بدّل بين **Tree** و **Flat** و **Storage** بالمفتاح `d` في الواجهة الأصلية والويب و TUI لمراقبة الأقراص المحلية والبعيدة (بما فيها `/dev/shm`).

![تبويب Storage df](../assets/ncue-storage.png)

## مراقبة عُقد SSH المتعددة واكتشاف Slurm تلقائياً

يكتشف جلسات `ssh` النشطة ومضيفي `~/.ssh/config` تلقائياً (للقراءة فقط، `BatchMode=yes`، `ConnectTimeout=2`). عند اكتشاف Slurm (`scontrol` + `squeue`) يضيف لوحتي **SLURM NODES** + **SLURM JOBS** مع تجميع قياسات GPU والتنقل بنقرة واحدة عبر **ProxyJump** (`ssh -J <head> <compute>`).

![عرض SSH وعنقود Slurm](../assets/ncue-slurm.png)

## اختصارات لوحة المفاتيح (GUI و TUI و Web UI)

| المفتاح | الإجراء |
|---|---|
| `/` | التصفية حسب PID أو الأمر أو cmdline أو `cwd` أو المستخدم أو القرص |
| `?` / `h` | إظهار / إخفاء قائمة الاختصارات |
| `1` / `2` | التبديل بين LOCAL ونظرة SSH العامة (GUI) |
| `m` / `c` / `g` / `p` | الترتيب حسب MEM / CPU / GPU / PID |
| `t` / `e` | تبديل Tree / Flat أو توسيع / طي الكل |
| `d` | تبديل عرض Storage (`df`) |
| `s` / `r` | إعادة فحص عُقد SSH (`r` يحدّث TUI فوراً) |
| `Space` | إيقاف مؤقت / استئناف التحديث المباشر |
| `w` | فتح لوحة الويب المدمجة من GUI |
| `Backspace` | مسح التصفية أو العودة من عقدة ProxyJump |
| `Esc` / `q` | إغلاق المساعدة/البحث أو الخروج |

## البناء من المصدر

المتطلبات: [Bun](https://bun.sh/) (`>= 1.1`) و **Rust** (`stable` للتطوير والاختبارات؛ `nightly` + `rust-src` لإصدارات `< 1 MiB` عبر `-Z build-std`).

```sh
bun run typecheck
bun run build
bun run test
cargo clippy --all-targets -- -D warnings
cargo test
bun run release
```

## الدعم والترخيص

- **الرعاية:** [GitHub Sponsors](https://github.com/sponsors/abysslover)
- **الترخيص:** [MIT](../../LICENSE)
