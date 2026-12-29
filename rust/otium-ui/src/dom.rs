use serde_json::Value;
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, Window};

pub fn window() -> Window {
    web_sys::window().expect("browser window")
}

pub fn document() -> Document {
    window().document().expect("document")
}

pub fn try_el(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}

pub fn el(id: &str) -> Element {
    try_el(id).unwrap_or_else(|| panic!("Missing UI element {id}"))
}

pub fn html(id: &str, value: &str) {
    if let Some(node) = try_el(id) {
        node.set_inner_html(value);
    }
}

pub fn text(id: &str, value: &str) {
    if let Some(node) = try_el(id) {
        node.set_text_content(Some(value));
    }
}

pub fn show(id: &str, visible: bool) {
    if let Some(node) = try_el(id) {
        let _ = node.class_list().toggle_with_force("hidden", !visible);
    }
}

pub fn class(id: &str, name: &str, enabled: bool) {
    if let Some(node) = try_el(id) {
        let _ = node.class_list().toggle_with_force(name, enabled);
    }
}

pub fn is_hidden(id: &str) -> bool {
    try_el(id).is_none_or(|n| n.class_list().contains("hidden"))
}

pub fn is_tv_mode() -> bool {
    document()
        .document_element()
        .and_then(|e| e.get_attribute("data-display"))
        .as_deref()
        == Some("tv")
}

pub fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Sanitizes URLs placed in `href`/`src`/CSS `url(...)`, rejecting dangerous schemes
/// (`javascript:`, `data:`, `vbscript:`) and control characters.
pub fn safe_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || trimmed.starts_with('/') && !trimmed.starts_with("//")
        || trimmed.starts_with("./")
    {
        trimmed.to_owned()
    } else {
        String::new()
    }
}

/// Validates a media reference from query parameters, backups, or cards.
pub fn safe_media_ref(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Some(id) = trimmed.strip_prefix("cinemana:") {
        return !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    }
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
}

pub fn s(value: &Value, key: &str) -> String {
    match &value[key] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn on(id: &str, event: &str, f: impl FnMut(Event) + 'static) {
    if let Some(node) = try_el(id) {
        listen(node.as_ref(), event, f);
    }
}

pub fn listen(target: &EventTarget, event: &str, f: impl FnMut(Event) + 'static) {
    let callback = Closure::wrap(Box::new(f) as Box<dyn FnMut(Event)>);
    let _ = target.add_event_listener_with_callback(event, callback.as_ref().unchecked_ref());
    callback.forget();
}

pub fn focus(id: &str) {
    if let Some(element) = try_el(id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let _ = element.focus();
    }
}

pub fn storage(key: &str) -> Option<String> {
    window()
        .local_storage()
        .ok()
        .flatten()?
        .get_item(key)
        .ok()
        .flatten()
}

pub fn store(key: &str, value: &str) {
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(key, value);
    }
}

/// Measures actual CSS Grid column count from the first row of rendered items.
pub fn real_grid_columns(grid: &Element) -> usize {
    let children = grid.children();
    let len = children.length();
    if len <= 1 {
        return 1;
    }
    let Some(first) = children.item(0) else {
        return 1;
    };
    let first_top = first.get_bounding_client_rect().top();
    let mut cols = 0usize;
    for i in 0..len.min(24) {
        if let Some(item) = children.item(i) {
            if (item.get_bounding_client_rect().top() - first_top).abs() < 12.0 {
                cols += 1;
            } else {
                break;
            }
        }
    }
    cols.max(1)
}
