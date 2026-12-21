# VoidForge — شروع سریع

**نسخه:** `2.1.0` · **مخزن نمونه:** `~/void-packages` · **مخزن برنامه:** `~/voidforge`

این صفحه کوتاه‌ترین مسیر برای رسیدن از صفر به اولین Build است. برای توضیح کامل هر صفحه و همهٔ دستورها، داخل برنامه `F1` (یا `?`) را بزنید؛ راهنمای بلند فارسی هم در [`READMEFA.md`](../READMEFA.md) است.

---

## ۱. پیش‌نیازها

```sh
sudo xbps-install -S rust cargo git curl tar bash patch ninja xbps xbps-src
```

یک درخت از مخزن رسمی Void هم لازم دارید:

```sh
git clone https://github.com/void-linux/void-packages.git ~/void-packages
```

> VoidForge را با کاربر عادی اجرا کنید؛ هرگز با `sudo`.

## ۲. ساخت و به‌روز نگه‌داشتن برنامه

```sh
cd ~/voidforge
cargo build --release

mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/voidforge" ~/.local/bin/voidforge
```

`~/.local/bin` باید در `PATH` جلوتر از `/usr/local/bin` باشد (در Void به‌صورت پیش‌فرض همین‌طور است). بررسی کنید:

```sh
voidforge --version   # VoidForge 2.1.0
voidforge --help
```

بعد از هر `git pull` کافی است دوباره `cargo build --release` بزنید؛ همان فرمان `voidforge` نسخهٔ تازه را اجرا می‌کند.

## ۳. اولین اجرا

```sh
voidforge
```

1. با کلید `2` به صفحهٔ **Workspaces** بروید.
2. مخزن بسته‌ها را ثبت کنید:

   ```text
   :workspace add ~/void-packages
   ```

   یا اگر می‌خواهید VoidForge خودش Clone کند:

   ```text
   :workspace clone https://github.com/void-linux/void-packages.git
   ```

3. با `1` به **Dashboard** برگردید و بخش‌های `HOST` و `TOOLS` را ببینید. اگر ابزاری قرمز است، نصبش کنید و `r` بزنید.

## ۴. انتخاب و ساخت یک بسته

1. `3` → **Packages**؛ با `/` فیلتر کنید و بسته را انتخاب کنید.
2. `4` → **Template**؛ با `e` ویرایش، با `E` ویرایشگر داخلی، با `l` اجرای `xlint` و با `v` اعتبارسنجی کنید.
3. برای به‌روزرسانی هدایت‌شده، `U` را بزنید: نسخهٔ جدید را انتخاب/تایپ کنید، پیش‌نمایش را ببینید و با `Enter` اعمال کنید؛ `c` کامیت و `u` بازگردانی پشتیبان است.
4. `7` → **Build Center**؛ مرحلهٔ پیش‌فرض `pkg` است. `Enter` یا `b` را بزنید.
5. خروجی به‌صورت زنده نمایش داده می‌شود؛ `x` ساخت در حال اجرا را لغو می‌کند.

اگر Build شکست خورد، VoidForge خودکار **Diagnostics** (`8`) را با شواهد خطوط Log باز می‌کند. دستور `:diagnose last` همان تحلیل را دوباره اجرا می‌کند و `:build logs 0` آخرین Log را بارگذاری می‌کند.

## ۵. کلیدهای ضروری

| کلید | کار |
| --- | --- |
| `1`..`9`, `0` | جابه‌جایی مستقیم بین ده صفحه |
| `Tab` / `Shift+Tab` | تغییر پنل فعال |
| `↑` `↓` یا `j` `k` | حرکت / اسکرول |
| `Enter` | فعال‌سازی انتخاب یا اجرای مرحلهٔ Build |
| `e` / `E` / `v` / `l` | ویرایش بیرونی / ویرایشگر داخلی / اعتبارسنجی / `xlint` |
| `U` | جادوگر به‌روزرسانی بسته |
| `b` / `x` | ساخت بسته / لغو ساخت |
| `u` | بررسی نسخهٔ جدید بالادست |
| `Ctrl+K` | پالت فرمان |
| `F1` یا `?` | راهنمای کامل داخل برنامه |
| `:` | خط فرمان |
| `q` | خروج |

## ۶. دستورهای پرکاربرد

```text
:workspace add ~/void-packages     ثبت مخزن
:workspace use <name>              تغییر Workspace فعال
:view packages                     رفتن به یک صفحه
:build pkg <package>               ساخت بسته
:build logs 0                      آخرین Log ساخت
:deps cycles                       بررسی وابستگی‌های حلقه‌ای
:patch from-git fix.patch          ساخت Patch از تغییرات Git
:update wizard <package>           جادوگر به‌روزرسانی بسته
:template studio <package>         ویرایشگر داخلی Template
:lint [staged] <package>           اجرای xlint با شمارهٔ خط
:flags -Q -f                       پرچم‌های ماندگار xbps-src
:xbps inspect <package>            بازرسی آرشیو .xbps ساخته‌شده
:xbps install-test <package>       نصب آزمایشی در Sandbox
:source verify                     بررسی Checksum فایل‌های منبع
:release list                      فهرست بسته‌های ساخته‌شده
:git status                        وضعیت Git
:theme                             تغییر تم
:confirm off                       خاموش کردن تأییدهای خطرناک
:help                              راهنمای کامل
```

## ۷. اگر مشکلی پیش آمد

- **«نیاز به ترمینال واقعی دارد»** — برنامه را داخل یک ترمینال تعاملی اجرا کنید، نه از داخل Script یا Pipe.
- **Workspace پیدا نمی‌شود** — مسیر باید به ریشهٔ درختی اشاره کند که `xbps-src` و پوشهٔ `srcpkgs` دارد.
- **Build اجازه ندارد** — برنامه و `xbps-src` را با کاربر عادی اجرا کنید؛ فایل‌های Root را با `sudo chown -R "$USER" ~/void-packages` اصلاح کنید.
- **نسخهٔ قدیمی اجرا می‌شود** — مطمئن شوید `readlink -f "$(command -v voidforge)"` به `~/voidforge/target/release/voidforge` اشاره می‌کند و دوباره `cargo build --release` بزنید.
- **راهنمای کامل** — `F1`؛ همهٔ صفحه‌ها، کلیدها، دستورها و گردش‌کارها همان‌جا آمده است.
