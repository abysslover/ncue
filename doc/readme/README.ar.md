# ncue

[English](../../README.md) | [简体中文](README.zh-CN.md) | [हिन्दी](README.hi.md) | [Español](README.es.md) | **العربية** | [Français](README.fr.md) | [Português](README.pt.md) | [Bahasa Indonesia](README.id.md) | [Русский](README.ru.md) | [Deutsch](README.de.md) | [日本語](README.ja.md) | [Tiếng Việt](README.vi.md) | [한국어](README.ko.md)

**مراقبة `top` و`gpustat` وSSH/Slurm في ملف تنفيذي واحد بحجم <= 1 MiB.** نافذة سطح مكتب أصلية أو لوحة ويب أو TUI باستهلاك أقل من 5 MiB من الذاكرة.

![ncue](../assets/ncue-demo.gif)

## البدء السريع

نزّل `ncue-linux-x86_64` أو `ncue-windows-x86_64.exe` من [Releases](https://github.com/abysslover/ncue/releases)، ثم شغّل:

```sh
install -m 0755 ncue-linux-x86_64 ~/.local/bin/ncue
ncue
```

شغّل `ncue` للنافذة الأصلية، أو `ncue web` للوحة المتصفح، أو `ncue tui` في الطرفية.

## عرض ذاكرة المضيف وذاكرة GPU معًا

يُجمّع العمليات حسب الأمر مع أشرطة **HOST | GPU**، وشارات `C`/`G`/`C+G`، وشجرة عمليات قابلة للطي.

![ذاكرة المضيف وذاكرة GPU](../assets/ncue-local.png)

## فحص التخزين دون مغادرة الواجهة

اضغط `d` لفتح تبويب **Storage (`df`)** لعرض الأقراص المحلية والبعيدة بما في ذلك `/dev/shm`.

![تبويب التخزين](../assets/ncue-storage.png)

## مراقبة مضيفي SSH وعناقيد Slurm

يكتشف مضيفي `~/.ssh/config` للقراءة فقط، ويضيف لوحات **SLURM NODES / JOBS**، ويفتح عقد الحوسبة عبر ProxyJump بنقرة واحدة.

![واجهة SSH وSlurm](../assets/ncue-slurm.png)

## الاستخدام من الطرفية أو السكربتات

```sh
ncue top            # أعلى الأوامر استهلاكًا لـ Host وGPU
ncue gpu            # ملخص GPU بأسلوب gpustat
ncue ssh [HOST|H/N] # عقدة بعيدة أو عنقود Slurm أو ProxyJump
ncue json           # لقطة JSON فورية
```

## المزيد

| أريد أن | اقرأ |
|---|---|
| أتحقق من التنزيلات (Linux وWindows) | [الدليل — التثبيت](../guide.md#install) |
| أرى جميع الأوامر والاختصارات | [الدليل — الاختصارات](../guide.md#keyboard-shortcuts) |
| أبنيه من الشيفرة المصدرية | [الدليل — البناء](../guide.md#build-from-source) |
| أحل مشاكل SSH أو المنفذ أو Wayland | [الدليل — استكشاف الأخطاء](../guide.md#troubleshooting) |
| أدعم المشروع | [GitHub Sponsors](https://github.com/sponsors/abysslover) |

100% Rust خالص بصفر حزم خارجية (`std` + واجهات النظام فقط؛ X11 خالص على Linux وWin32 GDI خالص على Windows وخادم HTTP/SSE دون JavaScript).

[MIT](../../LICENSE).
