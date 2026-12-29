//! Dedicated TV D-pad spatial and grid navigation using real rendered grid geometry.

use crate::{dom::*, player, state::STATE};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent};

pub fn tv_scroll_into_view(target: &HtmlElement) {
    let Ok(Some(scroller)) =
        target.closest("#seriesEpisodeList, .sheet-content, #searchScrollArea, #contentCanvas")
    else {
        return;
    };
    let tr = target.get_bounding_client_rect();
    let sr = scroller.get_bounding_client_rect();
    let pad = 64.0;
    let cur = scroller.scroll_top() as f64;
    if tr.top() < sr.top() + pad {
        scroller.set_scroll_top((cur - (sr.top() + pad - tr.top())).max(0.) as i32);
    } else if tr.bottom() > sr.bottom() - pad {
        scroller.set_scroll_top((cur + (tr.bottom() - (sr.bottom() - pad))).max(0.) as i32);
    }
}

pub fn remember_focus_for(view: &str, id: &str) {
    if !id.is_empty() {
        STATE.with(|s| {
            s.borrow_mut()
                .focus_memory
                .insert(view.to_owned(), id.to_owned());
        });
    }
}

pub fn restore_view_focus(view: &str) {
    if !is_tv_mode() {
        return;
    }
    let remembered = STATE.with(|s| s.borrow().focus_memory.get(view).cloned());
    if let Some(id) = remembered {
        if let Some(el) = try_el(&id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
            if el.offset_height() > 0 {
                let _ = el.focus();
                tv_scroll_into_view(&el);
                return;
            }
        }
    }
    if let Some(first) = document()
        .query_selector(".media-grid:not(.hidden) .series-tile")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        let _ = first.focus();
        tv_scroll_into_view(&first);
    }
}

fn grid_navigate(grid: &Element, current: &Element, key: &str) -> bool {
    let children = grid.children();
    let len = children.length() as usize;
    if len == 0 {
        return false;
    }
    let idx = current
        .get_attribute("data-index")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_else(|| {
            let mut c = 0;
            let mut p = current.previous_element_sibling();
            while let Some(prev) = p {
                c += 1;
                p = prev.previous_element_sibling();
            }
            c
        });
    if idx >= len {
        return false;
    }
    let cols = real_grid_columns(grid).max(1);
    let is_rtl = document()
        .document_element()
        .and_then(|e| e.get_attribute("dir"))
        .as_deref()
        != Some("ltr");
    let is_tv = is_tv_mode();
    let target_idx: Option<usize> = match key {
        "ArrowLeft" | "ArrowRight" => {
            let step_next = if is_rtl {
                key == "ArrowLeft"
            } else {
                key == "ArrowRight"
            };
            if step_next {
                if idx + 1 < len && !(idx + 1).is_multiple_of(cols) {
                    Some(idx + 1)
                } else {
                    return true;
                }
            } else if !idx.is_multiple_of(cols) {
                Some(idx - 1)
            } else if is_tv && grid.id() == "seriesEpisodeList" {
                if let Some(resume_btn) = document()
                    .query_selector(".series-resume-btn")
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = resume_btn.focus();
                    return true;
                }
                return true;
            } else {
                return true;
            }
        }
        "ArrowDown" => {
            if idx + cols < len {
                Some(idx + cols)
            } else if idx / cols < (len - 1) / cols {
                Some(len - 1)
            } else {
                None
            }
        }
        "ArrowUp" => {
            if idx >= cols {
                Some(idx - cols)
            } else if is_tv && grid.id() == "seriesEpisodeList" {
                if let Some(tab) = document()
                    .query_selector(".season-tab.active, .season-tab")
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = tab.focus();
                    return true;
                }
                None
            } else if is_tv {
                if let Some(filter_target) = document()
                    .query_selector("#catalogFilterBar:not(.hidden) .filter-pill.active, #catalogFilterBar:not(.hidden) .filter-pill, #catalogFilterBar:not(.hidden) .filter-select")
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = filter_target.focus();
                    if let Ok(Some(canvas)) = grid.closest("#contentCanvas") {
                        canvas.set_scroll_top(0);
                    }
                    return true;
                }
                let top_btn = if try_el("tabMovies").is_some_and(|e| e.class_list().contains("active")) {
                    "tabMovies"
                } else if try_el("tabSeries").is_some_and(|e| e.class_list().contains("active")) {
                    "tabSeries"
                } else {
                    "tvSearchBtn"
                };
                focus(top_btn);
                if let Ok(Some(canvas)) = grid.closest("#contentCanvas") {
                    canvas.set_scroll_top(0);
                }
                return true;
            } else {
                None
            }
        }
        _ => None,
    };
    let Some(next_i) = target_idx else {
        return false;
    };
    if let Some(next_el) = children
        .item(next_i as u32)
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        let _ = next_el.focus();
        if next_i < cols && grid.id() == "seriesGrid" {
            if let Ok(Some(canvas)) = grid.closest("#contentCanvas") {
                canvas.set_scroll_top(0);
                return true;
            }
        }
        tv_scroll_into_view(&next_el);
        return true;
    }
    false
}

fn list_navigate(current: &Element, key: &str) -> bool {
    if is_tv_mode() {
        let is_rtl = document()
            .document_element()
            .and_then(|e| e.get_attribute("dir"))
            .as_deref()
            != Some("ltr");
        let toward_meta = if is_rtl { "ArrowRight" } else { "ArrowLeft" };
        if key == toward_meta {
            if let Some(resume_btn) = document()
                .query_selector(".series-resume-btn")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                let _ = resume_btn.focus();
                return true;
            }
        }
        if key == "ArrowUp" && current.previous_element_sibling().is_none() {
            if let Some(season_tab) = document()
                .query_selector(".season-tab.active, .season-tab")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                let _ = season_tab.focus();
                return true;
            }
        }
    }
    let sibling = match key {
        "ArrowDown" => current.next_element_sibling(),
        "ArrowUp" => current.previous_element_sibling(),
        _ => return false,
    };
    if let Some(next_el) = sibling.and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let _ = next_el.focus();
        tv_scroll_into_view(&next_el);
        return true;
    }
    key == "ArrowDown"
}

fn is_grid_edge_tile(node: &Element) -> bool {
    if !node.class_list().contains("series-tile") {
        return true;
    }
    let mut from_start = 0;
    let mut cur = node.previous_element_sibling();
    while from_start < 16 {
        let Some(p) = cur else {
            return true;
        };
        from_start += 1;
        cur = p.previous_element_sibling();
    }
    let mut from_end = 0;
    let mut cur_n = node.next_element_sibling();
    while from_end < 16 {
        let Some(n) = cur_n else {
            return true;
        };
        from_end += 1;
        cur_n = n.next_element_sibling();
    }
    false
}

pub fn remote_focus(event: &KeyboardEvent) {
    if player::is_open() && is_hidden("sheetBackdrop") {
        return;
    }
    event.prevent_default();
    remote_focus_key(&event.key());
}

pub fn remote_focus_key(key: &str) {
    let is_tv = is_tv_mode();
    let Some(root) = (if !is_hidden("sheetBackdrop") {
        try_el("sheetBackdrop")
    } else if !is_hidden("searchOverlay") {
        try_el("searchOverlay")
    } else {
        try_el("appFrame")
    }) else {
        return;
    };

    let current = document().active_element();
    let current = match current {
        Some(ref elem) if elem.tag_name() != "BODY" && elem.tag_name() != "HTML" => Some(elem),
        _ => None,
    };
    if let Some(curr) = current {
        if is_tv && key == "ArrowDown" {
            let in_top = curr.closest(".top-nav").ok().flatten().is_some()
                || matches!(
                    curr.id().as_str(),
                    "tabSeries"
                        | "tabMovies"
                        | "tvLibraryBtn"
                        | "tvSearchBtn"
                        | "tvSettingsBtn"
                );
            if in_top
                && try_el("seriesSection").is_some_and(|s| !s.class_list().contains("hidden"))
            {
                if let Some(filter_target) = document()
                    .query_selector("#catalogFilterBar:not(.hidden) .filter-pill.active, #catalogFilterBar:not(.hidden) .filter-pill")
                    .ok()
                    .flatten()
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = filter_target.focus();
                    return;
                }
                if let Some(first_card) = try_el("seriesGrid")
                    .and_then(|g| g.first_element_child())
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = first_card.focus();
                    tv_scroll_into_view(&first_card);
                    return;
                }
            }
            if curr.closest("#catalogFilterBar").ok().flatten().is_some() {
                if let Some(first_card) = try_el("seriesGrid")
                    .and_then(|g| g.first_element_child())
                    .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                {
                    let _ = first_card.focus();
                    tv_scroll_into_view(&first_card);
                    return;
                }
            }
        }
        if is_tv && key == "ArrowUp" && curr.closest("#catalogFilterBar").ok().flatten().is_some() {
            let top_btn = if try_el("tabMovies").is_some_and(|e| e.class_list().contains("active")) {
                "tabMovies"
            } else {
                "tabSeries"
            };
            focus(top_btn);
            return;
        }
        let is_rtl = document()
            .document_element()
            .and_then(|e| e.get_attribute("dir"))
            .as_deref()
            != Some("ltr");
        let toward_episodes = if is_rtl { "ArrowLeft" } else { "ArrowRight" };
        if is_tv && curr.class_list().contains("series-resume-btn") && key == toward_episodes {
            if let Some(first_ep) = document()
                .query_selector(".sheet-episode-grid .episode-card")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                let _ = first_ep.focus();
                tv_scroll_into_view(&first_ep);
                return;
            }
        }
        if is_tv && curr.class_list().contains("season-tab") && key == "ArrowDown" {
            if let Some(first_ep) = document()
                .query_selector(".sheet-episode-grid .episode-card")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                let _ = first_ep.focus();
                tv_scroll_into_view(&first_ep);
                return;
            }
        }
        if let Ok(Some(grid)) = curr.closest(".media-grid") {
            if grid_navigate(&grid, curr, key) {
                return;
            }
        }
        if curr.class_list().contains("episode-card") && list_navigate(curr, key) {
            return;
        }
    }
    let Ok(nodes) = root
        .query_selector_all("button,input,select,textarea,a[href],[tabindex]:not([tabindex='-1'])")
    else {
        return;
    };
    let nodes = (0..nodes.length())
        .filter_map(|i| nodes.item(i)?.dyn_into::<HtmlElement>().ok())
        .filter(|n| {
            is_grid_edge_tile(n.as_ref())
                && n.offset_height() > 0
                && !n.has_attribute("disabled")
                && n.closest(".hidden").ok().flatten().is_none()
                && !(is_tv && n.id() == "sheetEpisodeSearch")
        })
        .collect::<Vec<_>>();
    let Some(current) = current else {
        if let Some(first) = nodes.first() {
            let _ = first.focus();
            tv_scroll_into_view(first);
        }
        return;
    };
    let rect = current.get_bounding_client_rect();
    let horizontal = key == "ArrowLeft" || key == "ArrowRight";
    let sign = if key == "ArrowLeft" || key == "ArrowUp" {
        -1.
    } else {
        1.
    };
    let mut ranked = nodes
        .iter()
        .filter(|node| node.unchecked_ref::<Element>() != current)
        .filter_map(|node| {
            let r = node.get_bounding_client_rect();
            let dx = r.x() + r.width() / 2. - rect.x() - rect.width() / 2.;
            let dy = r.y() + r.height() / 2. - rect.y() - rect.height() / 2.;
            let p = if horizontal { dx } else { dy } * sign;
            let side = if horizontal { dy.abs() } else { dx.abs() };
            if p > 1.5 {
                Some((p + side * 1.5, node))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, next)) = ranked.first() {
        let _ = next.focus();
        tv_scroll_into_view(next);
    }
}
