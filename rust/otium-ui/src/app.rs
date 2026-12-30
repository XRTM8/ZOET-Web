use crate::{
    api, catalogue,
    dom::*,
    icons, pill, player, search,
    state::{
        apply_catalog_filters, clear_recent_searches, episode_progress_pct, read_records,
        save_recent_search, upsert_history, Listing, Page, State, STATE,
    },
    tv_nav, updater,
};
use gloo_timers::callback::Timeout;
use js_sys::Reflect;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{AbortController, Element, Event, HtmlElement, HtmlInputElement, KeyboardEvent};

thread_local! {
    static NOTIFY_TIMER: std::cell::RefCell<Option<Timeout>> = const { std::cell::RefCell::new(None) };
}

pub fn notify(message: &str) {
    text("appToast", message);
    show("appToast", true);
    let timer = Timeout::new(3500, || show("appToast", false));
    NOTIFY_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(timer);
    });
}

pub fn remote_focus_key(key: &str) {
    tv_nav::remote_focus_key(key);
}

pub fn open_sheet(title: &str, markup: &str) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if is_hidden("sheetBackdrop") {
            s.sheet_origin = document().active_element().and_then(|e| e.dyn_into().ok());
        }
    });
    text("sheetTitle", title);
    html("sheetBody", markup);
    show("sheetBackdrop", true);
    if is_tv_mode() {
        if let Some(btn) = try_el("sheetBody")
            .and_then(|b| {
                b.query_selector(".series-resume-btn, .sheet-row, .season-tab.active, .episode-card")
                    .ok()
                    .flatten()
            })
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = btn.focus();
            return;
        }
        return;
    }
    focus("closeSheetBtn");
}

pub fn restore_focus() {
    let took = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(origin) = s.sheet_origin.take() {
            let _ = origin.focus();
            tv_nav::tv_scroll_into_view(&origin);
            return true;
        }
        false
    });
    if !took {
        let view = current_view();
        tv_nav::restore_view_focus(&view);
    }
}

pub fn close_sheet() {
    player::sheet_closed();
    let origin = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.sheet_generation += 1;
        if let Some(abort) = s.sheet_abort.take() {
            abort.abort();
        }
        show("sheetBackdrop", false);
        s.sheet_origin.take()
    });
    if let Some(origin) = origin.filter(|el| el.is_connected()) {
        let _ = origin.focus();
        tv_nav::tv_scroll_into_view(&origin);
    } else {
        let view = current_view();
        tv_nav::restore_view_focus(&view);
    }
}

pub fn known_series() -> Vec<Value> {
    STATE.with(|state| {
        let state = state.borrow();
        let mut items = state.series.clone();
        items.extend(
            list_items(&state.search)
                .into_iter()
                .filter(|item| s(item, "type") == "series"),
        );
        catalogue::merge(&items, "cinemana")
    })
}

pub fn episode_context(url: &str) -> Value {
    STATE.with(|state| {
        let s = state.borrow();
        let cards = list_items(&s.search)
            .into_iter()
            .chain(list_items(&s.main))
            .collect::<Vec<_>>();
        let known = s.context["episodes"]
            .as_array()
            .and_then(|rows| rows.iter().find(|v| self::s(v, "url") == url))
            .cloned()
            .or_else(|| {
                s.history
                    .iter()
                    .chain(&s.favorites)
                    .chain(&cards)
                    .find(|v| self::s(v, "url") == url)
                    .cloned()
            })
            .unwrap_or(json!({"url": url}));
        let mut item = known;
        if s.context["episodes"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|v| self::s(v, "url") == url))
        {
            item["seriesUrl"] = s.context["url"].clone();
            item["seriesTitle"] = s.context["title"].clone();
            let artwork = ["poster", "thumbnail", "artwork"]
                .iter()
                .map(|key| self::s(&s.context, key))
                .find(|value| !value.is_empty());
            if let Some(artwork) = artwork {
                item["thumbnail"] = json!(artwork);
            }
            item["offers"] = s.context["offers"].clone();
        }
        for record in &s.history {
            if self::s(record, "url") == url {
                for key in ["currentTime", "duration", "timestamp"] {
                    if !record[key].is_null() {
                        item[key] = record[key].clone();
                    }
                }
                break;
            }
            if !self::s(&item, "seriesUrl").is_empty()
                && self::s(record, "seriesUrl") == self::s(&item, "seriesUrl")
            {
                let ep_progress = &record["watchedEpisodes"][url];
                if ep_progress.is_object() {
                    for key in ["currentTime", "duration"] {
                        if !ep_progress[key].is_null() {
                            item[key] = ep_progress[key].clone();
                        }
                    }
                }
            }
        }
        item
    })
}

pub fn save_player_history(item: &Value, time: f64, duration: f64) {
    upsert_history(item, time, duration);
    render_continue_strip();
}

fn format_clock(seconds: f64) -> String {
    let total = seconds.max(0.) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn render_continue_strip() {
    let Some(container) = try_el("continueStrip") else {
        return;
    };
    let (visible, html_markup) = STATE.with(|state| {
        let state = state.borrow();
        if (state.view != "series" && state.view != "movies") || state.history.is_empty() {
            return (false, String::new());
        }
        let item = if state.view == "movies" {
            state
                .history
                .iter()
                .find(|h| s(h, "mediaType") == "movie" || s(h, "type") == "movie")
        } else {
            state.history.first()
        };
        let Some(item) = item else {
            return (false, String::new());
        };
        let url = s(item, "url");
        if url.is_empty() || !safe_media_ref(&url) {
            return (false, String::new());
        }
        let raw_title = s(item, "title");
        let series_title = s(item, "seriesTitle");
        let ep_num = s(item, "episodeNum");
        let is_movie = s(item, "mediaType") == "movie" || s(item, "type") == "movie";
        let display_title = if !series_title.is_empty() && !is_movie {
            catalogue::clean_series_title(&series_title)
        } else {
            catalogue::clean_series_title(&raw_title)
        };
        let label_line = if !is_movie && !ep_num.is_empty() {
            format!("المتابعة · ح {}", esc(&ep_num))
        } else {
            "المتابعة".to_owned()
        };
        let t = item["currentTime"].as_f64().unwrap_or(0.);
        let d = item["duration"].as_f64().unwrap_or(0.);
        let pct = if d > 10. {
            ((t / d) * 100.).clamp(2., 100.) as u32
        } else {
            0
        };
        let remaining_line = if d > 10. && t >= 0. {
            let rem_min = ((d - t).max(0.) / 60.).ceil() as u64;
            if rem_min >= 60 {
                let h = rem_min / 60;
                let m = rem_min % 60;
                format!("<span class=\"continue-rem\">متبقي {h} س {m} د</span>")
            } else {
                format!("<span class=\"continue-rem\">متبقي {rem_min} د</span>")
            }
        } else if t >= 10. {
            format!("<span class=\"continue-rem\">{}</span>", format_clock(t))
        } else {
            String::new()
        };
        let time_label = if t >= 10. {
            format!("<span class=\"continue-time\">{}</span>", format_clock(t))
        } else {
            String::new()
        };
        let poster = ["artwork", "poster", "thumbnail", "imgObjUrl"]
            .iter()
            .map(|k| safe_url(&s(item, k)))
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        let bg_img = if !poster.is_empty() {
            format!(
                "<img class=\"continue-bg\" src=\"{}\" alt=\"\" loading=\"lazy\" decoding=\"async\" referrerpolicy=\"no-referrer\">",
                esc(&poster)
            )
        } else {
            String::new()
        };
        let bar = if pct > 0 {
            format!(
                "<span class=\"continue-progress\"><span style=\"transform:scaleX({:.3})\"></span></span>",
                (pct as f64) / 100.0
            )
        } else {
            String::new()
        };
        let series_url = s(item, "seriesUrl");
        let is_series_continue = !series_url.is_empty()
            && !is_movie
            && safe_media_ref(&series_url);
        let origin_attrs = if is_series_continue {
            format!(" data-origin=\"continue\" data-series-url=\"{}\"", esc(&series_url))
        } else {
            String::new()
        };
        let markup = format!(
            "<button type=\"button\" class=\"continue-pill\" data-action=\"episode\" data-url=\"{}\"{origin_attrs}>\
                {bg_img}\
                <span class=\"continue-play\">{}</span>\
                <span class=\"continue-copy\"><strong>{label_line}</strong><small>{}</small>{remaining_line}</span>\
                {time_label}{bar}\
            </button>",
            esc(&url),
            icons::PLAY,
            esc(&display_title),
        );
        (true, markup)
    });
    let _ = container.class_list().toggle_with_force("hidden", !visible);
    container.set_inner_html(&html_markup);
}

pub fn is_favorite(item: &Value) -> bool {
    STATE.with(|state| {
        state
            .borrow()
            .favorites
            .iter()
            .any(|v| s(v, "url") == s(item, "url"))
    })
}

pub fn toggle_favorite(item: &Value) {
    let exists = is_favorite(item);
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let url = s(item, "url");
        state.favorites.retain(|v| s(v, "url") != url);
        if !exists {
            state
                .favorites
                .insert(0, crate::state::stored_item(item));
        }
        store(
            "krmzi_favs",
            &serde_json::to_string(&state.favorites).unwrap_or_default(),
        );
    });
    notify(if exists {
        "أُزيل من المفضلة"
    } else {
        "أُضيف إلى المفضلة"
    });
}

fn list_items(list: &Listing) -> Vec<Value> {
    let records = list
        .pages
        .get("cinemana")
        .map(|page| page.items.clone())
        .unwrap_or_default();
    catalogue::merge(&records, "cinemana")
}

fn local_search_pool(state: &State) -> Vec<Value> {
    let mut pool = Vec::new();
    let mut seen_urls = HashSet::new();
    let sources = state
        .series
        .iter()
        .chain(state.main.pages.values().flat_map(|p| p.items.iter()))
        .chain(state.history.iter())
        .chain(state.favorites.iter());
    for item in sources {
        let u = s(item, "seriesUrl");
        let url = if u.is_empty() { s(item, "url") } else { u };
        if url.is_empty() || !seen_urls.insert(url) {
            continue;
        }
        pool.push(item.clone());
    }
    pool
}

fn ranked_search_items(
    state: &State,
    raw_query: &str,
    allow_local_pre: bool,
) -> (Vec<Value>, usize, bool) {
    let parsed = search::parse_query(raw_query);
    let variants = search::fallback_variants(raw_query, &parsed);
    let mut items = list_items(&state.search);
    let mut showing_local = false;
    if items.is_empty() && allow_local_pre {
        let local = search::local_matches(&local_search_pool(state), &parsed, &variants, 12);
        if !local.is_empty() {
            items = local;
            showing_local = true;
        }
    } else {
        search::sort_by_relevance(&mut items, &parsed, &variants);
    }
    let total_count = items.len();
    if state.search_kind == "movie" {
        items.retain(|it| s(it, "type") != "series");
    } else if state.search_kind == "series" {
        items.retain(|it| s(it, "type") == "series");
    }
    (items, total_count, showing_local)
}

fn sync_search_controls_ui(query: &str, kind_filter: &str) {
    show("clearSearchBtn", !query.is_empty());
    if let Ok(pills) = document().query_selector_all("[data-search-kind]") {
        for i in 0..pills.length() {
            if let Some(pill) = pills.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let active =
                    pill.get_attribute("data-search-kind").as_deref() == Some(kind_filter);
                let _ = pill.class_list().toggle_with_force("active", active);
                let _ = pill.set_attribute("aria-pressed", &active.to_string());
            }
        }
    }
    if let Some(desk_input) =
        try_el("desktopSearchInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
    {
        let focused = document().active_element().as_ref() == Some(desk_input.as_ref());
        if !focused && desk_input.value() != query {
            desk_input.set_value(query);
        }
    }
}

fn category_icon(name: &str) -> &'static str {
    if name.contains("أكشن") || name.contains("اكشن") || name.contains("إثارة") || name.contains("اثارة") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z"/></svg>"#
    } else if name.contains("دراما") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="m10 9 5 3-5 3V9Z"/></svg>"#
    } else if name.contains("كوميد") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M8.5 14.5s1.5 2.5 3.5 2.5 3.5-2.5 3.5-2.5"/><path d="M9 10h.01M15 10h.01"/></svg>"#
    } else if name.contains("رعب") || name.contains("غموض") || name.contains("جريمة") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8Z"/></svg>"#
    } else if name.contains("خيال") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 3 2.4 5.6L20 11l-5.6 2.4L12 19l-2.4-5.6L4 11l5.6-2.4L12 3Z"/></svg>"#
    } else if name.contains("وثائق") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/></svg>"#
    } else if name.contains("أنمي") || name.contains("انمي") || name.contains("رسوم") || name.contains("عائلي") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="12 2 15 8.5 22 9.3 17 14 18.2 21 12 17.6 5.8 21 7 14 2 9.3 9 8.5 12 2"/></svg>"#
    } else if name.contains("رومانس") {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20.3s-7.2-4.55-9.2-8.7A5.3 5.3 0 0 1 12 6.6a5.3 5.3 0 0 1 9.2 5c-2 4.15-9.2 8.7-9.2 8.7Z"/></svg>"#
    } else {
        r#"<svg class="cat-card-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 4v16M17 4v16M3 12h18"/></svg>"#
    }
}

fn render_search_discovery() {
    let (recent, quick, categories) = STATE.with(|state| {
        let state = state.borrow();
        let recent = state.recent_searches.clone();
        let categories = state.categories.clone();
        let mut quick = Vec::new();
        let mut seen = HashSet::new();
        for item in state
            .favorites
            .iter()
            .chain(state.history.iter())
            .chain(state.series.iter())
        {
            let raw_title = s(item, "seriesTitle");
            let t = if raw_title.is_empty() {
                catalogue::clean_series_title(&s(item, "title"))
            } else {
                catalogue::clean_series_title(&raw_title)
            };
            let norm = search::normalize_text(&t);
            if t.chars().count() >= 2 && seen.insert(norm) {
                quick.push(t);
                if quick.len() >= 6 {
                    break;
                }
            }
        }
        if quick.is_empty() {
            for term in [
                "Oppenheimer",
                "Inception",
                "Breaking Bad",
                "Interstellar",
                "ولاد رزق",
                "اللعبة",
            ] {
                quick.push(term.to_owned());
            }
        }
        (recent, quick, categories)
    });
    if try_el("searchCategoryGrid").is_some() {
        let cat_items: Vec<(String, String)> = if !categories.is_empty() {
            categories
                .iter()
                .filter_map(|c| {
                    let id = s(c, "id");
                    let name = s(c, "name");
                    if !id.is_empty() && !name.is_empty() {
                        Some((id, name))
                    } else {
                        None
                    }
                })
                .take(8)
                .collect()
        } else {
            [
                "أكشن",
                "دراما",
                "كوميديا",
                "خيال علمي",
                "إثارة",
                "رعب",
                "رومانسية",
                "وثائقي",
            ]
            .into_iter()
            .map(|n| (String::new(), n.to_owned()))
            .collect()
        };
        let cards = cat_items
            .iter()
            .map(|(id, name)| {
                let ico = category_icon(name);
                if !id.is_empty() {
                    format!(
                        "<button class=\"search-cat-card\" type=\"button\" data-search-genre=\"{}\"><span>{}</span>{ico}</button>",
                        esc(id),
                        esc(name)
                    )
                } else {
                    format!(
                        "<button class=\"search-cat-card\" type=\"button\" data-search-query=\"{}\"><span>{}</span>{ico}</button>",
                        esc(name),
                        esc(name)
                    )
                }
            })
            .collect::<String>();
        html("searchCategoryGrid", &cards);
    }
    if try_el("searchRecentWrap").is_some() {
        show("searchRecentWrap", !recent.is_empty());
        let chips = recent
            .iter()
            .map(|q| {
                format!(
                    "<button class=\"search-chip\" type=\"button\" data-search-query=\"{}\">{}</button>",
                    esc(q),
                    esc(q)
                )
            })
            .collect::<String>();
        html("searchRecentList", &chips);
    }
    if try_el("searchQuickList").is_some() {
        let chip_ico = r#"<svg class="search-chip-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4.5 4.5"/></svg>"#;
        let chips = quick
            .iter()
            .map(|q| {
                format!(
                    "<button class=\"search-chip\" type=\"button\" data-search-query=\"{}\">{chip_ico}<span>{}</span></button>",
                    esc(q),
                    esc(q)
                )
            })
            .collect::<String>();
        html("searchQuickList", &chips);
    }
}

fn render_search_recovery(
    query: &str,
    pending: usize,
    total_count: usize,
    filtered_count: usize,
    kind_filter: &str,
) {
    if try_el("searchRecoveryCard").is_none() {
        return;
    }
    if query.is_empty() || pending > 0 || filtered_count > 0 {
        show("searchRecoveryCard", false);
        html("searchRecoveryCard", "");
        return;
    }
    let markup = if total_count > 0 && kind_filter != "all" {
        let kind_label = if kind_filter == "movie" {
            "أفلام"
        } else {
            "مسلسلات"
        };
        format!(
            "<h4>لا توجد {} مطابقة لـ «{}»</h4><p>توجد {} نتيجة متوفرة في التصنيفات الأخرى.</p><div class=\"search-chip-row\"><button class=\"search-chip\" type=\"button\" data-search-kind=\"all\">عرض كل النتائج ({})</button></div>",
            kind_label,
            esc(query),
            total_count,
            total_count
        )
    } else {
        let parsed = search::parse_query(query);
        let variants = search::fallback_variants(query, &parsed);
        let mut buttons = String::new();
        for v in variants.iter().take(3) {
            buttons.push_str(&format!(
                "<button class=\"search-chip\" type=\"button\" data-search-query=\"{}\">جرّب: {}</button>",
                esc(v),
                esc(v)
            ));
        }
        let hint = if buttons.is_empty() {
            "تأكد من الإملاء أو جرّب كلمة أقصر أو الاسم الإنجليزي."
        } else {
            "يمكنك تجربة أحد المقترحات البديلة:"
        };
        format!(
            "<h4>لا توجد نتائج لـ «{}»</h4><p>{}</p>{}",
            esc(query),
            hint,
            if buttons.is_empty() {
                String::new()
            } else {
                format!("<div class=\"search-chip-row\">{buttons}</div>")
            }
        )
    };
    html("searchRecoveryCard", &markup);
    show("searchRecoveryCard", true);
}

fn card(item: &Value) -> String {
    let kind = if s(item, "type") == "series" {
        "series"
    } else {
        "episode"
    };
    let thumbnail = ["thumbnail", "poster", "artwork", "imgObjUrl", "imgMediumThumbObjUrl"]
        .iter()
        .map(|k| safe_url(&s(item, k)))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let raw_title = s(item, "title");
    let series_title = s(item, "seriesTitle");
    let title = if !series_title.is_empty()
        && s(item, "type") != "series"
        && !raw_title.contains(&series_title)
    {
        format!("{series_title} · {raw_title}")
    } else {
        raw_title
    };
    let has_both = item["has_both_editions"].as_bool().unwrap_or(false)
        || item["editions"].as_array().is_some_and(|eds| eds.len() > 1);
    let is_dubbed = catalogue::edition(item) == "dubbed";
    let edition_badge = if has_both {
        format!(
            "<span class=\"edition-badge edition-multi\">{} مترجم ومدبلج</span>",
            icons::LAYERS
        )
    } else if is_dubbed {
        format!(
            "<span class=\"edition-badge edition-dubbed\">{} مدبلج</span>",
            icons::DUBBED
        )
    } else {
        String::new()
    };
    let year = s(item, "year");
    let rating = s(item, "rating");
    let rating_clean = rating.trim();
    let rating_badge = if !rating_clean.is_empty() && rating_clean != "0" {
        format!(
            "<span class=\"poster-rating\">{} {}</span>",
            icons::STAR,
            esc(rating_clean)
        )
    } else {
        String::new()
    };
    let media_type = s(item, "mediaType");
    let type_badge = if media_type == "movie" {
        "<span class=\"poster-type-badge\">فيلم</span>"
    } else {
        "<span class=\"poster-type-badge\">مسلسل</span>"
    };
    let year_str = if !year.is_empty() {
        format!("<span class=\"series-tile-sub\">{}</span>", esc(&year))
    } else {
        String::new()
    };
    let progress_pct = item["progressPct"]
        .as_u64()
        .map(|p| p.clamp(2, 100) as u32)
        .or_else(|| {
            let d = item["duration"].as_f64().unwrap_or(0.);
            let t = item["currentTime"].as_f64().unwrap_or(0.);
            if d > 10. && t > 5. {
                Some(((t / d) * 100.).clamp(2., 100.) as u32)
            } else {
                None
            }
        });
    let progress_bar = progress_pct
        .map(|p| format!("<span class=\"poster-progress\"><span style=\"width:{p}%\"></span></span>"))
        .unwrap_or_default();

    let item_url = s(item, "url");
    let safe_href = if safe_media_ref(&item_url) {
        if kind == "movie" || kind == "episode" {
            format!("?watch={}", js_sys::encode_uri_component(&item_url))
        } else {
            format!("?series={}", js_sys::encode_uri_component(&item_url))
        }
    } else {
        "#".into()
    };

    let title_is_arabic = title.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    let body_cls = if title_is_arabic {
        "series-tile-body"
    } else {
        "series-tile-body is-ltr"
    };
    format!(
        "<a class=\"series-tile\" href=\"{}\" data-action=\"{kind}\" data-url=\"{}\">\
          <span class=\"poster-frame\">\
            <img class=\"series-tile-thumb\" src=\"{}\" alt=\"{}\" loading=\"lazy\" decoding=\"async\" referrerpolicy=\"no-referrer\">\
            <span class=\"poster-gradient\" aria-hidden=\"true\"></span>\
            {edition_badge}{rating_badge}{type_badge}{progress_bar}\
          </span>\
          <span class=\"{body_cls}\">\
            <span class=\"series-tile-title\">{}</span>\
            <span class=\"series-tile-meta\">{year_str}</span>\
          </span>\
        </a>",
        esc(&safe_href),
        esc(&item_url),
        esc(&thumbnail),
        esc(&title),
        esc(&title)
    )
}

fn render_grid(id: &str, items: &[Value]) {
    let Some(grid) = try_el(id) else {
        return;
    };
    let old = grid.children();
    let mut nodes = HashMap::new();
    for i in 0..old.length() {
        if let Some(child) = old.item(i) {
            if let Some(url) = child.get_attribute("data-url") {
                nodes.insert(url, child);
            }
        }
    }
    let mut retained = HashSet::new();
    let mut previous: Option<Element> = None;
    let Ok(holder) = document().create_element("div") else {
        return;
    };
    for (i, item) in items.iter().enumerate() {
        let url = s(item, "url");
        let markup = card(item);
        let node = if let Some(node) = nodes
            .get(&url)
            .filter(|node| node.get_attribute("data-card").as_deref() == Some(&markup))
        {
            node.clone()
        } else {
            holder.set_inner_html(&markup);
            let Some(node) = holder.first_element_child() else {
                continue;
            };
            let _ = node.set_attribute("data-card", &markup);
            if let Some(old) = nodes.get(&url) {
                let focused = document().active_element().as_ref() == Some(old);
                let _ = grid.replace_child(&node, old);
                if focused {
                    if let Ok(html_node) = node.clone().dyn_into::<HtmlElement>() {
                        let _ = html_node.focus();
                    }
                }
            }
            node
        };
        let _ = node.set_attribute("data-index", &i.to_string());
        let next = previous
            .as_ref()
            .and_then(Element::next_element_sibling)
            .or_else(|| {
                if previous.is_none() {
                    grid.first_element_child()
                } else {
                    None
                }
            });
        if next.as_ref() != Some(&node) {
            let _ = grid.insert_before(&node, next.as_ref().map(|e| e.as_ref()));
        }
        previous = Some(node);
        retained.insert(url);
    }
    let children = grid.children();
    for i in (0..children.length()).rev() {
        if let Some(child) = children.item(i) {
            if child
                .get_attribute("data-url")
                .is_none_or(|url| !retained.contains(&url))
            {
                child.remove();
            }
        }
    }
    if items.is_empty() {
        grid.set_inner_html("<p class=\"empty-note\">لا توجد نتائج متاحة.</p>");
    }
}

fn load_categories() {
    spawn_local(async move {
        if let Ok(data) = api::call("/api/categories", &[], None).await {
            if let Some(arr) = data["categories"].as_array() {
                if !arr.is_empty() {
                    let cats = arr.clone();
                    STATE.with(|s| s.borrow_mut().categories = cats);
                    sync_catalog_filter_bar(&[]);
                }
            }
        }
    });
}

fn sync_catalog_filter_bar(_raw_items: &[Value]) {
    if try_el("catalogFilterBar").is_none() {
        return;
    }
    let (filter, view, categories) = STATE.with(|s| {
        let st = s.borrow();
        (st.filter.clone(), st.view.clone(), st.categories.clone())
    });
    let in_catalog = view == "series" || view == "movies";
    show("catalogFilterBar", in_catalog);
    if !in_catalog {
        return;
    }

    if let Some(select) =
        try_el("genreFilterSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        let mut opts = String::from("<option value=\"all\">كل التصنيفات</option>");
        for cat in &categories {
            let id = s(cat, "id");
            let name = s(cat, "name");
            if !id.is_empty() && !name.is_empty() {
                opts.push_str(&format!(
                    "<option value=\"{}\"{}>{}</option>",
                    esc(&id),
                    if filter.genre == id { " selected" } else { "" },
                    esc(&name)
                ));
            }
        }
        if select.inner_html() != opts {
            select.set_inner_html(&opts);
        }
        select.set_value(&filter.genre);
    }
    if let Some(sort_sel) =
        try_el("sortFilterSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        sort_sel.set_value(&filter.sort);
    }
    if let Some(msort_sel) =
        try_el("mobileSortSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        msort_sel.set_value(&filter.sort);
    }
    if let Ok(pills) = document().query_selector_all("[data-filter-edition]") {
        for i in 0..pills.length() {
            if let Some(pill_el) = pills.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let active =
                    pill_el.get_attribute("data-filter-edition").as_deref() == Some(&filter.edition);
                let _ = pill_el.class_list().toggle_with_force("active", active);
                let _ = pill_el.set_attribute("aria-pressed", &active.to_string());
            }
        }
    }
    pill::sync_now();
}

fn render_listing(search: bool) {
    let (
        raw_items,
        items,
        total_count,
        showing_local,
        pending,
        failed,
        more,
        view,
        query,
        kind_filter,
        auto_expand_search,
    ) = STATE.with(|state| {
        let mut state = state.borrow_mut();
        let view = state.view.clone();
        let kind_filter = state.search_kind.clone();
        if search {
            let query = state.search.query.clone();
            let pending = state.search.pending;
            let failed = state.search.pages.values().any(|p| p.failed);
            let more = state.search.pages.values().any(|p| p.next.is_some());
            let (items, total_count, showing_local) =
                ranked_search_items(&state, &query, pending > 0 || state.search_timer.is_some());
            let auto_expand_search = !query.is_empty()
                && pending == 0
                && items.len() < 8
                && more
                && kind_filter != "all"
                && !state.search.auto_expanded;
            if auto_expand_search {
                state.search.auto_expanded = true;
            }
            (
                vec![],
                items,
                total_count,
                showing_local,
                pending,
                failed,
                more,
                view,
                query,
                kind_filter,
                auto_expand_search,
            )
        } else {
            let raw = list_items(&state.main);
            let pending = state.main.pending;
            let failed = state.main.pages.values().any(|p| p.failed);
            let more = state.main.pages.values().any(|p| p.next.is_some());
            if view == "series" {
                state.series = raw.clone();
            }
            if pending == 0 {
                if let Some(p) = state.main.pages.get("cinemana") {
                    state.cinemana_available = Some(!p.failed && !p.items.is_empty());
                }
            }
            let filtered = apply_catalog_filters(raw.clone(), &state.filter);
            let total_count = filtered.len();
            (
                raw,
                filtered,
                total_count,
                false,
                pending,
                failed,
                more,
                view,
                String::new(),
                kind_filter,
                false,
            )
        }
    });

    if !search {
        sync_catalog_filter_bar(&raw_items);
    }

    if search {
        sync_search_controls_ui(&query, &kind_filter);
        if query.is_empty() {
            show("searchInitialState", true);
            show("searchGrid", false);
            show("loadMoreSearchBtn", false);
            show("searchRecoveryCard", false);
            text("searchSourceStatus", "");
            html("searchGrid", "");
            render_search_discovery();
            return;
        }
        show("searchInitialState", false);
        show("searchGrid", !items.is_empty() || pending > 0);
        render_search_recovery(&query, pending, total_count, items.len(), &kind_filter);
    }

    let grid = if search { "searchGrid" } else { "seriesGrid" };
    if pending == 0 || !items.is_empty() {
        render_grid(grid, &items);
    } else {
        html(
            grid,
            &(0..8)
                .map(|_| "<div class=\"series-tile skeleton-poster skeleton-cell\" aria-hidden=\"true\"></div>")
                .collect::<String>(),
        );
    }
    if let Some(grid_el) = try_el(grid) {
        let _ = grid_el.set_attribute("aria-busy", if pending > 0 { "true" } else { "false" });
    }
    let button = if search {
        "loadMoreSearchBtn"
    } else {
        "loadMoreSeriesBtn"
    };
    show(button, more && (!search || !items.is_empty() || pending > 0));
    if let Some(btn) = try_el(button) {
        let _ = btn.toggle_attribute_with_force("disabled", pending > 0);
    }
    text(
        button,
        if pending > 0 {
            "جاري التحميل…"
        } else if failed {
            "إعادة المحاولة"
        } else {
            "عرض المزيد"
        },
    );
    let status = if search && showing_local && pending > 0 {
        "مطابقات محفوظة — جاري البحث في سينمانا…".into()
    } else if pending > 0 {
        "جاري تحميل النتائج…".into()
    } else if failed {
        "تعذّر الاتصال بسينمانا. النتائج المتاحة محفوظة.".into()
    } else if search && kind_filter != "all" && total_count != items.len() {
        format!(
            "{} من أصل {} نتيجة{}",
            items.len(),
            total_count,
            if more { " · المزيد متاح" } else { "" }
        )
    } else {
        format!(
            "{} {}{}",
            items.len(),
            if search {
                "نتيجة"
            } else if view == "movies" {
                "فيلم"
            } else {
                "مسلسل"
            },
            if more { " · المزيد متاح" } else { "" }
        )
    };
    text(
        if search {
            "searchSourceStatus"
        } else {
            "cataloguePageStatus"
        },
        &status,
    );
    if auto_expand_search {
        load_listing(true, false);
        return;
    }
    if !search {
        let has_active_filter = STATE.with(|s| {
            let f = &s.borrow().filter;
            f.edition != "all" || f.genre != "all"
        });
        // Auto-backfill filtered views (e.g., dubbed / action) so users don't have to spam "عرض المزيد".
        let should_backfill = STATE.with(|s| {
            let mut st = s.borrow_mut();
            if has_active_filter
                && pending == 0
                && !failed
                && more
                && items.len() < 18
                && st.main.backfill_pages < 5
            {
                st.main.backfill_pages += 1;
                true
            } else {
                false
            }
        });
        if should_backfill {
            text("cataloguePageStatus", "جاري البحث في صفحات إضافية…");
            load_listing(false, false);
            return;
        }
        if pending == 0 && items.is_empty() && !failed && has_active_filter {
            html(
                grid,
                "<div class=\"empty-note\"><p>لا توجد أعمال مطابقة للتصفية الحالية في الصفحات المحمّلة.</p><button type=\"button\" class=\"load-more-btn\" data-action=\"reset-filters\">عرض الكل</button></div>",
            );
        }
        text("seriesCountSub", "");
        let in_catalog = view == "series" || view == "movies";
        let is_offline = in_catalog && raw_items.is_empty() && pending == 0 && failed;
        show("offlineState", is_offline);
        if is_offline {
            text(
                "offlineTitle",
                if view == "movies" {
                    "أفلام سينمانا غير متاحة على اتصالك"
                } else {
                    "تعذّر الوصول إلى سينمانا"
                },
            );
            text(
                "offlineDesc",
                "تحقّق من الاتصال بالشبكة المدعومة أو أعد المحاولة لاحقاً.",
            );
        }
    }
    pill::sync_now();
}

fn load_listing(search: bool, reset: bool) {
    let (tasks, sort_param, genre_param) = STATE.with(|state| {
        let mut state = state.borrow_mut();
        let mode = state.view.clone();
        let sort_param = state.filter.sort.clone();
        let genre_param = state.filter.genre.clone();
        let list = if search {
            &mut state.search
        } else {
            &mut state.main
        };
        if reset {
            if let Some(abort) = list.abort.take() {
                abort.abort();
            }
            list.generation += 1;
            list.pending = 0;
            list.pages.clear();
            list.auto_expanded = false;
            list.backfill_pages = 0;
            list.abort = AbortController::new().ok();
            list.needs_refresh = false;
            list.pages.insert(
                "cinemana".into(),
                Page {
                    next: Some(1),
                    ..Page::default()
                },
            );
        }
        if list.pending > 0 {
            return (vec![], sort_param, genre_param);
        }
        let generation = list.generation;
        let query = list.query.clone();
        let signal = list.abort.as_ref().map(|a| a.signal());
        let tasks = list
            .pages
            .iter()
            .filter_map(|(provider, page)| {
                page.next.map(|next| {
                    (
                        provider.clone(),
                        next,
                        generation,
                        query.clone(),
                        signal.clone(),
                        mode.clone(),
                    )
                })
            })
            .collect::<Vec<_>>();
        list.pending = tasks.len();
        (tasks, sort_param, genre_param)
    });
    render_listing(search);
    for (source, page, generation, query, signal, mode) in tasks {
        let sort_param = sort_param.clone();
        let genre_param = genre_param.clone();
        spawn_local(async move {
            let endpoint = if search {
                "/api/search"
            } else if mode == "movies" {
                "/api/episodes"
            } else {
                "/api/series"
            };
            let mut params = vec![("page", page.to_string())];
            if search {
                params.push(("q", query));
            } else {
                params.push(("sort", sort_param));
                if !genre_param.is_empty() && genre_param != "all" {
                    params.push(("genre", genre_param));
                }
            }
            let result =
                api::call_with_signal(endpoint, &params, Some(&source), signal.as_ref()).await;
            let accepted = STATE.with(|state| {
                let mut state = state.borrow_mut();
                let list = if search {
                    &mut state.search
                } else {
                    &mut state.main
                };
                if list.generation != generation || signal.as_ref().is_some_and(|s| s.aborted()) {
                    return false;
                }
                list.pending = list.pending.saturating_sub(1);
                let Some(provider) = list.pages.get_mut(&source) else {
                    return false;
                };
                let key = if search {
                    "results"
                } else if mode == "movies" {
                    "episodes"
                } else {
                    "series"
                };
                match result {
                    Ok(data) if data["error"].is_null() => {
                        let Some(rows) = data[key].as_array() else {
                            provider.failed = true;
                            return true;
                        };
                        let seen = provider
                            .items
                            .iter()
                            .map(|v| s(v, "url"))
                            .collect::<HashSet<_>>();
                        let added = rows
                            .iter()
                            .filter(|v| !s(v, "url").is_empty() && !seen.contains(&s(v, "url")))
                            .map(|v| {
                                let mut v = v.clone();
                                v["source"] = json!(source);
                                if mode == "movies" && !search {
                                    v["mediaType"] = json!("movie");
                                }
                                v
                            })
                            .collect::<Vec<_>>();
                        provider.next =
                            if !added.is_empty() && data["hasNext"].as_bool() == Some(true) {
                                Some(
                                    (data["nextPage"].as_u64().unwrap_or((page + 1) as u64) as u32)
                                        .max(page + 1),
                                )
                            } else {
                                None
                            };
                        provider.items.extend(added);
                        if provider.items.len() > 100_000 {
                            provider.items.drain(..provider.items.len() - 100_000);
                        }
                        provider.failed = false;
                    }
                    _ => {
                        provider.failed = true;
                    }
                }
                true
            });
            if accepted {
                render_listing(search);
            }
        });
    }
}

pub fn set_view(view: &str) {
    if is_search_open() {
        search_close();
    }
    if let Some(active) = document().active_element() {
        let prev = current_view();
        tv_nav::remember_focus_for(&prev, &active.id());
    }
    let in_catalog = view == "series" || view == "movies";
    let is_tv = is_tv_mode();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.view = view.into();
        if in_catalog {
            state.last_catalog_view = view.into();
        }
    });
    show("libraryView", view == "library");
    show("settingsView", view == "settings");
    show("seriesSection", in_catalog);
    show("catalogueTabs", in_catalog || is_tv);
    if !in_catalog {
        show("offlineState", false);
    }
    text(
        "catalogueTitle",
        if view == "movies" {
            "الأفلام"
        } else {
            "المسلسلات"
        },
    );
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("data-view", view);
    }
    for id in ["tabSeries", "tabMovies"] {
        let active =
            (id == "tabSeries" && view == "series") || (id == "tabMovies" && view == "movies");
        if let Some(tab) = try_el(id) {
            let _ = tab.set_attribute("aria-selected", &active.to_string());
            let _ = tab.class_list().toggle_with_force("active", active);
        }
    }
    for (id, active) in [
        ("navCatalogBtn", in_catalog),
        ("openLibraryBtn", view == "library"),
        ("openLibraryNavBtn", view == "library"),
        ("openSettingsBtn", view == "settings"),
        ("openSettingsNavBtn", view == "settings"),
        ("tvLibraryBtn", view == "library"),
        ("tvSettingsBtn", view == "settings"),
    ] {
        if let Some(btn) = try_el(id) {
            let _ = btn.class_list().toggle_with_force("active", active);
            let _ = btn.set_attribute("aria-pressed", &active.to_string());
            if active {
                let _ = btn.set_attribute("aria-current", "page");
            } else {
                let _ = btn.remove_attribute("aria-current");
            }
        }
    }
    for (id, v) in [
        ("deskTabSeries", "series"),
        ("deskTabMovies", "movies"),
        ("deskTabLibrary", "library"),
    ] {
        if let Some(tab) = try_el(id) {
            let active = view == v;
            let _ = tab.set_attribute("aria-selected", &active.to_string());
            let _ = tab.class_list().toggle_with_force("active", active);
        }
    }
    class("floatingDockWrap", "dock-scroll-hidden", false);
    if view == "library" {
        render_library();
    } else if view != "settings" {
        render_continue_strip();
        load_listing(false, true);
    }
    if let Some(canvas) = try_el("contentCanvas") {
        canvas.set_scroll_top(0);
    }
    pill::sync_now();
}

pub fn current_view() -> String {
    STATE.with(|state| state.borrow().view.clone())
}

pub fn cycle_view(forward: bool) {
    let views = ["series", "movies", "library", "settings"];
    let curr = current_view();
    let idx = views.iter().position(|v| *v == curr).unwrap_or(0);
    let next_idx = if forward {
        (idx + 1) % views.len()
    } else {
        (idx + views.len() - 1) % views.len()
    };
    set_view(views[next_idx]);
}

pub fn open_controls_guide() {
    player::controls_help();
}

fn render_library() {
    let (records, mode) = STATE.with(|state| {
        let state = state.borrow();
        let mode = state.library_mode.clone();
        let records = if mode == "favs" {
            state.favorites.clone()
        } else {
            state.history.clone()
        };
        (records, mode)
    });
    if records.is_empty() {
        let (msg, sub) = if mode == "favs" {
            (
                "لا توجد أعمال في المفضلة بعد",
                "احفظ المسلسلات أو الأفلام من المشغل للرجوع إليها بسرعة.",
            )
        } else {
            (
                "سجل المشاهدة فارغ حالياً",
                "ستظهر هنا الأعمال التي تشاهدها لتكملها من حيث توقفت.",
            )
        };
        html(
            "libraryGrid",
            &format!(
                "<div class=\"library-empty-state\">{}<strong>{msg}</strong><p>{sub}</p></div>",
                icons::EMPTY_BOOKMARK
            ),
        );
    } else {
        render_grid("libraryGrid", &records);
    }
    let show_clear = mode == "hist" && !records.is_empty();
    show("clearHistoryBtn", show_clear);
    show("libraryHistoryBar", show_clear);
    if let Some(lib_view) = try_el("libraryView") {
        if let Ok(buttons) = lib_view.query_selector_all("[data-library]") {
            for i in 0..buttons.length() {
                if let Some(button) = buttons.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let active = button.get_attribute("data-library").as_deref() == Some(&mode);
                    let _ = button.class_list().toggle_with_force("active", active);
                    let _ = button.set_attribute("aria-selected", &active.to_string());
                }
            }
        }
    }
    pill::sync_now();
}

pub fn search_open() {
    show("searchOverlay", true);
    class("openSearchBtn", "active", true);
    class("navCatalogBtn", "active", false);
    class("openLibraryBtn", "active", false);
    focus("overlaySearchInput");
    let query = try_el("overlaySearchInput")
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|i| i.value().trim().to_string())
        .unwrap_or_default();
    let (refresh, kind_filter) = STATE.with(|state| {
        let state = state.borrow();
        (
            state.search.needs_refresh
                || state.search.query != query
                || state.search.pages.is_empty(),
            state.search_kind.clone(),
        )
    });
    sync_search_controls_ui(&query, &kind_filter);
    if query.is_empty() {
        render_search_discovery();
        show("searchInitialState", true);
        show("searchGrid", false);
        show("searchRecoveryCard", false);
        show("loadMoreSearchBtn", false);
        text("searchSourceStatus", "");
    } else if refresh {
        schedule_search(true);
    } else {
        render_listing(true);
    }
    pill::sync_now();
}

pub fn search_close() {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let cancelled = state.search_timer.take().is_some() || state.search.pending > 0;
        state.search.needs_refresh |= cancelled;
        state.search.pending = 0;
        state.search.generation += 1;
        if let Some(abort) = state.search.abort.take() {
            abort.abort();
        }
    });
    show("searchOverlay", false);
    class("openSearchBtn", "active", false);
    let view = current_view();
    let in_catalog = view == "series" || view == "movies";
    class("navCatalogBtn", "active", in_catalog);
    class("openLibraryBtn", "active", view == "library");
    if is_tv_mode() && try_el("tvSearchBtn").is_some() {
        focus("tvSearchBtn");
    } else {
        focus("openSearchBtn");
    }
    pill::sync_now();
}

pub fn is_search_open() -> bool {
    !is_hidden("searchOverlay")
}

pub fn is_sheet_open() -> bool {
    !is_hidden("sheetBackdrop")
}

fn schedule_search(immediate: bool) {
    let query = try_el("overlaySearchInput")
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|i| i.value().trim().to_string())
        .unwrap_or_default();
    let kind_filter = STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.search_timer = None;
        state.search.query = query.clone();
        state.search.needs_refresh = true;
        state.search.auto_expanded = false;
        if let Some(abort) = state.search.abort.take() {
            abort.abort();
        }
        state.search.generation += 1;
        state.search.pending = 0;
        if query.is_empty() {
            state.search.pages.clear();
        }
        state.search_kind.clone()
    });
    sync_search_controls_ui(&query, &kind_filter);
    show("searchRecoveryCard", false);
    if query.is_empty() {
        show("searchInitialState", true);
        show("searchGrid", false);
        show("loadMoreSearchBtn", false);
        text("searchSourceStatus", "");
        html("searchGrid", "");
        render_search_discovery();
        return;
    }
    show("searchInitialState", false);
    show("searchGrid", true);
    show("loadMoreSearchBtn", false);
    if immediate {
        save_recent_search(&query);
        load_listing(true, true);
    } else {
        let (local, _, _) = STATE.with(|state| {
            let state = state.borrow();
            ranked_search_items(&state, &query, true)
        });
        if !local.is_empty() {
            render_grid("searchGrid", &local);
            text("searchSourceStatus", "مطابقات محفوظة — جاري البحث…");
        } else {
            text("searchSourceStatus", "");
            html("searchGrid", "");
        }
        STATE.with(|state| {
            state.borrow_mut().search_timer = Some(Timeout::new(240, || load_listing(true, true)))
        });
    }
}

pub fn open_series(url: String) {
    if !safe_media_ref(&url) {
        notify("مرجع العمل غير صالح");
        return;
    }
    let controller = AbortController::new().ok();
    let token = STATE.with(|state| {
        let mut state = state.borrow_mut();
        if let Some(prev) = state.sheet_abort.take() {
            prev.abort();
        }
        state.sheet_abort = controller.clone();
        state.sheet_generation += 1;
        state.sheet_generation
    });
    open_sheet(
        "تفاصيل العمل",
        "<div class=\"detail-skeleton\" aria-busy=\"true\">\
            <div class=\"skeleton-cell detail-skeleton-hero\"></div>\
            <div class=\"skeleton-cell detail-skeleton-line\"></div>\
            <div class=\"skeleton-cell detail-skeleton-line short\"></div>\
            <div class=\"skeleton-cell detail-skeleton-row\"></div>\
            <div class=\"skeleton-cell detail-skeleton-row\"></div>\
        </div>",
    );
    let signal = controller.as_ref().map(|c| c.signal());
    spawn_local(async move {
        let response =
            api::call_with_signal("/api/series/detail", &[("url", url.clone())], None, signal.as_ref())
                .await;
        if STATE.with(|state| state.borrow().sheet_generation) != token
            || signal.as_ref().is_some_and(|s| s.aborted())
        {
            return;
        }
        match response {
            Ok(mut series) if series["episodes"].is_array() => {
                let group = known_series().into_iter().find(|item| {
                    s(item, "url") == url
                        || item["offers"]
                            .as_array()
                            .is_some_and(|o| o.iter().any(|v| s(v, "url") == url))
                });
                if let Some(group) = group {
                    series["offers"] = group["offers"].clone();
                    if !group["editions"].is_null() {
                        series["editions"] = group["editions"].clone();
                    }
                    if !group["has_both_editions"].is_null() {
                        series["has_both_editions"] = group["has_both_editions"].clone();
                    }
                }
                if s(&series, "url").is_empty() {
                    series["url"] = json!(url);
                }
                STATE.with(|state| state.borrow_mut().context = series.clone());
                render_series_detail(&series);
            }
            Err(ref msg) if msg == "cancelled" => {}
            _ => open_sheet(
                "تعذّر تحميل التفاصيل",
                &format!(
                    "<div class=\"empty-note\"><p>المصدر غير متاح على اتصالك الآن.</p><button type=\"button\" class=\"load-more-btn\" data-action=\"series\" data-url=\"{}\">إعادة المحاولة</button></div>",
                    esc(&url)
                ),
            ),
        }
    });
}

fn render_series_detail(series: &Value) {
    let episodes = series["episodes"].as_array().cloned().unwrap_or_default();
    let media_type = s(series, "mediaType");
    let kind = s(series, "type");
    let is_movie = media_type == "movie"
        || kind == "movie"
        || (episodes.is_empty() && media_type != "series" && kind != "series");
    let mut seasons = episodes
        .iter()
        .map(|ep| {
            let value = s(ep, "season");
            if value.is_empty() { "1".into() } else { value }
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    seasons.sort_by_key(|s| s.parse::<u32>().unwrap_or(u32::MAX));
    let preferred_s = STATE.with(|s| s.borrow_mut().preferred_season.take());
    let active_season = if let Some(pref) = &preferred_s {
        if seasons.contains(pref) {
            pref.clone()
        } else {
            seasons.first().cloned().unwrap_or_else(|| "1".into())
        }
    } else {
        seasons.first().cloned().unwrap_or_else(|| "1".into())
    };
    let tabs = seasons
        .iter()
        .map(|season| {
            let active = season == &active_season;
            format!(
                "<button type=\"button\" class=\"season-tab{}\" role=\"tab\" aria-selected=\"{active}\" data-action=\"season\" data-season=\"{}\">الموسم {}</button>",
                if active { " active" } else { "" },
                esc(season),
                esc(season)
            )
        })
        .collect::<String>();
    let offers = series["offers"].as_array().cloned().unwrap_or_default();
    let ed = catalogue::edition(series);
    let is_dubbed = ed == "dubbed";
    let clean_title = catalogue::clean_series_title(&s(series, "title"));

    let subbed_offer = offers.iter().find(|o| catalogue::edition(o) == "original");
    let dubbed_offer = offers.iter().find(|o| catalogue::edition(o) == "dubbed");
    let has_both = (subbed_offer.is_some() && dubbed_offer.is_some())
        || series["has_both_editions"].as_bool().unwrap_or(false);

    let subbed_url = if !is_dubbed {
        s(series, "url")
    } else {
        subbed_offer.map(|o| s(o, "url")).unwrap_or_default()
    };
    let dubbed_url = if is_dubbed {
        s(series, "url")
    } else {
        dubbed_offer.map(|o| s(o, "url")).unwrap_or_default()
    };

    if !has_both && !is_movie {
        let target_ed = if is_dubbed { "original" } else { "dubbed" };
        proactive_resolve_counterpart(series.clone(), target_ed);
    }

    let edition_switcher = if !is_movie && has_both {
        let target_ed = if is_dubbed { "original" } else { "dubbed" };
        let target_url = if is_dubbed { &subbed_url } else { &dubbed_url };
        let target_lbl = if is_dubbed { "مترجم" } else { "مدبلج" };
        let target_ico = if is_dubbed { icons::SUBTITLES } else { icons::DUBBED };
        format!(
            "<div class=\"series-edition-slot\" id=\"detailEditionSlot\">\
                <button type=\"button\" class=\"detail-counterpart-pill\" data-action=\"series-edition\" data-edition=\"{target_ed}\" data-url=\"{}\" data-title=\"{}\">\
                    {target_ico}<span>{target_lbl}</span>\
                </button>\
            </div>",
            esc(target_url),
            esc(&clean_title)
        )
    } else if !is_movie {
        "<div class=\"series-edition-slot hidden\" id=\"detailEditionSlot\"></div>".to_owned()
    } else {
        String::new()
    };

    let poster = ["poster", "thumbnail", "artwork"]
        .iter()
        .map(|k| safe_url(&s(series, k)))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let story_toggle = if s(series, "story").chars().count() > 150 {
        "<button class=\"story-expand\" data-action=\"story\" aria-expanded=\"false\">المزيد</button>"
    } else {
        ""
    };
    let ed_pill = if has_both {
        format!("<span class=\"series-edition-pill multi\">{} مترجم ومدبلج</span>", icons::LAYERS)
    } else if is_dubbed {
        format!("<span class=\"series-edition-pill dubbed\">{} مدبلج</span>", icons::DUBBED)
    } else {
        format!("<span class=\"series-edition-pill subbed\">{} مترجم</span>", icons::SUBTITLES)
    };
    let year_tag = {
        let y = s(series, "year");
        if y.is_empty() {
            String::new()
        } else {
            format!("<span class=\"series-source-tag\">{}</span>", esc(&y))
        }
    };
    let rate_tag = {
        let r = s(series, "rating");
        if r.is_empty() || r == "0" {
            String::new()
        } else {
            format!(
                "<span class=\"series-source-tag series-rate-tag\">{} {}</span>",
                icons::STAR,
                esc(&r)
            )
        }
    };
    let duration_tag = {
        let d = s(series, "duration");
        let secs = d.trim().parse::<f64>().unwrap_or(0.0);
        if !secs.is_finite() || secs <= 0.0 {
            String::new()
        } else {
            let mins = if secs > 300.0 {
                (secs / 60.0).round() as u64
            } else {
                secs.round() as u64
            };
            if mins >= 60 {
                let h = mins / 60;
                let m = mins % 60;
                if m == 0 {
                    format!("<span class=\"series-source-tag detail-meta-duration\">{h} س</span>")
                } else {
                    format!("<span class=\"series-source-tag detail-meta-duration\">{h} س {m} د</span>")
                }
            } else if mins > 0 {
                format!("<span class=\"series-source-tag detail-meta-duration\">{mins} د</span>")
            } else {
                String::new()
            }
        }
    };
    let genres_html = series["genres"]
        .as_array()
        .map(|arr| {
            let pills = arr
                .iter()
                .filter_map(Value::as_str)
                .take(5)
                .map(|g| format!("<span class=\"detail-genre-pill\">{}</span>", esc(g)))
                .collect::<String>();
            if pills.is_empty() {
                String::new()
            } else {
                format!("<div class=\"detail-genres-row\">{pills}</div>")
            }
        })
        .unwrap_or_default();
    let actors_html = series["actors"]
        .as_array()
        .and_then(|arr| {
            let names: Vec<&str> = arr.iter().filter_map(Value::as_str).take(6).collect();
            if names.is_empty() {
                None
            } else {
                Some(format!(
                    "<p class=\"detail-cast-line\"><strong>الطاقم:</strong> {}</p>",
                    esc(&names.join(" · "))
                ))
            }
        })
        .unwrap_or_default();

    let series_url = s(series, "url");
    let resume_ep = STATE.with(|st| {
        let st = st.borrow();
        st.history
            .iter()
            .find(|h| {
                let hu = self::s(h, "url");
                (!series_url.is_empty() && (hu == series_url || self::s(h, "seriesUrl") == series_url))
                    || episodes.iter().any(|ep| self::s(ep, "url") == hu)
            })
            .cloned()
    });
    let quick_resume_btn = if let Some(ref ep) = resume_ep {
        let ep_url = s(ep, "url");
        let ep_num = s(ep, "episodeNum");
        let t = ep["currentTime"].as_f64().unwrap_or(0.);
        let label = if !ep_num.is_empty() {
            format!("أكمل الحلقة {}", esc(&ep_num))
        } else {
            "متابعة من حيث توقفت".into()
        };
        let time_badge = if t >= 10. {
            format!("<span class=\"series-resume-time\">{}</span>", format_clock(t))
        } else {
            String::new()
        };
        format!(
            "<button class=\"series-resume-btn\" data-action=\"episode\" data-url=\"{}\">{}<span>{label}</span>{time_badge}</button>",
            esc(&ep_url),
            icons::PLAY
        )
    } else if let Some(first_ep) = episodes.first() {
        let first_url = s(first_ep, "url");
        if !first_url.is_empty() {
            format!(
                "<button class=\"series-resume-btn\" data-action=\"episode\" data-url=\"{}\">{}<span>بدء المشاهدة</span></button>",
                esc(&first_url),
                icons::PLAY
            )
        } else {
            String::new()
        }
    } else if is_movie {
        format!(
            "<button class=\"series-resume-btn\" data-action=\"episode\" data-url=\"{}\">{}<span>بدء المشاهدة</span></button>",
            esc(&series_url),
            icons::PLAY
        )
    } else {
        String::new()
    };

    let ep_sort_desc = STATE.with(|st| st.borrow().ep_sort_desc);
    let ep_sort_label = if ep_sort_desc { "الأحدث أولاً ⇅" } else { "الأقدم أولاً ⇅" };
    let season_tabs_html = if seasons.len() > 1 {
        format!(
            "<div class=\"season-tabs pill-group\" id=\"sheetSeasonTabs\" data-pill-group=\"sheet-season\" role=\"tablist\" aria-label=\"المواسم\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>{tabs}</div>"
        )
    } else {
        String::new()
    };
    let ep_search_html = if episodes.len() > 12 {
        format!(
            "<label class=\"episode-search\">{}\
                <input id=\"sheetEpisodeSearch\" type=\"search\" placeholder=\"ابحث عن حلقة\" aria-label=\"ابحث عن حلقة\">\
            </label>",
            icons::SEARCH
        )
    } else {
        String::new()
    };
    let sheet_heading = if is_movie { "تفاصيل الفيلم" } else { "تفاصيل المسلسل" };
    let episode_section = if is_movie {
        let movie_url = s(series, "url");
        format!(
            "<div class=\"series-episode-heading\"><h5>الفيلم</h5><span>فيلم كامل</span></div>\
            <div class=\"sheet-episode-grid episode-card-list media-grid\">\
                <button type=\"button\" class=\"episode-card sheet-episode-btn\" data-action=\"episode\" data-url=\"{}\">\
                    <span class=\"episode-play\">{}</span>\
                    <span class=\"episode-copy\"><strong>تشغيل الفيلم</strong><small>مشاهدة فورية</small></span>\
                </button>\
            </div>",
            esc(&movie_url),
            icons::PLAY
        )
    } else if episodes.is_empty() {
        "<div class=\"series-episode-heading\"><h5>الحلقات (0)</h5></div>\
         <p class=\"empty-note\">لا تتوفر حلقات لهذا المسلسل حالياً.</p>".to_string()
    } else {
        format!(
            "<div class=\"series-episode-heading\"><h5>الحلقات ({})</h5><button type=\"button\" class=\"ep-sort-btn\" id=\"epSortBtn\" data-action=\"toggle-ep-sort\">{ep_sort_label}</button></div>\
            {season_tabs_html}\
            {ep_search_html}\
            <div class=\"sheet-episode-grid episode-card-list media-grid\" id=\"seriesEpisodeList\" data-season=\"{}\"></div>",
            episodes.len(),
            esc(&active_season)
        )
    };

    let fav_active = is_favorite(series);
    let fav_ico = if fav_active { icons::HEART_SOLID } else { icons::HEART_OUTLINE };
    open_sheet(
        sheet_heading,
        &format!(
            "<div class=\"series-detail-pane-meta\">\
                <div class=\"detail-floating-bar\">\
                    <button type=\"button\" class=\"detail-float-btn\" data-action=\"toggle-detail-fav\" id=\"detailFavBtn\" aria-label=\"المفضلة\" aria-pressed=\"{fav_active}\">{fav_ico}</button>\
                    <button type=\"button\" class=\"detail-float-btn\" data-action=\"close-detail-sheet\" aria-label=\"رجوع\"><svg class=\"z-ico\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"m15 18-6-6 6-6\"/></svg></button>\
                </div>\
                <div class=\"series-detail-hero\">\
                    <div class=\"detail-hero-backdrop\" style=\"background-image:url('{}')\" aria-hidden=\"true\"></div>\
                    <img class=\"series-detail-poster\" src=\"{}\" alt=\"\" referrerpolicy=\"no-referrer\">\
                    <div class=\"series-detail-shade\"></div>\
                    <div class=\"series-detail-info\">\
                        <h4>{}</h4>\
                        <div class=\"series-badges-row\">\
                            {}{}{}{}\
                        </div>\
                        {}\
                    </div>\
                </div>\
                <div class=\"detail-actions-row\">\
                    {}\
                    {}\
                </div>\
                <p class=\"series-detail-story\" id=\"seriesStory\">{}</p>\
                {}\
                {}\
            </div>\
            <div class=\"series-detail-pane-episodes\">\
                {}\
            </div>",
            esc(&poster),
            esc(&poster),
            esc(&clean_title),
            year_tag,
            rate_tag,
            duration_tag,
            ed_pill,
            genres_html,
            quick_resume_btn,
            edition_switcher,
            esc(&s(series, "story")),
            story_toggle,
            actors_html,
            episode_section
        ),
    );
    if !is_movie {
        render_detail_episodes();
    }
    pill::sync_now();
    if is_tv_mode() {
        if let Some(target) = try_el("sheetBody")
            .and_then(|b| {
                b.query_selector(".series-resume-btn, .sheet-episode-grid .episode-card, .season-tab.active")
                    .ok()
                    .flatten()
            })
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = target.focus();
            tv_nav::tv_scroll_into_view(&target);
        }
    }
}

fn mount_verified_edition_switcher(current_series: &Value, target_edition: &str, found_url: &str) {
    let Some(slot) = try_el("detailEditionSlot") else {
        return;
    };
    let is_dubbed = catalogue::edition(current_series) == "dubbed";
    let clean_title = catalogue::clean_series_title(&s(current_series, "title"));
    let subbed_url = if !is_dubbed {
        s(current_series, "url")
    } else if target_edition == "original" {
        found_url.to_owned()
    } else {
        String::new()
    };
    let dubbed_url = if is_dubbed {
        s(current_series, "url")
    } else if target_edition == "dubbed" {
        found_url.to_owned()
    } else {
        String::new()
    };
    if subbed_url.is_empty() || dubbed_url.is_empty() {
        return;
    }
    let target_lbl = if target_edition == "dubbed" { "مدبلج" } else { "مترجم" };
    let target_ico = if target_edition == "dubbed" { icons::DUBBED } else { icons::SUBTITLES };
    slot.set_inner_html(&format!(
        "<button type=\"button\" class=\"detail-counterpart-pill\" data-action=\"series-edition\" data-edition=\"{target_edition}\" data-url=\"{}\" data-title=\"{}\">\
            {target_ico}<span>{target_lbl}</span>\
        </button>",
        esc(found_url),
        esc(&clean_title)
    ));
    let _ = slot.class_list().remove_1("hidden");
    pill::sync_now();
}

fn apply_resolved_counterpart(token: u64, original_url: &str, found: Value, target_edition: &str) {
    if STATE.with(|state| state.borrow().sheet_generation) != token {
        return;
    }
    let found_url = if !s(&found, "seriesUrl").is_empty() {
        s(&found, "seriesUrl")
    } else {
        s(&found, "url")
    };
    if found_url.is_empty() {
        return;
    }
    let ctx = STATE.with(|state| {
        let mut st = state.borrow_mut();
        if s(&st.context, "url") == original_url {
            let mut offers = st.context["offers"].as_array().cloned().unwrap_or_default();
            if !offers.iter().any(|o| s(o, "url") == found_url) {
                offers.push(found.clone());
                st.context["offers"] = json!(offers);
                st.context["has_both_editions"] = json!(true);
            }
            Some(st.context.clone())
        } else {
            None
        }
    });
    if let Some(series) = ctx {
        mount_verified_edition_switcher(&series, target_edition, &found_url);
    }
}

fn proactive_resolve_counterpart(series: Value, target_edition: &'static str) {
    let raw_url = s(&series, "url");
    if raw_url.is_empty() {
        return;
    }
    let cache_key = format!("{raw_url}:{target_edition}");
    if let Some(cached) = STATE.with(|st| st.borrow().edition_cache.get(&cache_key).cloned()) {
        if let Some(found_url) = cached {
            mount_verified_edition_switcher(&series, target_edition, &found_url);
        }
        return;
    }
    let (token, signal) = STATE.with(|state| {
        let st = state.borrow();
        (st.sheet_generation, st.sheet_abort.as_ref().map(|c| c.signal()))
    });
    spawn_local(async move {
        let identity = catalogue::build_series_identity(&series, target_edition);
        let known = known_series();
        if let Some(found) =
            catalogue::find_counterpart_with_edition(&identity, &known, Some(target_edition))
        {
            let found_url = if !s(&found, "seriesUrl").is_empty() {
                s(&found, "seriesUrl")
            } else {
                s(&found, "url")
            };
            if !found_url.is_empty() {
                STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key.clone(), Some(found_url)));
                apply_resolved_counterpart(token, &raw_url, found, target_edition);
                return;
            }
        }
        let clean = catalogue::clean_series_title(&s(&identity, "title"));
        let mut queries = Vec::new();
        let en = catalogue::clean_series_title(&s(&identity, "en_title"));
        if !en.is_empty() && en != clean {
            queries.push(if target_edition == "dubbed" {
                format!("{en} مدبلج")
            } else {
                en
            });
        }
        if !clean.is_empty() {
            queries.push(if target_edition == "dubbed" {
                format!("{clean} مدبلج")
            } else {
                clean.clone()
            });
        }
        queries.retain(|q| !q.trim().is_empty());
        queries.dedup();
        queries.truncate(2);

        for q in queries {
            if let Ok(resp) =
                api::call_with_signal("/api/search/title", &[("q", q)], None, signal.as_ref()).await
            {
                if STATE.with(|state| state.borrow().sheet_generation) != token
                    || signal.as_ref().is_some_and(|s| s.aborted())
                {
                    return;
                }
                if let Some(arr) = resp["results"].as_array() {
                    if let Some(found) =
                        catalogue::find_counterpart_with_edition(&identity, arr, Some(target_edition))
                    {
                        let found_url = if !s(&found, "seriesUrl").is_empty() {
                            s(&found, "seriesUrl")
                        } else {
                            s(&found, "url")
                        };
                        if !found_url.is_empty() {
                            STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key.clone(), Some(found_url)));
                            apply_resolved_counterpart(token, &raw_url, found, target_edition);
                            return;
                        }
                    }
                }
            }
        }
        STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key, None));
    });
}

fn switch_detail_edition(target_edition: String) {
    let current_series = STATE.with(|state| state.borrow().context.clone());
    let raw_url = s(&current_series, "url");
    let cache_key = format!("{raw_url}:{target_edition}");
    if let Some(Some(cached_url)) = STATE.with(|st| st.borrow().edition_cache.get(&cache_key).cloned()) {
        open_series(cached_url);
        return;
    }
    let controller = AbortController::new().ok();
    let token = STATE.with(|state| {
        let mut state = state.borrow_mut();
        if let Some(prev) = state.sheet_abort.take() {
            prev.abort();
        }
        state.sheet_abort = controller.clone();
        state.sheet_generation += 1;
        state.sheet_generation
    });
    if let Some(list) = try_el("seriesEpisodeList") {
        if let Some(s_num) = list.get_attribute("data-season") {
            STATE.with(|state| state.borrow_mut().preferred_season = Some(s_num));
        }
    }
    let label = if target_edition == "dubbed" {
        "المدبلجة"
    } else {
        "المترجمة"
    };
    notify(&format!("جاري البحث عن النسخة {}…", label));
    let selector = format!(".series-edition-tab[data-edition='{}']", target_edition);
    if let Ok(Some(tab)) = document().query_selector(&selector) {
        let _ = tab.class_list().add_1("loading");
    }
    let signal = controller.as_ref().map(|c| c.signal());
    spawn_local(async move {
        let identity = catalogue::build_series_identity(&current_series, &target_edition);
        let known = known_series();
        if let Some(found) =
            catalogue::find_counterpart_with_edition(&identity, &known, Some(&target_edition))
        {
            let url = if !s(&found, "seriesUrl").is_empty() {
                s(&found, "seriesUrl")
            } else {
                s(&found, "url")
            };
            if !url.is_empty() {
                open_series(url);
                return;
            }
        }
        let clean = catalogue::clean_series_title(&s(&identity, "title"));
        let mut queries = vec![clean.clone()];
        if target_edition == "dubbed" {
            queries.push(format!("{clean} مدبلج"));
        } else {
            queries.push(format!("{clean} مترجم"));
        }
        for key in ["ar_title", "en_title", "other_title"] {
            let val = s(&identity, key);
            if !val.is_empty() {
                let clean_val = catalogue::clean_series_title(&val);
                if !clean_val.is_empty() && !queries.contains(&clean_val) {
                    queries.push(clean_val);
                }
            }
        }
        queries.retain(|q| !q.trim().is_empty());
        queries.truncate(3);
        let futures = queries
            .into_iter()
            .map(|q| {
                let sig = signal.clone();
                async move {
                    api::call_with_signal("/api/search/title", &[("q", q)], None, sig.as_ref()).await
                }
            });
        let responses = futures_util::future::join_all(futures).await;
        if STATE.with(|state| state.borrow().sheet_generation) != token
            || signal.as_ref().is_some_and(|s| s.aborted())
        {
            return;
        }
        let mut all_rows = Vec::new();
        for resp in responses.into_iter().flatten() {
            if let Some(arr) = resp["results"].as_array() {
                all_rows.extend(arr.clone());
            }
        }
        if let Some(found) =
            catalogue::find_counterpart_with_edition(&identity, &all_rows, Some(&target_edition))
        {
            let url = if !s(&found, "seriesUrl").is_empty() {
                s(&found, "seriesUrl")
            } else {
                s(&found, "url")
            };
            if !url.is_empty() {
                STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key, Some(url.clone())));
                open_series(url);
                return;
            }
        }
        STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key, None));
        if STATE.with(|state| state.borrow().sheet_generation) == token {
            if let Ok(Some(tab)) = document().query_selector(&selector) {
                let _ = tab.class_list().remove_1("loading");
            }
            notify(&format!("النسخة {} غير متوفرة لهذا العمل حالياً", label));
        }
    });
}

fn render_detail_episodes() {
    let Some(list) = try_el("seriesEpisodeList") else {
        return;
    };
    let season = list.get_attribute("data-season").unwrap_or("1".into());
    let query = try_el("sheetEpisodeSearch")
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|e| e.value())
        .unwrap_or_default();
    let (series, ep_sort_desc) = STATE.with(|state| {
        let st = state.borrow();
        (st.context.clone(), st.ep_sort_desc)
    });
    let series_url = s(&series, "url");
    let episodes = series["episodes"].as_array().cloned().unwrap_or_default();
    let mut filtered: Vec<(usize, Value)> = episodes
        .into_iter()
        .filter(|ep| {
            let ep_season = s(ep, "season");
            (ep_season == season || (ep_season.is_empty() && season == "1"))
                && search::episode_matches(&s(ep, "title"), &catalogue::episode_number(ep), &query)
        })
        .enumerate()
        .collect();
    if ep_sort_desc {
        filtered.reverse();
    }
    let markup = filtered
        .iter()
        .map(|(index, ep)| {
            let ep_url = s(ep, "url");
            let number = catalogue::episode_number(ep);
            let num_val = if number.is_empty() {
                index + 1
            } else {
                number.parse::<usize>().unwrap_or(index + 1)
            };
            let padded_num = format!("{num_val:02}");
            let pct = episode_progress_pct(&ep_url, &series_url);
            let sub_html = if pct.is_some_and(|p| p >= 88) {
                "<small>تمت المشاهدة</small>".to_owned()
            } else if let Some(p) = pct.filter(|&p| p >= 3) {
                format!("<small>شوهد {p}%</small>")
            } else {
                String::new()
            };
            format!(
                "<button class=\"episode-card sheet-episode-btn\" data-action=\"episode\" data-url=\"{}\" data-index=\"{}\">\
                  <span class=\"episode-number\" dir=\"ltr\">{padded_num}</span>\
                  <span class=\"episode-copy\"><strong>الحلقة {num_val}</strong>{sub_html}</span>\
                  <span class=\"episode-play\">{}</span>\
                </button>",
                esc(&ep_url),
                index,
                icons::PLAY
            )
        })
        .collect::<String>();
    list.set_inner_html(if markup.is_empty() {
        "<p class=\"empty-note\">لا توجد حلقات مطابقة.</p>"
    } else {
        &markup
    });
}

fn toggle_browser_fullscreen() {
    if document().fullscreen_element().is_some() {
        document().exit_fullscreen();
    } else if let Some(root) = document().document_element() {
        let _ = root.request_fullscreen();
    }
}

fn click(event: Event) {
    let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
        return;
    };
    if target
        .closest("[data-player-action]")
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    let Some(button) = target
        .closest("[data-action],[data-library],[data-pref-display],[data-pref-quality],[data-search-kind],[data-search-query],[data-search-genre],[data-filter-edition]")
        .ok()
        .flatten()
    else {
        return;
    };
    if let Some(genre_id) = button.get_attribute("data-search-genre") {
        STATE.with(|s| s.borrow_mut().filter.genre = genre_id);
        search_close();
        let target_view = STATE.with(|s| s.borrow().last_catalog_view.clone());
        set_view(&target_view);
        return;
    }
    if let Some(q) = button.get_attribute("data-pref-quality") {
        if q == "auto" {
            store("krmzi_quality_mode", "auto");
            store("krmzi_pref_quality", "");
        } else {
            store("krmzi_quality_mode", "manual");
            store("krmzi_pref_quality", &q);
        }
        sync_pref_quality_pills();
        notify("تم حفظ الجودة الافتراضية");
        return;
    }
    if let Some(edition) = button.get_attribute("data-filter-edition") {
        STATE.with(|s| s.borrow_mut().filter.edition = edition);
        render_listing(false);
        return;
    }
    if let Some(kind) = button.get_attribute("data-search-kind") {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.search_kind = kind;
            state.search.auto_expanded = false;
        });
        render_listing(true);
        return;
    }
    if let Some(q) = button.get_attribute("data-search-query") {
        if let Some(input) =
            try_el("overlaySearchInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            input.set_value(&q);
        }
        schedule_search(true);
        return;
    }
    if let Some(disp) = button.get_attribute("data-pref-display") {
        store("zoet_display", &disp);
        store("otium_display", &disp);
        if disp == "tv" {
            if let Some(root) = document().document_element() {
                let _ = root.request_fullscreen();
            }
        }
        apply_display();
        return;
    }
    if let Some(mode) = button.get_attribute("data-library") {
        STATE.with(|state| state.borrow_mut().library_mode = mode);
        render_library();
        return;
    }
    let in_search_grid = target.closest("#searchGrid").ok().flatten().is_some();
    let url = button.get_attribute("data-url").unwrap_or_default();
    let action = button.get_attribute("data-action");
    let is_link_action = matches!(action.as_deref(), Some("series" | "movie" | "episode"));
    if is_link_action && button.tag_name().eq_ignore_ascii_case("A") {
        if let Ok(me) = event.clone().dyn_into::<web_sys::MouseEvent>() {
            if me.button() != 0 || me.ctrl_key() || me.meta_key() || me.shift_key() || me.alt_key() {
                return;
            }
        }
        event.prevent_default();
    }
    match action.as_deref() {
        Some("close-detail-sheet") => {
            close_sheet();
        }
        Some("toggle-detail-fav") => {
            let series = STATE.with(|state| state.borrow().context.clone());
            if !s(&series, "url").is_empty() {
                toggle_favorite(&series);
                let active = is_favorite(&series);
                if let Some(btn) = try_el("detailFavBtn") {
                    btn.set_inner_html(if active { icons::HEART_SOLID } else { icons::HEART_OUTLINE });
                    let _ = btn.set_attribute("aria-pressed", &active.to_string());
                }
            }
        }
        Some("toggle-ep-sort") => {
            let desc = STATE.with(|state| {
                let mut st = state.borrow_mut();
                st.ep_sort_desc = !st.ep_sort_desc;
                st.ep_sort_desc
            });
            text("epSortBtn", if desc { "الأحدث أولاً ⇅" } else { "الأقدم أولاً ⇅" });
            render_detail_episodes();
        }
        Some("reset-filters") => {
            STATE.with(|s| {
                let f = &mut s.borrow_mut().filter;
                f.edition = "all".into();
                f.genre = "all".into();
                f.sort = "desc".into();
            });
            load_listing(false, true);
        }
        Some("clear-search-history") => {
            clear_recent_searches();
            render_search_discovery();
        }
        Some("series") => {
            if in_search_grid {
                let q = STATE.with(|s| s.borrow().search.query.clone());
                save_recent_search(&q);
            }
            open_series(url);
        }
        Some("series-edition") | Some("switch-detail-edition") => {
            let target_url = button.get_attribute("data-url").unwrap_or_default();
            let target_edition = button.get_attribute("data-edition").unwrap_or_default();
            if let Some(list) = try_el("seriesEpisodeList") {
                if let Some(s_num) = list.get_attribute("data-season") {
                    STATE.with(|state| state.borrow_mut().preferred_season = Some(s_num));
                }
            }
            if !target_url.is_empty() {
                open_series(target_url);
            } else {
                switch_detail_edition(target_edition);
            }
        }
        Some("movie") | Some("episode") => {
            if in_search_grid {
                let q = STATE.with(|s| s.borrow().search.query.clone());
                save_recent_search(&q);
            }
            let from_continue = button.get_attribute("data-origin").as_deref() == Some("continue");
            let series_url = button.get_attribute("data-series-url").unwrap_or_default();
            close_sheet();
            search_close_if_open();
            if from_continue && !series_url.is_empty() {
                player::open_episode_from_continue(url, series_url);
            } else {
                player::open_episode(url, None);
            }
        }
        Some("story") => {
            let expanded = try_el("seriesStory")
                .and_then(|e| e.class_list().toggle("expanded").ok())
                .unwrap_or(false);
            button.set_text_content(Some(if expanded {
                "عرض أقل"
            } else {
                "المزيد"
            }));
            let _ = button.set_attribute("aria-expanded", &expanded.to_string());
        }
        Some("download") => {
            let sha = button.get_attribute("data-sha").unwrap_or_default();
            updater::trigger_download(&url, &sha);
        }
        Some("download-backup-file") => {
            let hist = read_records("krmzi_hist");
            let favs = read_records("krmzi_favs");
            let backup = json!({
                "app": "ZOET",
                "version": 4,
                "history": hist,
                "favorites": favs
            });
            let text_val = serde_json::to_string_pretty(&backup)
                .unwrap_or_else(|_| serde_json::to_string(&backup).unwrap_or_default());
            let array = js_sys::Array::new();
            array.push(&JsValue::from_str(&text_val));
            if let Ok(blob) = web_sys::Blob::new_with_str_sequence(&array) {
                if let Ok(blob_url) = web_sys::Url::create_object_url_with_blob(&blob) {
                    if let Ok(a) = document().create_element("a") {
                        let _ = a.set_attribute("href", &blob_url);
                        let _ = a.set_attribute("download", "zoet-backup.json");
                        if let Ok(a_el) = a.dyn_into::<HtmlElement>() {
                            a_el.click();
                        }
                    }
                    Timeout::new(3000, move || {
                        let _ = web_sys::Url::revoke_object_url(&blob_url);
                    })
                    .forget();
                }
            }
            notify("تم تنزيل ملف النسخة الاحتياطية (zoet-backup.json)");
        }
        Some("trigger-import-file") => {
            if let Some(input) = try_el("backupFileInput").and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
                input.click();
            }
        }
        Some("export-backup") => {
            let hist = read_records("krmzi_hist");
            let favs = read_records("krmzi_favs");
            let backup = json!({
                "app": "ZOET",
                "version": 4,
                "history": hist,
                "favorites": favs
            });
            let text_val = serde_json::to_string(&backup).unwrap_or_default();
            if let Some(textarea) = try_el("backupTextarea") {
                let _ = Reflect::set(textarea.as_ref(), &"value".into(), &text_val.clone().into());
            }
            if let Ok(cb) = Reflect::get(window().navigator().as_ref(), &"clipboard".into()) {
                if let Ok(wt) = Reflect::get(&cb, &"writeText".into()) {
                    if let Ok(f) = wt.dyn_into::<js_sys::Function>() {
                        let _ = f.call1(&cb, &text_val.into());
                    }
                }
            }
            notify("تم تجهيز النسخة الاحتياطية ونسخها إلى الحافظة");
        }
        Some("import-backup") => {
            if let Some(textarea) = try_el("backupTextarea") {
                let raw = Reflect::get(textarea.as_ref(), &"value".into())
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_default();
                if let Ok(data) = serde_json::from_str::<Value>(raw.trim()) {
                    if let Some(hist) = data["history"].as_array() {
                        let valid_hist: Vec<Value> = hist
                            .iter()
                            .filter(|v| {
                                v.as_object().is_some_and(|o| {
                                    o.get("url")
                                        .and_then(|u| u.as_str())
                                        .is_some_and(safe_media_ref)
                                })
                            })
                            .take(60)
                            .cloned()
                            .collect();
                        store("krmzi_hist", &serde_json::to_string(&valid_hist).unwrap_or_default());
                        STATE.with(|s| s.borrow_mut().history = valid_hist);
                    }
                    if let Some(favs) = data["favorites"].as_array() {
                        let valid_favs: Vec<Value> = favs
                            .iter()
                            .filter(|v| {
                                v.as_object().is_some_and(|o| {
                                    o.get("url")
                                        .and_then(|u| u.as_str())
                                        .is_some_and(safe_media_ref)
                                })
                            })
                            .cloned()
                            .collect();
                        store("krmzi_favs", &serde_json::to_string(&valid_favs).unwrap_or_default());
                        STATE.with(|s| s.borrow_mut().favorites = valid_favs);
                    }
                    render_library();
                    render_continue_strip();
                    close_sheet();
                    notify("تم استعادة السجل والمفضلة بنجاح");
                } else {
                    notify("صيغة الكود غير صحيحة، يرجى التأكد من نسخه بالكامل");
                }
            }
        }
        Some("season") => {
            if let Some(season) = button.get_attribute("data-season") {
                if let Some(list) = try_el("seriesEpisodeList") {
                    let _ = list.set_attribute("data-season", &season);
                }
                if let Some(tabs) = try_el("sheetSeasonTabs") {
                    if let Ok(buttons) = tabs.query_selector_all("button") {
                        for i in 0..buttons.length() {
                            if let Some(node) =
                                buttons.item(i).and_then(|n| n.dyn_into::<Element>().ok())
                            {
                                let is_active = node == button;
                                let _ = node.class_list().toggle_with_force("active", is_active);
                                let _ = node.set_attribute("aria-selected", &is_active.to_string());
                            }
                        }
                    }
                }
                render_detail_episodes();
                pill::sync_now();
            }
        }
        _ => {}
    }
}

fn search_close_if_open() {
    if is_search_open() {
        search_close();
    }
}

fn open_backup_sheet() {
    open_sheet(
        "النسخ الاحتياطي ونقل البيانات",
        &format!(
            "<div class=\"backup-dialog\">\
                <p class=\"backup-desc\">احفظ سجلك ومفضلتك بدون أي حساب سحابي، وانقلها لأي هاتف أو شاشة ذكية بسهولة.</p>\
                <div class=\"backup-row\">\
                    <button class=\"load-more-btn\" data-action=\"download-backup-file\">{} حفظ كملف نسخة احتياطية (.json)</button>\
                    <button class=\"load-more-btn secondary\" data-action=\"trigger-import-file\">{} استعادة من ملف (.json)</button>\
                </div>\
                <div class=\"backup-divider\" style=\"margin:14px 0;border-top:1px solid rgba(255,255,255,0.08);\"></div>\
                <div class=\"backup-row\">\
                    <button class=\"load-more-btn secondary\" data-action=\"export-backup\">{} نسخ البيانات كرمز نصي للحافظة</button>\
                </div>\
                <div class=\"backup-import-section\">\
                    <label for=\"backupTextarea\">أو ألصق رمز النسخة الاحتياطية يدوياً:</label>\
                    <textarea id=\"backupTextarea\" rows=\"3\" placeholder=\"ألصق كود النسخة الاحتياطية هنا...\"></textarea>\
                    <button class=\"load-more-btn secondary\" data-action=\"import-backup\">{} استعادة من النص</button>\
                </div>\
            </div>",
            icons::IMPORT,
            icons::LAYERS,
            icons::COPY,
            icons::CHECK
        ),
    );
}

fn apply_display() {
    let saved_display = storage("zoet_display").or_else(|| storage("otium_display"));
    let pref = saved_display.as_deref().unwrap_or("auto");
    let auto_tv = pref == "auto"
        && (native_bool("isTelevision")
            || window()
                .navigator()
                .user_agent()
                .unwrap_or_default()
                .contains("Android TV"));
    let tv = pref == "tv" || auto_tv;
    let width = window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(390.);
    let desktop = pref == "desktop";
    let mode_str = if tv {
        "tv"
    } else if desktop || width >= 1024. {
        "desktop"
    } else {
        "mobile"
    };
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("data-display", mode_str);
    }
    let active_pref = saved_display.unwrap_or("auto".into());
    if let Some(select) =
        try_el("displayModeSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        select.set_value(&active_pref);
    }
    if let Ok(pills) = document().query_selector_all("[data-pref-display]") {
        for i in 0..pills.length() {
            if let Some(pill) = pills.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let active =
                    pill.get_attribute("data-pref-display").as_deref() == Some(&active_pref);
                let _ = pill.class_list().toggle_with_force("active", active);
                let _ = pill.set_attribute("aria-pressed", &active.to_string());
            }
        }
    }
    let view = current_view();
    show("catalogueTabs", tv || view == "series" || view == "movies");
    pill::sync_now();
}

fn sync_pref_quality_pills() {
    let mode = storage("krmzi_quality_mode").unwrap_or_default();
    let pref = storage("krmzi_pref_quality").unwrap_or_default();
    let active_q = if mode == "manual" && !pref.is_empty() {
        pref
    } else {
        "auto".into()
    };
    if let Ok(pills) = document().query_selector_all("[data-pref-quality]") {
        for i in 0..pills.length() {
            if let Some(pill_el) = pills.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let is_active =
                    pill_el.get_attribute("data-pref-quality").as_deref() == Some(&active_q);
                let _ = pill_el.class_list().toggle_with_force("active", is_active);
                let _ = pill_el.set_attribute("aria-pressed", &is_active.to_string());
            }
        }
    }
    pill::sync_now();
}

fn native_bool(method: &str) -> bool {
    native_call(method, &[]).as_bool().unwrap_or(false)
}

pub fn native_call(method: &str, args: &[JsValue]) -> JsValue {
    let bridge =
        Reflect::get(window().as_ref(), &"KrmziBridge".into()).unwrap_or(JsValue::UNDEFINED);
    let Some(function) = Reflect::get(&bridge, &method.into())
        .ok()
        .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
    else {
        return JsValue::UNDEFINED;
    };
    let array = js_sys::Array::new();
    for arg in args {
        array.push(arg);
    }
    function
        .apply(&bridge, &array)
        .unwrap_or(JsValue::UNDEFINED)
}

fn back() -> bool {
    if is_sheet_open() {
        close_sheet();
        true
    } else if is_search_open() {
        search_close();
        true
    } else if player::is_open() {
        if player::is_hud_visible() {
            player::hide_hud();
        } else {
            player::close();
        }
        true
    } else {
        false
    }
}

fn keyboard(event: KeyboardEvent) {
    let editable = event
        .target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .is_some_and(|el| {
            el.matches("input,textarea,select,[contenteditable=true]")
                .unwrap_or(false)
        });
    if event.key() == "F11" {
        event.prevent_default();
        toggle_browser_fullscreen();
        return;
    }
    if ["Escape", "BrowserBack", "GoBack"].contains(&event.key().as_str())
        || (event.key() == "Backspace" && !editable)
    {
        if back() {
            event.prevent_default();
            event.stop_immediate_propagation();
            return;
        }
        if event.key() == "Escape" && document().fullscreen_element().is_some() {
            document().exit_fullscreen();
            return;
        }
        return;
    }
    if event.key() == "Tab" && is_sheet_open() {
        if let Some(backdrop) = try_el("sheetBackdrop") {
            if let Ok(nodes) = backdrop.query_selector_all(
                "button,input,select,textarea,a[href],[tabindex]:not([tabindex='-1'])",
            ) {
                let nodes = (0..nodes.length())
                    .filter_map(|i| nodes.item(i)?.dyn_into::<HtmlElement>().ok())
                    .filter(|e| e.offset_height() > 0 && !e.has_attribute("disabled"))
                    .collect::<Vec<_>>();
                if let (Some(first), Some(last)) = (nodes.first(), nodes.last()) {
                    let focused = document().active_element();
                    let outside = !nodes
                        .iter()
                        .any(|node| focused.as_ref() == Some(node.as_ref()));
                    if event.shift_key() && (outside || focused.as_ref() == Some(first.as_ref())) {
                        event.prevent_default();
                        let _ = last.focus();
                    } else if !event.shift_key()
                        && (outside || focused.as_ref() == Some(last.as_ref()))
                    {
                        event.prevent_default();
                        let _ = first.focus();
                    }
                }
            }
        }
    }
    if !player::is_open()
        && ((!editable && event.key() == "/")
            || (event.ctrl_key() && event.key().eq_ignore_ascii_case("k")))
    {
        event.prevent_default();
        if let Some(desk_input) = try_el("desktopSearchInput") {
            if desk_input
                .dyn_into::<HtmlElement>()
                .map(|e| e.offset_height() > 0)
                .unwrap_or(false)
            {
                focus("desktopSearchInput");
                return;
            }
        }
        search_open();
    }
    if !editable && !player::is_open() && event.key() == "?" {
        event.prevent_default();
        open_controls_guide();
        return;
    }
    if is_tv_mode()
        && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].contains(&event.key().as_str())
        && !editable
    {
        tv_nav::remote_focus(&event);
    }
}

fn register_scroll_and_dock() {
    let last_scroll = std::rc::Rc::new(std::cell::Cell::new(0i32));
    let last_scroll_clone = last_scroll.clone();
    on("contentCanvas", "scroll", move |_| {
        if let Some(canvas) = try_el("contentCanvas").and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let scroll_top = canvas.scroll_top();
            let scroll_height = canvas.scroll_height();
            let client_height = canvas.client_height();
            let remaining = scroll_height - scroll_top - client_height;

            let wide = window()
                .inner_width()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(400.);
            if wide < 620.0 {
                let prev = last_scroll_clone.get();
                let view = current_view();
                let in_catalog = view == "series" || view == "movies";
                if !in_catalog || scroll_top < 60 || remaining < 160 || scroll_top - prev < -8 {
                    class("floatingDockWrap", "dock-scroll-hidden", false);
                } else if scroll_top > 140 && scroll_top - prev > 12 {
                    class("floatingDockWrap", "dock-scroll-hidden", true);
                }
                last_scroll_clone.set(scroll_top);
            }

            if scroll_height > client_height + 120 && remaining < 350 {
                let should_load = STATE.with(|state| {
                    let state = state.borrow();
                    (state.view == "series" || state.view == "movies")
                        && state.main.pending == 0
                        && state.main.pages.values().any(|p| p.next.is_some() && !p.failed)
                });
                if should_load {
                    load_listing(false, false);
                }
            }
        }
    });
    on("searchScrollArea", "scroll", |_| {
        if let Some(area) =
            try_el("searchScrollArea").and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let scroll_top = area.scroll_top();
            let scroll_height = area.scroll_height();
            let client_height = area.client_height();
            if scroll_height > client_height + 120 && scroll_height - scroll_top - client_height < 350
            {
                let should_load = STATE.with(|state| {
                    let state = state.borrow();
                    state.search.pending == 0
                        && state
                            .search
                            .pages
                            .values()
                            .any(|p| p.next.is_some() && !p.failed)
                });
                if should_load {
                    load_listing(true, false);
                }
            }
        }
    });
}

pub fn init() {
    if native_call("isNative", &[]).as_bool() != Some(true)
        && window().location().hostname().unwrap_or_default() != "appassets.androidplatform.net"
        && Reflect::has(window().navigator().as_ref(), &"serviceWorker".into()).unwrap_or(false)
    {
        spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(
                window().navigator().service_worker().register("sw.js"),
            )
            .await;
        });
    }
    // Hide broken poster images gracefully instead of showing browser broken-image glyphs.
    let img_err_cb = Closure::<dyn FnMut(Event)>::new(|event: Event| {
        if let Some(el) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) {
            if el.tag_name().eq_ignore_ascii_case("IMG") {
                let _ = el.class_list().add_1("img-broken");
            }
        }
    });
    let _ = document().add_event_listener_with_callback_and_bool(
        "error",
        img_err_cb.as_ref().unchecked_ref(),
        true,
    );
    img_err_cb.forget();
    apply_display();
    text("installedVersionText", &format!("v{}", updater::APP_VERSION));
    on("tabSeries", "click", |_| set_view("series"));
    on("tabMovies", "click", |_| set_view("movies"));
    on("openLibraryBtn", "click", |_| set_view("library"));
    on("brandBtn", "click", |_| set_view("series"));
    on("navCatalogBtn", "click", |_| {
        let was_search = is_search_open();
        if was_search {
            search_close();
        }
        let (curr, last) = STATE.with(|s| {
            let s = s.borrow();
            (s.view.clone(), s.last_catalog_view.clone())
        });
        if !was_search && (curr == "series" || curr == "movies") {
            let opts = web_sys::ScrollToOptions::new();
            opts.set_top(0.0);
            opts.set_behavior(web_sys::ScrollBehavior::Smooth);
            if let Some(canvas) = try_el("contentCanvas") {
                canvas.scroll_to_with_scroll_to_options(&opts);
            }
        } else {
            set_view(&last);
        }
    });
    on("openSettingsBtn", "click", |_| set_view("settings"));
    on("openLibraryNavBtn", "click", |_| set_view("library"));
    on("openSettingsNavBtn", "click", |_| set_view("settings"));
    on("tvLibraryBtn", "click", |_| set_view("library"));
    on("tvSettingsBtn", "click", |_| set_view("settings"));
    on("tvSearchBtn", "click", |_| search_open());
    on("deskTabSeries", "click", |_| set_view("series"));
    on("deskTabMovies", "click", |_| set_view("movies"));
    on("deskTabLibrary", "click", |_| set_view("library"));
    on("deskBrandBtn", "click", |_| set_view("series"));
    on("deskControlsHelpBtn", "click", |_| open_controls_guide());
    on("fullscreenToggleBtn", "click", |_| toggle_browser_fullscreen());
    on("tvFullscreenBtn", "click", |_| toggle_browser_fullscreen());

    on("genreFilterSelect", "change", |_| {
        if let Some(sel) =
            try_el("genreFilterSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            STATE.with(|s| s.borrow_mut().filter.genre = sel.value());
            load_listing(false, true);
        }
    });
    on("sortFilterSelect", "change", |_| {
        if let Some(sel) =
            try_el("sortFilterSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            STATE.with(|s| s.borrow_mut().filter.sort = sel.value());
            load_listing(false, true);
        }
    });
    on("mobileSortSelect", "change", |_| {
        if let Some(sel) =
            try_el("mobileSortSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            STATE.with(|s| s.borrow_mut().filter.sort = sel.value());
            load_listing(false, true);
        }
    });

    // Settings web preferences wiring
    sync_pref_quality_pills();
    if let Some(sel) =
        try_el("prefSubSizeSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        sel.set_value(&storage("zoet_sub_size").unwrap_or_else(|| "medium".into()));
    }
    on("prefSubSizeSelect", "change", |_| {
        if let Some(sel) =
            try_el("prefSubSizeSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            store("zoet_sub_size", &sel.value());
            player::apply_sub_size();
            notify("تم تحديث حجم الترجمة");
        }
    });
    if let Some(sel) =
        try_el("prefSubColorSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        sel.set_value(&storage("zoet_sub_color").unwrap_or_else(|| "yellow".into()));
    }
    on("prefSubColorSelect", "change", |_| {
        if let Some(sel) =
            try_el("prefSubColorSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            let key = sel.value();
            store("zoet_sub_color", &key);
            if let Some((_, _, hex)) = player::SUB_COLORS.iter().find(|(k, _, _)| *k == key) {
                player::apply_sub_color(hex);
            }
            notify("تم تحديث لون الترجمة");
        }
    });
    if let Some(sel) =
        try_el("prefFitSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        sel.set_value(&storage("otium_fit_mode").unwrap_or_else(|| "contain".into()));
    }
    on("prefFitSelect", "change", |_| {
        if let Some(sel) =
            try_el("prefFitSelect").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            player::controls::apply_fit_mode(&sel.value());
        }
    });
    on("settingsClearFavsBtn", "click", |_| {
        STATE.with(|state| state.borrow_mut().favorites.clear());
        store("krmzi_favs", "[]");
        render_library();
        notify("تم مسح المفضلة");
    });

    let sync_desktop_search = |immediate: bool| {
        if let Some(desk_input) =
            try_el("desktopSearchInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            let desk_focused = document()
                .active_element()
                .is_some_and(|e| e.id() == "desktopSearchInput");
            let val = desk_input.value();
            if let Some(overlay_input) =
                try_el("overlaySearchInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                overlay_input.set_value(&val);
            }
            search_open();
            if desk_focused {
                let _ = desk_input.focus();
            }
            schedule_search(immediate);
        }
    };
    on("desktopSearchInput", "input", move |_| sync_desktop_search(false));
    on("desktopSearchInput", "keydown", move |event| {
        let event: KeyboardEvent = event.unchecked_into();
        if event.key() == "Enter" {
            event.prevent_default();
            sync_desktop_search(true);
        }
    });

    on("openSearchBtn", "click", |_| search_open());
    on("closeSearchOverlay", "click", |_| search_close());
    on("clearSearchBtn", "click", |_| {
        for id in ["overlaySearchInput", "desktopSearchInput"] {
            if let Some(input) = try_el(id).and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) {
                input.set_value("");
            }
        }
        schedule_search(false);
        focus("overlaySearchInput");
    });
    on("overlaySearchInput", "input", |_| schedule_search(false));
    on("overlaySearchInput", "keydown", |event| {
        let event: KeyboardEvent = event.unchecked_into();
        match event.key().as_str() {
            "Enter" => {
                event.prevent_default();
                schedule_search(true);
                let wide = window()
                    .inner_width()
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.)
                    >= 1024.;
                if !is_tv_mode() && !wide {
                    if let Some(input) =
                        try_el("overlaySearchInput").and_then(|e| e.dyn_into::<HtmlElement>().ok())
                    {
                        let _ = input.blur();
                    }
                }
            }
            "ArrowDown" if is_tv_mode() => {
                event.prevent_default();
                for sel in [
                    "#searchTypeFilters .search-filter-pill.active",
                    "#searchGrid .series-tile",
                    "#searchRecentList .search-chip",
                    "#searchQuickList .search-chip",
                ] {
                    if let Ok(Some(node)) = document().query_selector(sel) {
                        if let Ok(el) = node.dyn_into::<HtmlElement>() {
                            let _ = el.focus();
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    });
    on("loadMoreSeriesBtn", "click", |_| load_listing(false, false));
    on("loadMoreSearchBtn", "click", |_| load_listing(true, false));
    register_scroll_and_dock();

    on("retryBtn", "click", |_| load_listing(false, false));
    on("closeSheetBtn", "click", |_| close_sheet());
    on("sheetBackdrop", "click", |event| {
        if event.target().as_ref() == try_el("sheetBackdrop").as_ref().map(|e| e.as_ref()) {
            close_sheet();
        }
    });
    on("manualCheckUpdateBtn", "click", |_| updater::check_updates_manual());
    spawn_local(async move {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 4000);
        });
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        updater::check_updates_auto();
    });
    on("backupDataBtn", "click", |_| open_backup_sheet());
    for btn_id in ["clearHistoryBtn", "settingsClearHistoryBtn"] {
        on(btn_id, "click", |_| {
            STATE.with(|state| state.borrow_mut().history.clear());
            store("krmzi_hist", "[]");
            render_continue_strip();
            render_library();
            notify("تم مسح سجل المشاهدة");
        });
    }
    on("displayModeSelect", "change", |_| {
        if let Some(select) = try_el("displayModeSelect")
            .and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
        {
            let val = select.value();
            store("zoet_display", &val);
            store("otium_display", &val);
            if val == "tv" {
                if let Some(root) = document().document_element() {
                    let _ = root.request_fullscreen();
                }
            }
            apply_display();
        }
    });
    on("controlsHelpBtn", "click", |_| open_controls_guide());
    on("backupFileInput", "change", |_| {
        let Some(input) =
            try_el("backupFileInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|f| f.item(0)) else {
            return;
        };
        let Ok(reader) = web_sys::FileReader::new() else {
            return;
        };
        let r = reader.clone();
        let onload = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            if let Some(text) = r.result().ok().and_then(|v| v.as_string()) {
                if let Ok(data) = serde_json::from_str::<Value>(&text) {
                    if let Some(hist) = data["history"].as_array() {
                        let valid_hist: Vec<Value> = hist
                            .iter()
                            .filter(|v| {
                                v.as_object().is_some_and(|o| {
                                    o.get("url")
                                        .and_then(|u| u.as_str())
                                        .is_some_and(safe_media_ref)
                                })
                            })
                            .take(60)
                            .cloned()
                            .collect();
                        store("krmzi_hist", &serde_json::to_string(&valid_hist).unwrap_or_default());
                        STATE.with(|s| s.borrow_mut().history = valid_hist);
                    }
                    if let Some(favs) = data["favorites"].as_array() {
                        let valid_favs: Vec<Value> = favs
                            .iter()
                            .filter(|v| {
                                v.as_object().is_some_and(|o| {
                                    o.get("url")
                                        .and_then(|u| u.as_str())
                                        .is_some_and(safe_media_ref)
                                })
                            })
                            .cloned()
                            .collect();
                        store("krmzi_favs", &serde_json::to_string(&valid_favs).unwrap_or_default());
                        STATE.with(|s| s.borrow_mut().favorites = valid_favs);
                    }
                    render_library();
                    render_continue_strip();
                    close_sheet();
                    notify("تمت استعادة السجل والمفضلة بنجاح من الملف");
                    return;
                }
            }
            notify("الملف المحدد ليس نسخة احتياطية صالحة لـ ZOET");
        });
        reader.set_onload(Some(onload.as_ref().unchecked_ref()));
        onload.forget();
        let _ = reader.read_as_text(&file);
        input.set_value("");
    });

    if try_el("webServerSettingsRow").is_some() {
        if !native_bool("isNative") {
            show("webServerSettingsRow", true);
        }
        if let Some(saved) = storage("zoet_server_url").or_else(|| storage("otium_server_url")) {
            if let Some(input) =
                try_el("serverUrlInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                input.set_value(&saved);
            }
        }
        on("saveServerBtn", "click", |_| {
            if let Some(input) =
                try_el("serverUrlInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                let val = input.value().trim().trim_end_matches('/').to_string();
                if !val.is_empty() && !val.starts_with("http://") && !val.starts_with("https://") {
                    text("serverStatusMsg", "يجب أن يبدأ الرابط بـ https:// أو http://");
                    notify("رابط الخادم غير صالح");
                    return;
                }
                store("zoet_server_url", &val);
                store("otium_server_url", &val);
                text(
                    "serverStatusMsg",
                    if val.is_empty() {
                        "تم إلغاء الخادم المخصص (الوضع الافتراضي)"
                    } else {
                        "تم حفظ رابط الخادم وتطبيقه بنجاح"
                    },
                );
                notify("تم حفظ إعدادات خادم الاتصال");
                load_listing(false, true);
            }
        });
        on("testServerBtn", "click", |_| {
            if let Some(input) =
                try_el("serverUrlInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                let val = input.value().trim().trim_end_matches('/').to_string();
                if val.is_empty() {
                    text("serverStatusMsg", "يرجى إدخال رابط خادم أولاً");
                    return;
                }
                if !val.starts_with("http://") && !val.starts_with("https://") {
                    text("serverStatusMsg", "يجب أن يبدأ الرابط بـ https:// أو http://");
                    return;
                }
                text("serverStatusMsg", "جاري فحص الاتصال بالخادم...");
                let test_url = format!("{val}/api/health");
                spawn_local(async move {
                    match api::request_json(&test_url, None).await {
                        Ok(data) => {
                            let eng = data["engine"].as_str().unwrap_or("ok");
                            text(
                                "serverStatusMsg",
                                &format!("الاتصال ناجح! محرك الخادم: {eng}"),
                            );
                        }
                        Err(err) => {
                            text("serverStatusMsg", &format!("تعذر الاتصال بالخادم: {err}"));
                        }
                    }
                });
            }
        });
    }

    listen(document().as_ref(), "click", click);
    listen(document().as_ref(), "input", |event| {
        if event
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .is_some_and(|e| e.id() == "sheetEpisodeSearch")
        {
            render_detail_episodes();
        }
    });
    listen(document().as_ref(), "keydown", |event| {
        keyboard(event.unchecked_into())
    });
    listen(window().as_ref(), "resize", |_| apply_display());

    for (name, kind) in [
        ("krmziClosePlayer", 0),
        ("krmziCloseSheet", 1),
        ("krmziCloseSearch", 2),
        ("zoetClosePlayer", 0),
        ("zoetCloseSheet", 1),
        ("zoetCloseSearch", 2),
    ] {
        let closure = Closure::wrap(Box::new(move || match kind {
            0 => player::close(),
            1 => close_sheet(),
            _ => search_close(),
        }) as Box<dyn FnMut()>);
        let _ = Reflect::set(window().as_ref(), &name.into(), closure.as_ref());
        closure.forget();
    }
    for (name, kind) in [
        ("krmziIsPlayerOpen", 0),
        ("krmziIsSheetOpen", 1),
        ("krmziIsSearchOpen", 2),
        ("zoetIsPlayerOpen", 0),
        ("zoetIsSheetOpen", 1),
        ("zoetIsSearchOpen", 2),
    ] {
        let closure = Closure::wrap(Box::new(move || match kind {
            0 => player::is_open(),
            1 => is_sheet_open(),
            _ => is_search_open(),
        }) as Box<dyn FnMut() -> bool>);
        let _ = Reflect::set(window().as_ref(), &name.into(), closure.as_ref());
        closure.forget();
    }
    for name in ["krmziHandleBack", "zoetHandleBack"] {
        let closure = Closure::wrap(Box::new(move || {
            if is_sheet_open() {
                close_sheet();
                return true;
            }
            if player::is_open() {
                if player::is_hud_visible() {
                    player::hide_hud();
                    return true;
                }
                player::close();
                return true;
            }
            if is_search_open() {
                search_close();
                return true;
            }
            if current_view() != "series" {
                set_view("series");
                return true;
            }
            false
        }) as Box<dyn FnMut() -> bool>);
        let _ = Reflect::set(window().as_ref(), &name.into(), closure.as_ref());
        closure.forget();
    }
    for name in ["krmziTogglePlayer", "zoetTogglePlayer"] {
        let closure = Closure::wrap(Box::new(move || {
            if player::is_open() {
                player::toggle();
            }
        }) as Box<dyn FnMut()>);
        let _ = Reflect::set(window().as_ref(), &name.into(), closure.as_ref());
        closure.forget();
    }
    let set_playing_cb = Closure::wrap(Box::new(move |playing: bool| {
        if player::is_open() {
            player::set_playing(playing);
        }
    }) as Box<dyn FnMut(bool)>);
    let _ = Reflect::set(window().as_ref(), &"zoetSetPlaying".into(), set_playing_cb.as_ref());
    set_playing_cb.forget();
    for name in ["krmziSeekPlayer", "zoetSeekPlayer"] {
        let closure = Closure::wrap(Box::new(move |secs: f64| {
            if player::is_open() {
                player::seek(secs);
            }
        }) as Box<dyn FnMut(f64)>);
        let _ = Reflect::set(window().as_ref(), &name.into(), closure.as_ref());
        closure.forget();
    }
    show("bootStatus", false);
    set_view("series");
    load_categories();
    if let Ok(search) = window().location().search() {
        if let Ok(params) = web_sys::UrlSearchParams::new_with_str(&search) {
            if let Some(watch_url) = params
                .get("watch")
                .filter(|u| !u.is_empty() && safe_media_ref(u))
            {
                player::open_episode(watch_url, None);
            } else if let Some(series_url) = params
                .get("series")
                .filter(|u| !u.is_empty() && safe_media_ref(u))
            {
                open_series(series_url);
            }
        }
    }
}
