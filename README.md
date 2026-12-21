# ZOET Web

نسخة الويب السريعة والمستقلة من منصة **ZOET**، مبنية بـ **Rust WebAssembly** (`rust/otium-ui`) مع تصميم OLED أسود مطابق لـ **ZOETX** ودعم كامل للهاتف والكمبيوتر والتثبيت كتطبيق **PWA**.

## الروابط الرسمية
- **تطبيق الويب:** https://is.gd/zoetv (`https://xrtm8.github.io/ZOET-Web/`)
- **صفحة التحميل الذكية (هاتف / تلفاز / آيفون / كمبيوتر):** https://is.gd/zoetvd (`https://xrtm8.github.io/ZOET-Web/dl/`)

## مشاريع ZOET
- **ZOET-Web** (هذا المستودع): نسخة المتصفح والـ PWA (Rust/WASM).
- **[ZOETX](https://github.com/XRTM8/ZOETX):** تطبيق الهاتف والتابلت الأصلي (Kotlin + Compose + ExoPlayer + `otium-core`).
- **[ZOET](https://github.com/XRTM8/ZOET):** تطبيق التلفاز الأصلي Android TV-First (Kotlin + Compose + ExoPlayer + `otium-core`).

## البناء المحلي
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-web-ui.ps1
cargo test --manifest-path rust/otium-ui/Cargo.toml --locked
cargo clippy --manifest-path rust/otium-ui/Cargo.toml --target wasm32-unknown-unknown --locked -- -D warnings
```

## النشر
يتم نشر الملفات الثابتة تلقائياً إلى **GitHub Pages** عبر [`.github/workflows/deploy.yml`](.github/workflows/deploy.yml) عند الدفع إلى فرع `main`.
