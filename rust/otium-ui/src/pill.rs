//! GPU-composited sliding capsule indicator for navigation bars, segmented tabs,
//! filters, season strips, and player option chip groups.
//!
//! Batches all DOM reads before writes in a single `requestAnimationFrame` pass to
//! avoid layout thrash. Uses `ResizeObserver` via `js_sys::Reflect` when available,
//! with `window.resize`, `orientationchange`, `scroll`, and `document.fonts.ready`
//! fallbacks.

use crate::dom::*;
use js_sys::{Array, Function, Reflect};
use std::cell::{Cell, RefCell};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Element, HtmlElement};

type RafCallback = Closure<dyn FnMut()>;
type RoCallback = Closure<dyn FnMut(JsValue)>;

thread_local! {
    static RAF_SCHEDULED: Cell<bool> = const { Cell::new(false) };
    static INITIALIZED: Cell<bool> = const { Cell::new(false) };
    static RESIZE_OBSERVER: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static RAF_CALLBACK: RefCell<Option<RafCallback>> = const { RefCell::new(None) };
    static RO_CALLBACK: RefCell<Option<RoCallback>> = const { RefCell::new(None) };
}

fn prefers_reduced_motion() -> bool {
    window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches())
}

/// Ensures every `.pill-group` has a single leading `.pill-indicator` span.
fn ensure_indicator(group: &Element) -> Option<HtmlElement> {
    if let Ok(Some(existing)) = group.query_selector(":scope > .pill-indicator") {
        return existing.dyn_into::<HtmlElement>().ok();
    }
    let indicator = document().create_element("span").ok()?;
    let _ = indicator.set_attribute("class", "pill-indicator");
    let _ = indicator.set_attribute("aria-hidden", "true");
    let first = group.first_child();
    let _ = group.insert_before(&indicator, first.as_ref());
    indicator.dyn_into::<HtmlElement>().ok()
}

fn active_button(group: &Element) -> Option<Element> {
    group
        .query_selector(":scope > .active:not(.hidden)")
        .ok()
        .flatten()
        .or_else(|| {
            group
                .query_selector(":scope > [aria-selected='true']:not(.hidden)")
                .ok()
                .flatten()
        })
        .or_else(|| {
            group
                .query_selector(":scope > [aria-current='page']:not(.hidden)")
                .ok()
                .flatten()
        })
}

struct PillMeasurement {
    group: HtmlElement,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    was_ready: bool,
}

fn observe_group(group: &Element) {
    RESIZE_OBSERVER.with(|slot| {
        if let Some(observer) = slot.borrow().as_ref() {
            if let Ok(observe) = Reflect::get(observer, &"observe".into()) {
                if let Ok(func) = observe.dyn_into::<Function>() {
                    let args = Array::of1(group.as_ref());
                    let _ = func.apply(observer, &args);
                }
            }
        }
    });
}

fn measure_and_apply_all() {
    let Ok(list) = document().query_selector_all(".pill-group") else {
        return;
    };
    let mut ready_measurements = Vec::new();
    let mut hidden_groups = Vec::new();

    // Pass 1: Ensure indicator exists & batch ALL DOM reads before any style write.
    for i in 0..list.length() {
        let Some(node) = list.item(i).and_then(|n| n.dyn_into::<HtmlElement>().ok()) else {
            continue;
        };
        if node.closest(".hidden").ok().flatten().is_some() {
            hidden_groups.push(node);
            continue;
        }
        let gr = node.get_bounding_client_rect();
        if gr.width() <= 0.0 || gr.height() <= 0.0 {
            hidden_groups.push(node);
            continue;
        }
        let Some(active) = active_button(node.as_ref()) else {
            hidden_groups.push(node);
            continue;
        };
        let ar = active.get_bounding_client_rect();
        if ar.width() <= 0.0 || ar.height() <= 0.0 {
            hidden_groups.push(node);
            continue;
        }
        let x = (ar.left() - gr.left()) + node.scroll_left() as f64 - node.client_left() as f64;
        let y = (ar.top() - gr.top()) + node.scroll_top() as f64 - node.client_top() as f64;
        let was_ready = node.get_attribute("data-pill-ready").as_deref() == Some("1");
        ready_measurements.push(PillMeasurement {
            group: node,
            x,
            y,
            w: ar.width(),
            h: ar.height(),
            was_ready,
        });
    }

    let reduced = prefers_reduced_motion();
    let mut newly_ready = Vec::new();

    // Pass 2: Batch ALL DOM writes.
    for group in hidden_groups {
        if group.has_attribute("data-pill-ready") {
            let _ = group.remove_attribute("data-pill-ready");
        }
    }

    for m in ready_measurements {
        let _ = ensure_indicator(m.group.as_ref());
        let style = m.group.style();
        if !m.was_ready || reduced {
            let _ = m.group.set_attribute("data-pill-instant", "1");
        }
        let _ = style.set_property("--pill-x", &format!("{:.2}px", m.x));
        let _ = style.set_property("--pill-y", &format!("{:.2}px", m.y));
        let _ = style.set_property("--pill-w", &format!("{:.2}px", m.w));
        let _ = style.set_property("--pill-h", &format!("{:.2}px", m.h));
        let _ = m.group.set_attribute("data-pill-ready", "1");
        observe_group(m.group.as_ref());
        if !m.was_ready && !reduced {
            newly_ready.push(m.group);
        }
    }

    // Re-enable smooth spring transition on the next frame for newly shown groups
    // so they appear cleanly on the active item instead of sliding in from (0, 0).
    if !newly_ready.is_empty() {
        let groups = newly_ready;
        let cb = Closure::once(move || {
            for group in groups {
                let _ = group.remove_attribute("data-pill-instant");
            }
        });
        let js_fn = cb.into_js_value();
        let _ = window().request_animation_frame(js_fn.unchecked_ref());
    }
}

/// Coalesces multiple state updates in a single tick into one rAF measurement pass.
pub fn schedule_sync() {
    if RAF_SCHEDULED.with(|flag| flag.replace(true)) {
        return;
    }
    RAF_CALLBACK.with(|slot| {
        if slot.borrow().is_none() {
            let cb = Closure::wrap(Box::new(|| {
                RAF_SCHEDULED.with(|flag| flag.set(false));
                measure_and_apply_all();
            }) as Box<dyn FnMut()>);
            *slot.borrow_mut() = Some(cb);
        }
        if let Some(cb) = slot.borrow().as_ref() {
            if window().request_animation_frame(cb.as_ref().unchecked_ref()).is_err() {
                RAF_SCHEDULED.with(|flag| flag.set(false));
                measure_and_apply_all();
            }
        }
    });
}

/// Synchronizes pill groups immediately after dynamic content changes.
pub fn sync_now() {
    schedule_sync();
}

/// Wires global ResizeObserver, resize/orientationchange, scroll, and font-ready sync.
pub fn init() {
    if INITIALIZED.with(|flag| flag.replace(true)) {
        schedule_sync();
        return;
    }
    if let Ok(ctor) = Reflect::get(window().as_ref(), &"ResizeObserver".into()) {
        if let Ok(ctor_fn) = ctor.dyn_into::<Function>() {
            let cb = Closure::wrap(Box::new(|_entries: JsValue| {
                schedule_sync();
            }) as Box<dyn FnMut(JsValue)>);
            let args = Array::of1(cb.as_ref());
            if let Ok(observer) = Reflect::construct(&ctor_fn, &args) {
                RESIZE_OBSERVER.with(|slot| *slot.borrow_mut() = Some(observer));
                RO_CALLBACK.with(|slot| *slot.borrow_mut() = Some(cb));
            }
        }
    }
    listen(window().as_ref(), "resize", |_| schedule_sync());
    listen(window().as_ref(), "orientationchange", |_| schedule_sync());
    if let Ok(fonts) = Reflect::get(document().as_ref(), &"fonts".into()) {
        if let Ok(ready) = Reflect::get(&fonts, &"ready".into()) {
            if let Ok(promise) = ready.dyn_into::<js_sys::Promise>() {
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
                    schedule_sync();
                });
            }
        }
    }
    schedule_sync();
}
