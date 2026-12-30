//! Modular video player state, HLS orchestration, and playback lifecycle.

pub mod controls;
pub mod hls;
pub mod sheets;

use crate::{api, app, catalogue, dom::*, icons, subtitles};
use gloo_timers::callback::{Interval, Timeout};
use js_sys::{Array, Function, Reflect};
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{AbortController, HtmlVideoElement, TextTrackKind, TextTrackMode};

pub const FILTERS: [(&str, &str, &str); 4] = [
    ("normal", "عادي", "none"),
    ("anime", "أنمي مشرق", "contrast(1.12) saturate(1.28) brightness(1.04)"),
    ("cinema", "سينما ليلي", "contrast(1.08) brightness(0.92) saturate(1.05)"),
    ("shadow", "مُعادل المشاهد المظلمة", "contrast(1.02) brightness(1.15) saturate(1.02)"),
];

pub const SUB_COLORS: [(&str, &str, &str); 5] = [
    ("yellow", "أصفر كلاسيكي", "#ffd700"),
    ("white", "أبيض ناصع", "#ffffff"),
    ("cyan", "سماوي هادئ", "#38bdf8"),
    ("green", "أخضر فاتح", "#39ff14"),
    ("amber", "كهرماني دافئ", "#ffbf00"),
];

#[derive(Clone, Debug)]
pub struct PlaybackSnapshot {
    pub time: f64,
    pub paused: bool,
    pub rate: f64,
    pub volume: f64,
    pub muted: bool,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            time: 0.,
            paused: false,
            rate: 1.,
            volume: 1.,
            muted: false,
        }
    }
}

#[derive(Clone)]
pub struct Restore {
    pub episode: Value,
    pub series: Value,
    pub episodes: Vec<Value>,
    pub settings: PlaybackSnapshot,
    pub stream_index: usize,
}

#[derive(Clone, Default)]
pub struct Gesture {
    pub x: f64,
    pub y: f64,
    pub at: f64,
    pub moved: bool,
    pub hold: bool,
    pub previous_rate: f64,
}

pub struct Player {
    pub session: u64,
    pub attempt: u64,
    pub active_url: String,
    pub episode: Option<Value>,
    pub series: Value,
    pub episodes: Vec<Value>,
    pub controller: Option<AbortController>,
    pub switching: Option<AbortController>,
    pub switch_generation: u64,
    pub queue: Vec<usize>,
    pub position: usize,
    pub stream_index: usize,
    pub settings: PlaybackSnapshot,
    pub started: f64,
    pub advanced: f64,
    pub last_time: f64,
    pub last_buffer: f64,
    pub ready: bool,
    pub metadata: bool,
    pub refreshed: bool,
    pub rollback: Option<Restore>,
    pub hls: Option<hls::HlsSession>,
    pub watchdog: Option<Interval>,
    pub hud: Option<Timeout>,
    pub pill: Option<Timeout>,
    pub hold: Option<Timeout>,
    pub tap_timer: Option<Timeout>,
    pub unlock_timer: Option<Timeout>,
    pub gesture: Gesture,
    pub last_tap: f64,
    pub last_save: f64,
    pub next_deadline: Option<f64>,
    pub next_cancelled: bool,
    pub season: String,
    pub sub_offset: f64,
    pub locked: bool,
    pub intro_ranges: Vec<(f64, f64)>,
    pub thumb_sheets: Vec<Value>,
    pub return_to_series_url: Option<String>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            session: 0,
            attempt: 0,
            active_url: String::new(),
            episode: None,
            series: Value::Null,
            episodes: vec![],
            controller: None,
            switching: None,
            switch_generation: 0,
            queue: vec![],
            position: 0,
            stream_index: 0,
            settings: PlaybackSnapshot::default(),
            started: 0.,
            advanced: 0.,
            last_time: 0.,
            last_buffer: 0.,
            ready: false,
            metadata: false,
            refreshed: false,
            rollback: None,
            hls: None,
            watchdog: None,
            hud: None,
            pill: None,
            hold: None,
            tap_timer: None,
            unlock_timer: None,
            gesture: Gesture::default(),
            last_tap: 0.,
            last_save: 0.,
            next_deadline: None,
            next_cancelled: false,
            season: "1".into(),
            sub_offset: 0.,
            locked: false,
            intro_ranges: vec![],
            thumb_sheets: vec![],
            return_to_series_url: None,
        }
    }
}

thread_local! {
    pub static STATE: RefCell<Player> = RefCell::new(Player::default());
}

pub fn video() -> HtmlVideoElement {
    el("nativePlayer").unchecked_into()
}

pub fn now() -> f64 {
    js_sys::Date::now()
}

pub fn rows(v: &Value, key: &str) -> Vec<Value> {
    v[key].as_array().cloned().unwrap_or_default()
}

pub fn style(id: &str, key: &str, value: &str) {
    if let Some(node) = try_el(id) {
        let _ = node
            .unchecked_into::<web_sys::HtmlElement>()
            .style()
            .set_property(key, value);
    }
}

pub fn call(
    target: &wasm_bindgen::JsValue,
    name: &str,
    args: &Array,
) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
    let f = Reflect::get(target, &wasm_bindgen::JsValue::from_str(name))?.dyn_into::<Function>()?;
    f.apply(target, args)
}

pub fn args(values: &[wasm_bindgen::JsValue]) -> Array {
    values.iter().cloned().collect()
}

pub fn bridge(method: &str, value: wasm_bindgen::JsValue) {
    if let Ok(target) = Reflect::get(window().as_ref(), &"KrmziBridge".into()) {
        let _ = call(&target, method, &args(&[value]));
    }
}

fn bridge_metadata(title: &str, series: &str) {
    if let Ok(target) = Reflect::get(window().as_ref(), &"KrmziBridge".into()) {
        let _ = call(
            &target,
            "updateMediaMetadata",
            &args(&[title.into(), series.into()]),
        );
    }
}

pub fn current(session: u64, attempt: u64) -> bool {
    STATE.with(|c| {
        let p = c.borrow();
        p.session == session && p.attempt == attempt
    }) && is_open()
}

pub fn is_open() -> bool {
    !is_hidden("mobilePlayer")
}

pub fn current_episode() -> Option<Value> {
    STATE.with(|c| c.borrow().episode.clone())
}

pub fn episode_identity() -> Option<Value> {
    if let Some(episode) = current_episode() {
        return Some(episode);
    }
    let url = STATE.with(|c| c.borrow().active_url.clone());
    if url.is_empty() {
        return None;
    }
    let mut context = app::episode_context(&url);
    if !context.is_object() {
        context = json!({});
    }
    context["url"] = Value::String(url);
    Some(context)
}

pub fn snapshot() -> PlaybackSnapshot {
    let v = video();
    PlaybackSnapshot {
        time: v.current_time().max(0.),
        paused: v.paused(),
        rate: v.playback_rate(),
        volume: v.volume(),
        muted: v.muted(),
    }
}

pub fn restore_point() -> Option<Restore> {
    let settings = snapshot();
    STATE.with(|c| {
        let p = c.borrow();
        Some(Restore {
            episode: p.episode.clone()?,
            series: p.series.clone(),
            episodes: p.episodes.clone(),
            settings,
            stream_index: p.stream_index,
        })
    })
}

pub fn cancel_switch() {
    let controller = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.switch_generation += 1;
        p.switching.take()
    });
    if let Some(controller) = controller {
        controller.abort();
    }
}

pub fn sheet_closed() {
    cancel_switch();
}

fn release_media() {
    hls::stop_hls();
    let v = video();
    if let Ok(tracks) = v.query_selector_all("track") {
        for i in 0..tracks.length() {
            if let Some(n) = tracks.item(i) {
                let _ = v.remove_child(&n);
            }
        }
    }
    subtitles::revoke_all_blob_urls();
    let _ = v.pause();
    let _ = v.remove_attribute("src");
    let _ = v.remove_attribute("poster");
    v.load();
    show("nativePlayer", false);
    show("embedPlayer", false);
    class("mobilePlayer", "embed-mode", false);
    class("mobilePlayer", "video-playing", false);
}

pub fn loading(message: &str) {
    html(
        "playerSpinner",
        &format!(
            "<div class=\"spinner-ring\"></div><p class=\"player-load-status\" role=\"status\">{}</p>",
            esc(message)
        ),
    );
    class("mobilePlayer", "player-loading", true);
    class("mobilePlayer", "player-error", false);
    show("playerSpinner", true);
}

pub fn error(message: &str) {
    html(
        "playerSpinner",
        &format!(
            "<p class=\"player-message\" role=\"status\">{}</p>\
            <div class=\"player-retry-actions\">\
              <button class=\"player-retry-btn\" data-player-action=\"retry\">إعادة المحاولة</button>\
              <button class=\"player-retry-btn\" data-player-action=\"sources\">خيارات المصدر</button>\
            </div>",
            esc(message)
        ),
    );
    class("mobilePlayer", "player-loading", true);
    class("mobilePlayer", "player-error", true);
    show("playerSpinner", true);
    show_hud(false);
}

pub fn art(item: &Value) -> String {
    for key in ["artwork", "poster", "thumbnail"] {
        let value = s(item, key);
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
}

pub fn backdrop(url: &str) {
    let clean = safe_url(url);
    style(
        "playerBackdrop",
        "background-image",
        &if clean.is_empty() {
            "none".into()
        } else {
            format!("url({})", serde_json::to_string(&clean).unwrap_or_default())
        },
    );
}

pub fn title_ui(episode: &Value) {
    let ep_title = s(episode, "title");
    let series_title = s(episode, "seriesTitle");
    let is_movie = catalogue::is_movie(episode);
    class("mobilePlayer", "is-movie", is_movie);
    let main_title = if !series_title.is_empty() {
        catalogue::clean_title(&series_title)
    } else {
        catalogue::clean_title(&ep_title)
    };
    let sub_title = if is_movie {
        String::new()
    } else {
        let season_str = catalogue::season(episode);
        let ep_num_str = catalogue::episode_number(episode);
        let season_val = season_str.parse::<usize>().unwrap_or(1);
        if !ep_num_str.is_empty() {
            format!("S{season_val} · E{ep_num_str}")
        } else {
            let clean_ep = catalogue::clean_title(&ep_title);
            if clean_ep != main_title && !clean_ep.is_empty() {
                clean_ep
                    .strip_prefix(&main_title)
                    .map(|s| s.trim_start_matches([' ', '-', '·', ':']))
                    .unwrap_or(&clean_ep)
                    .trim()
                    .to_owned()
            } else {
                String::new()
            }
        }
    };

    text("hudEpTitle", &main_title);
    if sub_title.is_empty() {
        text("hudSeriesTitle", "");
        show("hudSeriesTitle", false);
    } else {
        text("hudSeriesTitle", &sub_title);
        show("hudSeriesTitle", true);
    }
    let full_meta = format!("{main_title} - {sub_title}");
    bridge_metadata(
        if sub_title.is_empty() {
            &main_title
        } else {
            &full_meta
        },
        &main_title,
    );
    html(
        "playerFavBtn",
        if app::is_favorite(episode) {
            icons::HEART_SOLID
        } else {
            icons::HEART_OUTLINE
        },
    );
    if let Some(btn) = try_el("playerFavBtn") {
        let _ = btn.set_attribute(
            "aria-pressed",
            if app::is_favorite(episode) {
                "true"
            } else {
                "false"
            },
        );
    }
}

pub fn attach_subtitles(episode: &Value) {
    let v = video();
    if let Ok(tracks) = v.query_selector_all("track") {
        for i in 0..tracks.length() {
            if let Some(n) = tracks.item(i) {
                let _ = v.remove_child(&n);
            }
        }
    }
    let tracks = rows(episode, "subtitles");
    show("toggleSubtitlesBtn", !tracks.is_empty());
    for track in tracks {
        if let Ok(node) = document().create_element("track") {
            let _ = node.set_attribute("kind", "subtitles");
            let _ = node.set_attribute("label", &s(&track, "label"));
            let _ = node.set_attribute("srclang", &s(&track, "lang"));
            let url = api::resolve_api_url(&format!(
                "/api/cinemana/subtitle?url={}",
                js_sys::encode_uri_component(&s(&track, "url"))
            ));
            let _ = node.set_attribute("src", &url);
            if s(&track, "lang") == "ar" {
                let _ = node.set_attribute("default", "");
            }
            let _ = v.append_child(&node);
        }
    }
    sync_tool_states();
}

pub fn open_episode(url: String, resume: Option<PlaybackSnapshot>) {
    open(url, resume, false);
}

pub fn open_episode_from_continue(url: String, series_url: String) {
    open(url, None, false);
    if !series_url.is_empty() {
        STATE.with(|c| c.borrow_mut().return_to_series_url = Some(series_url));
    }
}

pub fn open(url: String, resume: Option<PlaybackSnapshot>, fresh: bool) {
    if url.is_empty() {
        return;
    }
    save_history(true);
    cancel_switch();
    let context = app::episode_context(&url);
    let resume = resume.unwrap_or_else(|| {
        let time = context["currentTime"]
            .as_f64()
            .filter(|t| *t > 10.)
            .unwrap_or(0.);
        PlaybackSnapshot {
            time,
            volume: video().volume(),
            muted: video().muted(),
            ..Default::default()
        }
    });
    let controller = AbortController::new().ok();
    let session = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if let Some(previous) = p.controller.take() {
            previous.abort();
        }
        p.session += 1;
        p.attempt += 1;
        p.active_url = url.clone();
        p.controller = controller.clone();
        p.episode = None;
        p.episodes.clear();
        p.queue.clear();
        p.series = Value::Null;
        p.rollback = None;
        p.refreshed = fresh;
        p.settings = resume.clone();
        p.next_deadline = None;
        p.next_cancelled = false;
        p.sub_offset = 0.;
        p.locked = false;
        p.unlock_timer = None;
        p.intro_ranges.clear();
        p.thumb_sheets.clear();
        p.return_to_series_url = None;
        p.session
    });
    let initial_is_movie = catalogue::is_movie(&context);
    class("mobilePlayer", "is-movie", initial_is_movie);
    class("mobilePlayer", "touch-locked", false);
    show("unlockTouchBtn", false);
    release_media();
    if let Some(frame) = try_el("appFrame") {
        frame.set_scroll_top(0);
    }
    show("mobilePlayer", true);
    sync_tool_states();
    show("autoNextCard", false);
    show("skipIntroBtn", false);
    html("drawerEpisodesCarousel", "");
    text("drawerCount", if initial_is_movie { "" } else { "جاري جلب الحلقات…" });
    backdrop(&art(&context));
    let ep_title = s(&context, "title");
    let series_title = s(&context, "seriesTitle");
    text("hudEpTitle", &ep_title);
    text("hudSeriesTitle", &series_title);
    bridge_metadata(&ep_title, &series_title);
    loading(if initial_is_movie { "جاري تجهيز الفيلم…" } else { "جاري تجهيز الحلقة…" });
    show_hud(false);
    focus("centerPlay");
    spawn_local(async move {
        let mut params = vec![("url", url.clone())];
        if fresh {
            params.push(("fresh", "1".into()));
        }
        let signal = controller.as_ref().map(|c| c.signal());
        let result =
            api::call_with_signal("/api/episode/detail", &params, None, signal.as_ref()).await;
        if STATE.with(|c| c.borrow().session != session)
            || signal.as_ref().is_some_and(|s| s.aborted())
        {
            return;
        }
        match result {
            Ok(mut episode) if episode["error"].is_null() && episode["isSuccess"] != false => {
                if s(&episode, "artwork").is_empty() {
                    episode["artwork"] = Value::String(art(&context));
                }
                let intros: Vec<(f64, f64)> = episode["introRanges"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|r| Some((r["start"].as_f64()?, r["end"].as_f64()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                let is_movie = catalogue::is_movie(&context)
                    || catalogue::is_movie(&episode)
                    || s(&episode, "seriesUrl").is_empty();
                STATE.with(|c| {
                    let mut p = c.borrow_mut();
                    p.episode = Some(episode.clone());
                    p.intro_ranges = intros;
                    p.controller = None;
                });
                class("mobilePlayer", "is-movie", is_movie);
                title_ui(&episode);
                attach_subtitles(&episode);
                backdrop(&art(&episode));
                if let Some(video_id) = url.strip_prefix("cinemana:") {
                    let vid = video_id.to_owned();
                    let thumb_signal = controller.as_ref().map(|c| c.signal());
                    spawn_local(async move {
                        if let Ok(data) = api::call_with_signal(
                            "/api/thumbnails",
                            &[("id", vid)],
                            None,
                            thumb_signal.as_ref(),
                        )
                        .await
                        {
                            if STATE.with(|c| c.borrow().session == session) {
                                if let Some(sheets) = data["sheets"].as_array() {
                                    STATE.with(|c| c.borrow_mut().thumb_sheets = sheets.clone());
                                }
                            }
                        }
                    });
                }
                if !rows(&episode, "directStreams").is_empty() {
                    play_direct(None, resume, false);
                } else {
                    error("روابط المشاهدة غير متاحة حالياً.");
                }
                let series_url = s(&episode, "seriesUrl");
                if !is_movie && !series_url.is_empty() {
                    sheets::load_drawer(series_url, session);
                } else {
                    text("drawerCount", "");
                    show("drawerEpisodeTools", false);
                    html("drawerEpisodesCarousel", "");
                    let target_ed = if catalogue::edition(&episode) == "dubbed" {
                        "original"
                    } else {
                        "dubbed"
                    };
                    sheets::proactive_resolve_player_counterpart(episode.clone(), target_ed, session);
                }
            }
            _ => error("سينمانا غير متاح على اتصالك الحالي. تحقق من الشبكة وأعد المحاولة."),
        }
    });
}

pub fn quality_height(stream: &Value) -> u32 {
    if let Some(h) = stream["height"].as_u64() {
        if h > 0 {
            return h as u32;
        }
    }
    let q = s(stream, "quality").to_ascii_lowercase();
    if q.contains("4k") || q.contains("uhd") || q.contains("2160") {
        return 2160;
    }
    if q.contains("1440") || q.contains("2k") {
        return 1440;
    }
    q.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

pub fn format_rate(rate: f64) -> String {
    if (rate - rate.round()).abs() < 0.01 {
        format!("{:.0}×", rate)
    } else {
        format!("{rate}×")
    }
}

pub fn format_resolution_label(stream: &Value) -> String {
    let raw = s(stream, "quality");
    let lower = raw.to_ascii_lowercase();
    if lower == "4k" || lower.contains("2160") || lower.contains("uhd") {
        return "4K".into();
    }
    let h = quality_height(stream);
    match h {
        2160 => "4K".into(),
        0 => {
            if !raw.is_empty() {
                raw
            } else {
                "تلقائي".into()
            }
        }
        _ => format!("{h}p"),
    }
}

fn initial_index(streams: &[Value]) -> usize {
    if storage("krmzi_quality_mode").as_deref() == Some("manual") {
        if let Some(pref) = storage("krmzi_pref_quality") {
            let target_h = pref
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0);
            if target_h > 0 {
                if let Some(index) = streams
                    .iter()
                    .position(|s| quality_height(s) == target_h && s["type"] != "hls")
                {
                    return index;
                }
            }
            if let Some(index) = streams
                .iter()
                .position(|stream| s(stream, "quality") == pref && stream["type"] != "hls")
            {
                return index;
            }
        }
    }
    if let Some(index) = streams.iter().position(|s| s["type"] == "hls") {
        return index;
    }
    streams
        .iter()
        .enumerate()
        .filter(|(_, s)| quality_height(s) <= 720 && quality_height(s) > 0)
        .max_by_key(|(_, s)| quality_height(s))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub fn play_direct(index: Option<usize>, settings: PlaybackSnapshot, transaction: bool) {
    let streams = current_episode()
        .map(|e| rows(&e, "directStreams"))
        .unwrap_or_default();
    if streams.is_empty() {
        return fail_final();
    }
    let index = index
        .unwrap_or_else(|| initial_index(&streams))
        .min(streams.len() - 1);
    let old = if transaction { restore_point() } else { None };
    let mut rest: Vec<usize> = (0..streams.len())
        .filter(|i| *i != index && streams[*i]["type"] != "hls")
        .collect();
    let height = quality_height(&streams[index]);
    rest.sort_by_key(|i| {
        (
            quality_height(&streams[*i]) > height,
            std::cmp::Reverse(quality_height(&streams[*i])),
        )
    });
    let mut queue = vec![index];
    queue.extend(rest);
    queue.truncate(3);
    STATE.with(|c| {
        let mut p = c.borrow_mut();
        if transaction && p.rollback.is_none() {
            p.rollback = old;
        }
        p.settings = settings;
        p.queue = queue;
        p.position = 0;
    });
    start_attempt();
}

fn start_attempt() {
    hls::stop_hls();
    let selected = STATE.with(|c| {
        let mut p = c.borrow_mut();
        let streams = rows(p.episode.as_ref()?, "directStreams");
        let index = *p.queue.get(p.position)?;
        let selected = streams.get(index)?.clone();
        p.stream_index = index;
        p.attempt += 1;
        p.started = now();
        p.advanced = p.started;
        p.last_time = p.settings.time;
        p.last_buffer = 0.;
        p.ready = false;
        p.metadata = false;
        Some((
            selected,
            p.settings.clone(),
            p.session,
            p.attempt,
            p.position,
        ))
    });
    let Some((selected, settings, session, attempt, position)) = selected else {
        return fail_final();
    };
    let v = video();
    let _ = v.pause();
    show("embedPlayer", false);
    show("nativePlayer", false);
    class("mobilePlayer", "embed-mode", false);
    class("mobilePlayer", "video-playing", false);
    show("autoNextCard", false);
    loading(if position > 0 {
        "جاري تجربة رابط بديل…"
    } else {
        "جاري تحميل الفيديو…"
    });
    let quality = if selected["type"] != "hls" {
        format_resolution_label(&selected)
    } else {
        "الجودة".into()
    };
    text("activeQualityLabel", &quality);
    show("skipIntroBtn", false);
    v.set_preload("auto");
    v.set_volume(settings.volume.clamp(0., 1.));
    v.set_muted(settings.muted);
    v.set_playback_rate(settings.rate.clamp(0.5, 2.));
    let media_src = s(&selected, "url");
    let use_hls = selected["type"] == "hls" && hls::install_hls(&media_src, session, attempt);
    if !use_hls {
        v.set_src(&media_src);
        v.load();
    }
    if !settings.paused {
        play_video();
    }
    show_hud(!settings.paused);
}

pub fn play_video() {
    let v = video();
    let Ok(promise) = v.play() else {
        return;
    };
    let (session, attempt) = STATE.with(|c| {
        let p = c.borrow();
        (p.session, p.attempt)
    });
    spawn_local(async move {
        if let Err(error) = JsFuture::from(promise).await {
            if !current(session, attempt) {
                return;
            }
            let name = Reflect::get(&error, &"name".into())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            if name == "NotAllowedError" {
                STATE.with(|c| c.borrow_mut().settings.paused = true);
                show("playerSpinner", false);
                class("mobilePlayer", "player-loading", false);
                show_hud(false);
            }
        }
    });
}

pub fn schedule_failure(session: u64, attempt: u64) {
    Timeout::new(0, move || {
        if current(session, attempt) {
            failed();
        }
    })
    .forget();
}

/// Immediately refreshes signed playback links on HTTP 401/403/410 instead of
/// burning through sibling expired URLs.
pub fn refresh_expired_link(session: u64, attempt: u64) -> bool {
    let refresh = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if p.session != session || p.attempt != attempt || p.refreshed {
            return None;
        }
        p.refreshed = true;
        p.queue.clear();
        p.attempt += 1;
        Some((p.episode.clone()?, p.settings.clone(), p.session, p.attempt))
    });
    let Some((episode, mut settings, new_session, new_attempt)) = refresh else {
        return false;
    };
    hls::stop_hls();
    settings.time = settings.time.max(video().current_time());
    loading("انتهت صلاحية رابط البث، جاري التجديد…");
    spawn_local(async move {
        let result = api::call(
            "/api/episode/detail",
            &[("url", s(&episode, "url")), ("fresh", "1".into())],
            None,
        )
        .await;
        if !current(new_session, new_attempt) {
            return;
        }
        if let Ok(mut replacement) = result {
            if !rows(&replacement, "directStreams").is_empty() {
                if s(&replacement, "artwork").is_empty() {
                    replacement["artwork"] = episode["artwork"].clone();
                }
                STATE.with(|c| c.borrow_mut().episode = Some(replacement));
                play_direct(None, settings, false);
                return;
            }
        }
        error("تعذر تجديد رابط المشاهدة. تحقق من اتصالك وأعد المحاولة.");
    });
    true
}

pub fn failed() {
    if STATE.with(|c| c.borrow().queue.is_empty()) {
        return;
    }
    let time = video().current_time();
    let next = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if p.ready && time > 0. {
            p.settings.time = time;
        }
        p.position += 1;
        p.position < p.queue.len()
    });
    if next {
        start_attempt();
    } else {
        fail_final();
    }
}

fn fail_final() {
    STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.queue.clear();
        p.attempt += 1;
    });
    hls::stop_hls();
    let restore = STATE.with(|c| c.borrow_mut().rollback.take());
    if let Some(restore) = restore {
        STATE.with(|c| {
            let mut p = c.borrow_mut();
            p.active_url = s(&restore.episode, "url");
            p.episode = Some(restore.episode.clone());
            p.series = restore.series.clone();
            p.episodes = restore.episodes.clone();
            p.refreshed = false;
        });
        title_ui(&restore.episode);
        attach_subtitles(&restore.episode);
        backdrop(&art(&restore.episode));
        play_direct(Some(restore.stream_index), restore.settings, false);
        sheets::render_drawer();
        app::notify("تعذر التبديل، رجعنا للنسخة السابقة");
        return;
    }
    let refresh = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if p.refreshed {
            return None;
        }
        p.refreshed = true;
        Some((p.episode.clone()?, p.settings.clone(), p.session, p.attempt))
    });
    if let Some((episode, mut settings, session, attempt)) = refresh {
        settings.time = settings.time.max(video().current_time());
        loading("جاري تجديد رابط المشاهدة…");
        spawn_local(async move {
            let result = api::call(
                "/api/episode/detail",
                &[("url", s(&episode, "url")), ("fresh", "1".into())],
                None,
            )
            .await;
            if !current(session, attempt) {
                return;
            }
            if let Ok(mut replacement) = result {
                if !rows(&replacement, "directStreams").is_empty() {
                    if s(&replacement, "artwork").is_empty() {
                        replacement["artwork"] = episode["artwork"].clone();
                    }
                    STATE.with(|c| c.borrow_mut().episode = Some(replacement));
                    play_direct(None, settings, false);
                    return;
                }
            }
            error("تعذر تشغيل روابط المشاهدة. تحقق من اتصالك وأعد المحاولة.");
        });
    } else {
        error("تعذر تشغيل روابط المشاهدة. تحقق من اتصالك وأعد المحاولة.");
    }
}

pub fn save_history(force: bool) {
    let time = now();
    let episode = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if !force && time - p.last_save < 5000. {
            return None;
        }
        p.last_save = time;
        p.episode.clone()
    });
    if let Some(episode) = episode {
        let settings = snapshot();
        let duration = video().duration();
        app::save_player_history(
            &episode,
            settings.time,
            if duration.is_finite() { duration } else { 0. },
        );
    }
}

pub fn close() {
    save_history(true);
    cancel_switch();
    let return_series = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.session += 1;
        p.attempt += 1;
        p.active_url.clear();
        if let Some(controller) = p.controller.take() {
            controller.abort();
        }
        p.episode = None;
        p.episodes.clear();
        p.rollback = None;
        p.next_deadline = None;
        p.hud = None;
        p.hold = None;
        p.tap_timer = None;
        p.unlock_timer = None;
        p.locked = false;
        p.return_to_series_url.take()
    });
    class("mobilePlayer", "touch-locked", false);
    show("unlockTouchBtn", false);
    release_media();
    show("mobilePlayer", false);
    show("playerSpinner", false);
    show("skipIntroBtn", false);
    show("autoNextCard", false);
    bridge("setVideoPlaying", false.into());
    bridge("setLandscape", false.into());
    if document().fullscreen_element().is_some() {
        document().exit_fullscreen();
    }
    if let Some(series_url) = return_series.filter(|u| !u.is_empty() && safe_media_ref(u)) {
        app::open_series(series_url);
    } else {
        app::restore_focus();
    }
}

pub fn toggle() {
    if !is_open() {
        return;
    }
    if video().paused() {
        play_video();
    } else {
        let _ = video().pause();
    }
    show_hud(true);
}

pub fn set_playing(playing: bool) {
    if !is_open() {
        return;
    }
    if playing {
        if video().paused() {
            play_video();
        }
    } else if !video().paused() {
        let _ = video().pause();
    }
    show_hud(true);
}

pub fn seek(seconds: f64) {
    let v = video();
    if v.duration().is_finite() && v.duration() > 0. {
        v.set_current_time((v.current_time() + seconds).clamp(0., v.duration()));
        progress();
    }
}

pub fn format_time(time: f64) -> String {
    let time = if time.is_finite() {
        time.max(0.) as u64
    } else {
        0
    };
    if time >= 3600 {
        format!("{}:{:02}:{:02}", time / 3600, (time / 60) % 60, time % 60)
    } else {
        format!("{:02}:{:02}", time / 60, time % 60)
    }
}

pub fn progress() {
    let v = video();
    let duration = v.duration();
    if !duration.is_finite() || duration <= 0. {
        show("skipIntroBtn", false);
        return;
    }
    let time = v.current_time();
    let percent = (time / duration * 100.).clamp(0., 100.);
    style("timelineProgress", "width", &format!("{percent}%"));
    style("timelineThumb", "left", &format!("{percent}%"));
    let remaining = (duration - time).max(0.);
    text("hudTimeElapsed", &format_time(time));
    text("hudTimeRemaining", &format!("-{}", format_time(remaining)));
    if let Some(bar) = try_el("timelineBar") {
        let _ = bar.set_attribute("aria-valuenow", &format!("{percent:.0}"));
        let _ = bar.set_attribute(
            "aria-valuetext",
            &format!("{} من {}", format_time(time), format_time(duration)),
        );
    }
    let buffered = v.buffered();
    if buffered.length() > 0 {
        if let Ok(end) = buffered.end(buffered.length() - 1) {
            style(
                "timelineLoaded",
                "width",
                &format!("{}%", (end / duration * 100.).clamp(0., 100.)),
            );
        }
    }
    if time < duration - 1. {
        let cancel = STATE.with(|c| c.borrow_mut().next_deadline.take().is_some());
        if cancel {
            show("autoNextCard", false);
        }
    }
    show("skipIntroBtn", intro_end(&v).is_some());
    save_history(false);
}

fn intro_end(v: &HtmlVideoElement) -> Option<f64> {
    if !STATE.with(|c| {
        let p = c.borrow();
        p.metadata && p.episode.is_some()
    }) {
        return None;
    }
    let time = v.current_time();
    let duration = v.duration();
    // 1. Prefer Cinemana's real introSkipping ranges from allVideoInfo
    let real_end = STATE.with(|c| {
        c.borrow()
            .intro_ranges
            .iter()
            .find(|(start, end)| *start <= time && time < *end && *end <= duration + 1.0)
            .map(|(_, end)| (*end).min(duration))
    });
    if real_end.is_some() {
        return real_end;
    }
    // 2. Fallback to chapter tracks if present
    let tracks = v.text_tracks()?;
    (0..tracks.length())
        .filter_map(|index| tracks.get(index))
        .filter(|track| track.kind() == TextTrackKind::Chapters)
        .find_map(|track| {
            if track.mode() == TextTrackMode::Disabled {
                track.set_mode(TextTrackMode::Hidden);
            }
            let cues = track.cues()?;
            (0..cues.length()).filter_map(|index| cues.get(index)).find_map(|cue| {
                let end = cue.end_time();
                let is_intro = matches!(
                    cue.text().trim().to_ascii_lowercase().as_str(),
                    "intro" | "opening" | "الشارة" | "شارة البداية" | "المقدمة"
                );
                (is_intro && cue.start_time() <= time && time < end && end <= duration)
                    .then_some(end)
            })
        })
}

pub fn update_hover_preview(ratio: f64, duration: f64) {
    let hover_time = (ratio.clamp(0., 1.) * duration).max(0.);
    text("timelineHoverTime", &format_time(hover_time));
    style("timelineHoverWrap", "left", &format!("{:.1}%", ratio.clamp(0., 1.) * 100.));
    show("timelineHoverWrap", true);
    let sheet_hit = STATE.with(|c| {
        let p = c.borrow();
        if p.thumb_sheets.is_empty() {
            return None;
        }
        let frame_idx = (hover_time / 10.0).floor() as usize;
        let mut offset = 0usize;
        for sheet in &p.thumb_sheets {
            let rows_count = sheet["rows"].as_u64().unwrap_or(0) as usize;
            let cap = rows_count * 10;
            if frame_idx < offset + cap {
                let local = frame_idx - offset;
                let col = local % 10;
                let row = local / 10;
                let url = s(sheet, "url");
                if !url.is_empty() {
                    return Some((url, col * 120, row * 68));
                }
            }
            offset += cap;
        }
        None
    });
    if let Some((url, x, y)) = sheet_hit {
        let clean = safe_url(&url);
        if !clean.is_empty() {
            style(
                "timelineHoverPreview",
                "background-image",
                &format!("url({})", serde_json::to_string(&clean).unwrap_or_default()),
            );
            style(
                "timelineHoverPreview",
                "background-position",
                &format!("-{x}px -{y}px"),
            );
            show("timelineHoverPreview", true);
            return;
        }
    }
    show("timelineHoverPreview", false);
}

fn sync_video_quality() {
    let active_stream_label = STATE.with(|c| {
        let p = c.borrow();
        if !p.metadata {
            return None;
        }
        p.episode.as_ref().and_then(|ep| {
            rows(ep, "directStreams")
                .get(p.stream_index)
                .filter(|st| st["type"] != "hls")
                .map(format_resolution_label)
        })
    });
    let quality = if let Some(lbl) = active_stream_label {
        lbl
    } else {
        let w = video().video_width();
        let h = video().video_height();
        if w >= 3600 || h >= 2000 {
            "4K".to_owned()
        } else if w >= 2400 || h >= 1350 {
            "1440p".to_owned()
        } else if w >= 1800 || h >= 1000 {
            "1080p".to_owned()
        } else if w >= 1200 || h >= 680 {
            "720p".to_owned()
        } else if h > 0 {
            format!("{h}p")
        } else {
            return;
        }
    };
    if let Some(label) = try_el("activeQualityLabel") {
        if label.text_content().as_deref() != Some(quality.as_str()) {
            label.set_text_content(Some(&quality));
        }
    }
}

fn metadata() {
    let settings = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.metadata = true;
        p.settings.clone()
    });
    let v = video();
    if v.duration().is_finite() && settings.time > 0. {
        v.set_current_time(settings.time.min((v.duration() - 1.).max(0.)));
    }
    v.set_playback_rate(settings.rate);
    v.set_volume(settings.volume);
    v.set_muted(settings.muted);
    sync_video_quality();
    progress();
}

fn ready(playing: bool) {
    let (paused, switched) = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.ready = true;
        p.advanced = now();
        let commit = playing || p.settings.paused;
        let switched = if commit {
            p.rollback.take().is_some()
        } else {
            false
        };
        (p.settings.paused, switched)
    });
    show("nativePlayer", true);
    if playing || paused {
        show("playerSpinner", false);
        class("mobilePlayer", "player-loading", false);
        class("mobilePlayer", "player-error", false);
        class("mobilePlayer", "video-playing", true);
    }
    if switched {
        save_history(true);
        pill("تم التبديل مع حفظ موضعك");
    }
}

pub fn pill(message: &str) {
    text("swipeValue", message);
    show("swipeIndicator", true);
    let timer = Timeout::new(1800, || show("swipeIndicator", false));
    STATE.with(|c| c.borrow_mut().pill = Some(timer));
}

pub fn is_hud_visible() -> bool {
    !is_hidden_hud("playerHudTop")
        || !is_hidden_hud("playerHudBottom")
        || !is_hidden_hud("hudCenter")
}

fn is_hidden_hud(id: &str) -> bool {
    try_el(id).is_none_or(|e| e.class_list().contains("hud-hidden"))
}

pub fn hide_hud() {
    STATE.with(|c| {
        c.borrow_mut().hud = None;
    });
    class("playerHudTop", "hud-hidden", true);
    class("playerHudBottom", "hud-hidden", true);
    class("hudCenter", "hud-hidden", true);
    if !video().paused() {
        class("playerCanvas", "cursor-hidden", true);
    }
}

pub fn show_hud(auto_hide: bool) {
    class("playerHudTop", "hud-hidden", false);
    class("playerHudBottom", "hud-hidden", false);
    class("playerCanvas", "cursor-hidden", false);
    class("hudCenter", "hud-hidden", false);
    let timer = if auto_hide {
        Some(Timeout::new(3200, || {
            let hovering = try_el("playerHudBottom")
                .is_some_and(|b| b.matches(":hover").unwrap_or(false))
                && window()
                    .match_media("(any-hover: hover)")
                    .ok()
                    .flatten()
                    .is_some_and(|query| query.matches());
            let focused = try_el("playerHudBottom")
                .and_then(|b| b.query_selector(":focus-visible").ok().flatten())
                .is_some();
            if !hovering && !focused && !video().paused() {
                hide_hud();
            }
        }))
    } else {
        None
    };
    STATE.with(|c| c.borrow_mut().hud = timer);
}

pub fn toggle_theater() {
    let wide = !try_el("mobilePlayer").is_some_and(|e| e.class_list().contains("wide-mode"));
    class("mobilePlayer", "wide-mode", wide);
    store("zoet_player_wide", if wide { "1" } else { "0" });
    sync_tool_states();
    pill(if wide {
        "وضع العرض: شاشة عريضة"
    } else {
        "وضع المسرح: قائمة الحلقات الجانبية"
    });
}

pub fn sync_tool_states() {
    let sub_showing = video()
        .text_tracks()
        .map(|tracks| {
            (0..tracks.length()).any(|i| {
                tracks
                    .get(i)
                    .is_some_and(|t| subtitles::is_caption_track(&t) && t.mode() == TextTrackMode::Showing)
            })
        })
        .unwrap_or(false);
    class("toggleSubtitlesBtn", "active", sub_showing);
    if let Some(btn) = try_el("toggleSubtitlesBtn") {
        let _ = btn.set_attribute("aria-pressed", if sub_showing { "true" } else { "false" });
    }
    let pip_supported = Reflect::get(document().as_ref(), &"pictureInPictureEnabled".into())
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    show("togglePipBtn", pip_supported);
    let fs = document().fullscreen_element().is_some();
    class("toggleFullscreenBtn", "active", fs);
    html(
        "toggleFullscreenBtn",
        if fs {
            icons::FULLSCREEN_EXIT
        } else {
            icons::FULLSCREEN_ENTER
        },
    );
    let v = video();
    let muted = v.muted() || v.volume() <= 0.001;
    class("toggleMuteBtn", "active", muted);
    if let Some(btn) = try_el("toggleMuteBtn") {
        let _ = btn.set_attribute("aria-pressed", if muted { "true" } else { "false" });
    }
    if let Some(slider) =
        try_el("volumeSlider").and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
    {
        slider.set_value(&format!("{:.2}", if muted { 0.0 } else { v.volume() }));
    }
    html(
        "toggleMuteBtn",
        if muted {
            r#"<svg class="z-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M11 5 6 9H3v6h3l5 4V5Z"/><path d="m16 9 5 6M21 9l-5 6"/></svg>"#
        } else {
            r#"<svg class="z-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M11 5 6 9H3v6h3l5 4V5Z"/><path d="M15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14"/></svg>"#
        },
    );
}

pub fn next_episode() {
    let next = STATE.with(|c| {
        let p = c.borrow();
        let current_url = p.episode.as_ref().map(|e| s(e, "url"))?;
        let index = p.episodes.iter().position(|e| s(e, "url") == current_url)?;
        p.episodes.get(index + 1).map(|e| s(e, "url"))
    });
    if let Some(url) = next {
        open_episode(url, None);
    }
}

fn ended() {
    save_history(true);
    let next = STATE.with(|c| {
        let mut p = c.borrow_mut();
        if p.next_cancelled {
            return None;
        }
        let url = p.episode.as_ref().map(|e| s(e, "url"))?;
        let index = p.episodes.iter().position(|e| s(e, "url") == url)?;
        let next = p.episodes.get(index + 1)?.clone();
        p.next_deadline = Some(now() + 5000.);
        Some(next)
    });
    if let Some(next) = next {
        text("autoNextTitle", &s(&next, "title"));
        text("autoNextTimer", "5");
        show("autoNextCard", true);
    }
    show_hud(false);
}

fn tick() {
    if !is_open() {
        return;
    }
    let v = video();
    let time = v.current_time();
    let buffered = v.buffered();
    let mut end = 0.;
    for i in 0..buffered.length() {
        if let (Ok(start), Ok(b_end)) = (buffered.start(i), buffered.end(i)) {
            if time >= start - 1.0 && time <= b_end + 1.0 {
                end = b_end;
                break;
            }
        }
    }
    let (failure, next) = STATE.with(|c| {
        let mut p = c.borrow_mut();
        let now = now();
        let next = p.next_deadline.is_some_and(|deadline| now >= deadline);
        if let Some(deadline) = p.next_deadline {
            let rem_ms = (deadline - now).max(0.);
            text("autoNextTimer", &format!("{}", (rem_ms / 1000.).ceil().max(0.)));
            let pct = (rem_ms / 5000. * 100.).clamp(0., 100.);
            style("autoNextProgressFill", "width", &format!("{pct:.1}%"));
        }
        if next {
            p.next_deadline = None;
        }
        let waiting = p.episode.is_some() && !p.queue.is_empty();
        if document().hidden() || v.paused() {
            p.advanced = now;
            if !p.ready {
                p.started = now;
            }
            return (false, next);
        }
        if time > p.last_time + 0.1 || end > p.last_buffer + 0.1 {
            p.advanced = now;
        }
        p.last_time = time;
        p.last_buffer = end;
        let is_tv = is_tv_mode();
        let startup_limit = if is_tv { 24000. } else { 16000. };
        let stall_limit = if p.ready {
            if is_tv { 22000. } else { 14000. }
        } else if is_tv {
            14000.
        } else {
            6500.
        };
        let failed = waiting
            && ((!p.ready && now - p.started > startup_limit)
                || now - p.advanced > stall_limit);
        (failed, next)
    });
    if next {
        next_episode();
    } else if failure {
        failed();
    }
}

pub fn toggle_subtitles() {
    let Some(tracks) = video().text_tracks() else {
        return;
    };
    let mut showing = false;
    let mut preferred = None;
    for index in 0..tracks.length() {
        if let Some(track) = tracks.get(index).filter(subtitles::is_caption_track) {
            showing |= track.mode() == TextTrackMode::Showing;
            if preferred.is_none() || track.language() == "ar" {
                preferred = Some(track.clone());
            }
            track.set_mode(TextTrackMode::Disabled);
        }
    }
    if !showing {
        if let Some(track) = preferred {
            track.set_mode(TextTrackMode::Showing);
        }
    }
    sync_tool_states();
    pill(if showing {
        "الترجمة متوقفة"
    } else {
        "الترجمة مفعّلة"
    });
}

pub fn apply_sub_size() {
    let size = storage("zoet_sub_size").unwrap_or_else(|| "medium".into());
    for s in ["small", "medium", "large"] {
        class("mobilePlayer", &format!("sub-size-{s}"), s == size);
    }
}

pub fn apply_video_filter(filter_css: &str) {
    style("nativePlayer", "filter", filter_css);
}

pub fn apply_sub_color(color_hex: &str) {
    style("mobilePlayer", "--sub-cue-color", color_hex);
    style("nativePlayer", "--sub-cue-color", color_hex);
}

pub fn cycle_video_filter() {
    let current = storage("zoet_video_filter").unwrap_or_else(|| "normal".into());
    let idx = FILTERS.iter().position(|(id, _, _)| *id == current).unwrap_or(0);
    let next_idx = (idx + 1) % FILTERS.len();
    let (id, label, css) = FILTERS[next_idx];
    store("zoet_video_filter", id);
    apply_video_filter(css);
    sync_tool_states();
    pill(&format!("فلتر الصورة: {label}"));
}

pub fn cycle_sub_color() {
    let current = storage("zoet_sub_color").unwrap_or_else(|| "yellow".into());
    let idx = SUB_COLORS.iter().position(|(id, _, _)| *id == current).unwrap_or(0);
    let next_idx = (idx + 1) % SUB_COLORS.len();
    let (id, label, hex) = SUB_COLORS[next_idx];
    store("zoet_sub_color", id);
    apply_sub_color(hex);
    pill(&format!("لون الترجمة: {label}"));
}

pub fn toggle_mute() {
    let v = video();
    let muted = !v.muted();
    v.set_muted(muted);
    STATE.with(|c| c.borrow_mut().settings.muted = muted);
    sync_tool_states();
    pill(if muted { "تم كتم الصوت" } else { "تم تشغيل الصوت" });
}

pub fn fit() {
    let previous = storage("otium_fit_mode").unwrap_or_else(|| "contain".into());
    let mode = match previous.as_str() {
        "contain" => "cover",
        "cover" => "fill",
        _ => "contain",
    };
    controls::apply_fit_mode(mode);
}

pub fn controls_help() {
    let rows = [
        ("Space / K", "تشغيل وإيقاف"),
        ("J / L", "رجوع وتقديم 10 ثوانٍ"),
        ("← / →", "5 ثوانٍ · مع Shift: 30 ثانية"),
        ("↑ / ↓", "رفع وخفض مستوى الصوت"),
        ("0–9", "الانتقال لنسبة من الفيديو"),
        ("M", "كتم الصوت"),
        ("F / P", "ملء الشاشة / صورة مصغرة"),
        ("T", "وضع المسرح / شاشة عريضة"),
        ("V", "فلاتر الصورة (أنمي / سينما / ليلي)"),
        ("G / H", "مزامنة الترجمة (- / +)"),
        ("Shift+C", "لون الترجمة (أصفر / أبيض / نيون)"),
        ("Shift+S", "التقاط لقطة شاشة"),
        ("I", "تخطي شارة البداية (+85 ثانية)"),
        ("Gamepad", "دعم كامل ليد تحكم إكس بوكس وبلايستيشن"),
        ("C / Q", "الترجمة / الجودة"),
        ("E / S", "الحلقات / خيارات النسخة"),
        ("[ / ]", "سرعة العرض"),
        ("N", "الحلقة التالية"),
        ("Esc", "إغلاق القائمة أو المشغل"),
    ];
    app::open_sheet(
        "اختصارات التحكم",
        &format!(
            "<div class=\"controls-guide\"><p>انقر مرتين للتقديم أو الرجوع. اضغط مطوّلاً لسرعة 2×. تدعم ZOET يد التحكم (Gamepad) لأجهزة Xbox و PlayStation بالكامل.</p><div class=\"shortcut-list\">{}</div></div>",
            rows.iter()
                .map(|(key, label)| format!(
                    "<div><kbd dir=\"ltr\">{}</kbd><span>{}</span></div>",
                    esc(key),
                    esc(label)
                ))
                .collect::<String>()
        ),
    );
}

pub fn remote_arrow(key: &str) {
    controls::remote_arrow(key);
}

fn bind_video_events() {
    on("nativePlayer", "loadedmetadata", |_| {
        if is_open() {
            metadata();
        }
    });
    on("nativePlayer", "resize", |_| sync_video_quality());
    on("nativePlayer", "canplay", |_| {
        if is_open() {
            ready(false);
        }
    });
    on("nativePlayer", "playing", |_| {
        if is_open() {
            ready(true);
        }
    });
    on("nativePlayer", "play", |_| {
        html("centerPlay", icons::PAUSE);
        html("bottomPlayBtn", icons::PAUSE);
        bridge("setVideoPlaying", true.into());
    });
    on("nativePlayer", "pause", |_| {
        html("centerPlay", icons::PLAY);
        html("bottomPlayBtn", icons::PLAY);
        bridge("setVideoPlaying", false.into());
    });
    on("nativePlayer", "timeupdate", |_| {
        if is_open() {
            let v = video();
            if !v.paused()
                && v.ready_state() >= 3
                && try_el("mobilePlayer").is_some_and(|e| e.class_list().contains("player-loading") && !e.class_list().contains("player-error"))
            {
                show("playerSpinner", false);
                class("mobilePlayer", "player-loading", false);
                class("mobilePlayer", "video-playing", true);
            }
            progress();
        }
    });
    on("nativePlayer", "seeked", |_| {
        if is_open() && !video().paused() && video().ready_state() >= 3 {
            show("playerSpinner", false);
            class("mobilePlayer", "player-loading", false);
            class("mobilePlayer", "video-playing", true);
        }
    });
    on("nativePlayer", "volumechange", |_| sync_tool_states());
    on("nativePlayer", "progress", |_| progress());
    on("nativePlayer", "ended", |_| ended());
    on("nativePlayer", "error", |_| {
        if is_open() {
            let (session, attempt) = STATE.with(|c| {
                let p = c.borrow();
                (p.session, p.attempt)
            });
            schedule_failure(session, attempt);
        }
    });
    on("nativePlayer", "waiting", |_| {
        if is_open() && !video().paused() {
            loading("جاري تحميل الفيديو…");
        }
    });
}

pub fn init() {
    controls::bind_controls();
    bind_video_events();
    let timer = Interval::new(1000, tick);
    STATE.with(|c| c.borrow_mut().watchdog = Some(timer));
    let fit_mode = storage("otium_fit_mode").unwrap_or_else(|| "contain".into());
    class("playerCanvas", &format!("fit-{fit_mode}"), true);
    if storage("zoet_player_wide").as_deref() == Some("1") {
        class("mobilePlayer", "wide-mode", true);
    }
    apply_sub_size();
    let filter = storage("zoet_video_filter").unwrap_or_else(|| "normal".into());
    if let Some((_, _, css)) = FILTERS.iter().find(|(id, _, _)| id == &filter) {
        apply_video_filter(css);
    }
    let sub_color = storage("zoet_sub_color").unwrap_or_else(|| "yellow".into());
    if let Some((_, _, hex)) = SUB_COLORS.iter().find(|(id, _, _)| id == &sub_color) {
        apply_sub_color(hex);
    }
    sync_tool_states();
}
