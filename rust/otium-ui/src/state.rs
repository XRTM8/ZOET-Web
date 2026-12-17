//! Application state, grouped watch history, favorites, and catalog filters.

use crate::{catalogue, dom::*, search};
use gloo_timers::callback::Timeout;
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashMap};
use web_sys::{AbortController, HtmlElement};

#[derive(Default)]
pub struct Page {
    pub items: Vec<Value>,
    pub next: Option<u32>,
    pub failed: bool,
}

#[derive(Default)]
pub struct Listing {
    pub pages: HashMap<String, Page>,
    pub generation: u64,
    pub pending: usize,
    pub abort: Option<AbortController>,
    pub query: String,
    pub needs_refresh: bool,
    pub auto_expanded: bool,
}

#[derive(Clone, Default)]
pub struct CatalogFilter {
    pub edition: String, // "all", "original", "dubbed"
    pub genre: String,   // "all" or genre name
    pub sort: String,    // "latest", "rating", "year"
}

pub struct State {
    pub view: String,
    pub last_catalog_view: String,
    pub main: Listing,
    pub search: Listing,
    pub series: Vec<Value>,
    pub context: Value,
    pub history: Vec<Value>,
    pub favorites: Vec<Value>,
    pub recent_searches: Vec<String>,
    pub search_kind: String,
    pub filter: CatalogFilter,
    pub sheet_generation: u64,
    pub sheet_origin: Option<HtmlElement>,
    pub search_timer: Option<Timeout>,
    pub history_saved: f64,
    pub library_mode: String,
    pub cinemana_available: Option<bool>,
    pub preferred_season: Option<String>,
    pub focus_memory: HashMap<String, String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            view: "series".into(),
            last_catalog_view: "series".into(),
            main: Listing::default(),
            search: Listing::default(),
            series: vec![],
            context: Value::Null,
            history: read_records("krmzi_hist"),
            favorites: read_records("krmzi_favs"),
            recent_searches: read_string_list("zoet_recent_searches"),
            search_kind: "all".into(),
            filter: CatalogFilter {
                edition: "all".into(),
                genre: "all".into(),
                sort: "latest".into(),
            },
            sheet_generation: 0,
            sheet_origin: None,
            search_timer: None,
            history_saved: 0.,
            library_mode: "hist".into(),
            cinemana_available: None,
            preferred_season: None,
            focus_memory: HashMap::new(),
        }
    }
}

thread_local! {
    pub static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn read_records(key: &str) -> Vec<Value> {
    storage(key)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn read_string_list(key: &str) -> Vec<String> {
    storage(key)
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .take(8)
        .collect()
}

pub fn save_recent_search(raw: &str) {
    let trimmed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() < 2 {
        return;
    }
    let trimmed_norm = search::normalize_text(&trimmed);
    let updated = STATE.with(|state| {
        let mut state = state.borrow_mut();
        state
            .recent_searches
            .retain(|item| search::normalize_text(item) != trimmed_norm);
        state.recent_searches.insert(0, trimmed);
        state.recent_searches.truncate(8);
        state.recent_searches.clone()
    });
    if let Ok(json_str) = serde_json::to_string(&updated) {
        store("zoet_recent_searches", &json_str);
    }
}

pub fn clear_recent_searches() {
    STATE.with(|state| state.borrow_mut().recent_searches.clear());
    store("zoet_recent_searches", "[]");
}

pub fn stored_item(item: &Value) -> Value {
    let mut record = json!({});
    for key in [
        "url",
        "title",
        "seriesTitle",
        "seriesUrl",
        "episodeNum",
        "season",
        "source",
        "mediaType",
        "aliases",
        "year",
        "rating",
        "edition",
    ] {
        if !item[key].is_null() {
            record[key] = item[key].clone();
        }
    }
    let is_series = s(item, "type") == "series" && s(item, "episodeNum").is_empty();
    record["type"] = json!(if is_series { "series" } else { "episode" });
    let art = ["artwork", "poster", "thumbnail", "imgObjUrl"]
        .iter()
        .map(|k| s(item, k))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    if !art.is_empty() {
        record["thumbnail"] = json!(art);
        record["artwork"] = json!(art);
    }
    record
}

/// Groups watch history by series (`seriesUrl`) so watching 50 episodes of one show
/// never evicts other shows from the 60-slot history or clutters the library grid.
pub fn upsert_history(item: &Value, time: f64, duration: f64) {
    if time < 1. || !time.is_finite() || !duration.is_finite() {
        return;
    }
    let now = js_sys::Date::now();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.history_saved = now;
        let mut record = stored_item(item);
        record["currentTime"] = json!(time);
        record["duration"] = json!(duration);
        record["timestamp"] = json!(now);
        if duration > 10. {
            record["progressPct"] = json!(((time / duration) * 100.).clamp(1., 100.).round() as u32);
        }
        let url = s(item, "url");
        let series_url = s(item, "seriesUrl");
        let is_movie = s(item, "mediaType") == "movie" || series_url.is_empty();

        // Keep per-episode progress map in record or retain same-series entries?
        // Retain exact URL AND if same series, keep only the latest episode in main list,
        // while also storing recent episode URLs for watched indicators.
        let mut watched_eps = state
            .history
            .iter()
            .find(|v| !series_url.is_empty() && s(v, "seriesUrl") == series_url)
            .and_then(|v| v["watchedEpisodes"].as_object().cloned())
            .unwrap_or_default();
        if !is_movie && !url.is_empty() {
            watched_eps.insert(
                url.clone(),
                json!({
                    "currentTime": time,
                    "duration": duration,
                    "pct": ((time / duration.max(1.)) * 100.).clamp(0., 100.).round() as u32
                }),
            );
        }
        if !watched_eps.is_empty() {
            record["watchedEpisodes"] = Value::Object(watched_eps);
        }

        state.history.retain(|v| {
            let vu = s(v, "url");
            let vs = s(v, "seriesUrl");
            vu != url && (is_movie || vs.is_empty() || vs != series_url)
        });
        state.history.insert(0, record);
        state.history.truncate(60);
        store(
            "krmzi_hist",
            &serde_json::to_string(&state.history).unwrap_or_default(),
        );
    });
}

pub fn episode_progress_pct(ep_url: &str, series_url: &str) -> Option<u32> {
    STATE.with(|state| {
        let st = state.borrow();
        for h in &st.history {
            if s(h, "url") == ep_url {
                let d = h["duration"].as_f64().unwrap_or(0.);
                let t = h["currentTime"].as_f64().unwrap_or(0.);
                if d > 10. {
                    return Some(((t / d) * 100.).clamp(2., 100.).round() as u32);
                }
            }
            if !series_url.is_empty() && s(h, "seriesUrl") == series_url {
                if let Some(pct) = h["watchedEpisodes"][ep_url]["pct"].as_u64() {
                    return Some((pct as u32).clamp(2, 100));
                }
            }
        }
        None
    })
}

pub fn apply_catalog_filters(items: Vec<Value>, filter: &CatalogFilter) -> Vec<Value> {
    let mut filtered: Vec<Value> = items
        .into_iter()
        .filter(|item| {
            if filter.edition != "all" && catalogue::edition(item) != filter.edition {
                return false;
            }
            if filter.genre != "all" {
                let matches_genre = item["genres"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|g| g.as_str() == Some(&filter.genre)));
                if !matches_genre {
                    return false;
                }
            }
            true
        })
        .collect();

    match filter.sort.as_str() {
        "rating" => {
            filtered.sort_by(|a, b| {
                let ra = s(a, "rating").parse::<f64>().unwrap_or(0.0);
                let rb = s(b, "rating").parse::<f64>().unwrap_or(0.0);
                rb.total_cmp(&ra)
            });
        }
        "year" => {
            filtered.sort_by(|a, b| {
                let ya = s(a, "year").parse::<u32>().unwrap_or(0);
                let yb = s(b, "year").parse::<u32>().unwrap_or(0);
                yb.cmp(&ya)
            });
        }
        _ => {}
    }
    filtered
}
