//! Verified OTA updater for Android & Web release notifications.

use crate::{api, app, dom::*};
use js_sys::Reflect;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn parse_version(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches('v')
        .split('.')
        .map(|n| {
            n.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        })
        .collect()
}

pub fn init_progress_hook() {
    let cb = Closure::wrap(Box::new(move |pct: i32| {
        if let Some(wrap) = try_el("otaProgressWrap") {
            let _ = wrap.class_list().remove_1("hidden");
        }
        if pct < 0 {
            text("otaProgressLabel", "تعذر إكمال تنزيل التحديث");
            return;
        }
        if let Some(bar) = try_el("otaProgressBar") {
            let _ = bar
                .unchecked_into::<web_sys::HtmlElement>()
                .style()
                .set_property("width", &format!("{pct}%"));
        }
        text("otaProgressLabel", &format!("جاري التنزيل والتحقق… {pct}%"));
    }) as Box<dyn FnMut(i32)>);
    let _ = Reflect::set(window().as_ref(), &"zoetUpdateProgress".into(), cb.as_ref());
    cb.forget();
}

fn is_native_android() -> bool {
    Reflect::get(window().as_ref(), &"KrmziBridge".into())
        .ok()
        .is_some_and(|v| !v.is_undefined() && !v.is_null())
}

pub fn check_updates(manual: bool) {
    if !is_native_android() {
        if manual {
            app::notify("نسخة الويب تتحدّث تلقائياً");
        }
        return;
    }
    if manual {
        text("checkUpdateBtnText", "جاري الفحص…");
    }
    spawn_local(async move {
        let result = api::request_json(
            "https://api.github.com/repos/XRTM8/ZOET/releases/latest",
            None,
        )
        .await;
        match result {
            Ok(data) => {
                store("zoet_update_checked", &js_sys::Date::now().to_string());
                let version = s(&data, "tag_name");
                let remote = parse_version(&version);
                let local = parse_version(APP_VERSION);
                if remote.is_empty() || remote <= local {
                    if manual {
                        app::notify("أنت تستخدم آخر إصدار");
                    }
                } else {
                    let asset = data["assets"]
                        .as_array()
                        .and_then(|rows| rows.iter().find(|v| s(v, "name").ends_with(".apk")));
                    let mut shown = false;
                    if let Some(asset) = asset {
                        let url = s(asset, "browser_download_url");
                        let sha = s(asset, "digest");
                        if url.starts_with("https://") {
                            shown = true;
                            app::open_sheet(
                                "تحديث التطبيق",
                                &format!(
                                    "<p>{}</p><p class=\"changelog-container\">{}</p>\
                                    <div id=\"otaProgressWrap\" class=\"ota-progress-wrap hidden\">\
                                      <div class=\"ota-progress-track\"><div id=\"otaProgressBar\" class=\"ota-progress-bar\"></div></div>\
                                      <small id=\"otaProgressLabel\"></small>\
                                    </div>\
                                    <button class=\"load-more-btn\" data-action=\"download\" data-url=\"{}\" data-sha=\"{}\">تنزيل وتثبيت التحديث الآن</button>",
                                    esc(&version),
                                    esc(&s(&data, "body")),
                                    esc(&url),
                                    esc(&sha)
                                ),
                            );
                        }
                    }
                    if !shown && manual {
                        app::notify("يتوفر إصدار جديد ولكن ملف التحديث غير متاح بعد");
                    }
                }
            }
            _ => {
                if manual {
                    app::notify("تعذّر فحص التحديث الآن");
                }
            }
        }
        if manual {
            text("checkUpdateBtnText", "بحث عن تحديث");
        }
    });
}

pub fn check_updates_manual() {
    check_updates(true);
}

pub fn check_updates_auto() {
    if !is_native_android() {
        return;
    }
    let last = storage("zoet_update_checked")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let now = js_sys::Date::now();
    if now - last < 3_600_000.0 {
        return;
    }
    check_updates(false);
}

pub fn trigger_download(url: &str, sha256: &str) {
    let trusted = url.starts_with("https://github.com/XRTM8/ZOET/releases/")
        || url.starts_with("https://objects.githubusercontent.com/");
    if !trusted {
        app::notify("رابط التحديث غير آمن");
        return;
    }
    let native = app::native_call(
        "downloadAndInstall",
        &[JsValue::from_str(url), JsValue::from_str(sha256)],
    );
    if native.is_undefined() {
        let fallback = app::native_call("openDownloadUrl", &[JsValue::from_str(url)]);
        if fallback.is_undefined() {
            let _ = window().open_with_url_and_target_and_features(
                url,
                "_blank",
                "noopener,noreferrer",
            );
        }
    }
}
