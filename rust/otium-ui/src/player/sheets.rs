//! Player sheets, episode drawer, quality/audio/subtitle options, and edition switcher.

use super::*;
use crate::{api, app, catalogue, dom::*, icons, pill, state};
use serde_json::{json, Value};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{AbortController, Element, HtmlElement, HtmlInputElement};

pub fn load_drawer(url: String, session: u64) {
    spawn_local(async move {
        if let Ok(series) = api::call("/api/series/detail", &[("url", url)], None).await {
            if STATE.with(|c| c.borrow().session != session) {
                return;
            }
            let episodes = rows(&series, "episodes");
            let artwork = art(&series);
            let needs_art = STATE.with(|c| {
                let mut p = c.borrow_mut();
                let needs_art = p
                    .episode
                    .as_ref()
                    .is_some_and(|ep| s(ep, "artwork").is_empty());
                if needs_art {
                    if let Some(ep) = p.episode.as_mut() {
                        ep["artwork"] = Value::String(artwork.clone());
                    }
                }
                p.series = series.clone();
                p.episodes = episodes;
                p.season = p
                    .episode
                    .as_ref()
                    .map(|e| s(e, "season"))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "1".into());
                needs_art
            });
            if needs_art {
                backdrop(&artwork);
            }
            let is_dubbed = STATE.with(|c| {
                c.borrow()
                    .episode
                    .as_ref()
                    .map(catalogue::edition)
                    .unwrap_or("original")
                    == "dubbed"
            });
            let target_ed = if is_dubbed { "original" } else { "dubbed" };
            let has_target_offer = series["offers"]
                .as_array()
                .is_some_and(|offers| offers.iter().any(|o| catalogue::edition(o) == target_ed));
            if !has_target_offer {
                proactive_resolve_player_counterpart(series.clone(), target_ed, session);
            }
            show("drawerEpisodeTools", true);
            if let Some(input) =
                try_el("drawerEpisodeSearch").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                input.set_value("");
            }
            render_drawer();
        }
    });
}

fn season_of(episode: &Value) -> String {
    let season = s(episode, "season");
    if season.is_empty() {
        "1".into()
    } else {
        season
    }
}

fn episode_card(
    ep: &Value,
    index: usize,
    artwork: &str,
    current_url: &str,
    series_url: &str,
) -> String {
    let url = s(ep, "url");
    let active = url == current_url;
    let number = catalogue::episode_number(ep);
    let number = if number.is_empty() {
        (index + 1).to_string()
    } else {
        number
    };
    let pct = state::episode_progress_pct(&url, series_url);
    let progress_bar = pct
        .filter(|&p| p >= 3)
        .map(|p| format!("<span class=\"ep-progress-track\"><span class=\"ep-progress-fill\" style=\"width:{p}%\"></span></span>"))
        .unwrap_or_default();
    let watched_label = if active {
        "تشاهد الآن"
    } else if pct.is_some_and(|p| p >= 88) {
        "تمت المشاهدة"
    } else {
        ""
    };
    format!(
        "<button class=\"episode-card {}\" data-player-action=\"episode\" data-url=\"{}\" {}>\
          <span class=\"episode-art\">{}<span class=\"episode-play\">{}</span>{progress_bar}</span>\
          <span class=\"episode-copy\"><small>{watched_label}</small><strong>{}</strong></span>\
          <span class=\"episode-number\">{}</span>\
        </button>",
        if active { "active" } else { "" },
        esc(&url),
        if active { "aria-current=\"true\"" } else { "" },
        if artwork.is_empty() {
            icons::FILM.into()
        } else {
            format!(
                "<img src=\"{}\" alt=\"\" loading=\"lazy\" decoding=\"async\" referrerpolicy=\"no-referrer\">",
                esc(&safe_url(artwork))
            )
        },
        icons::PLAY,
        esc(&s(ep, "title")),
        esc(&number)
    )
}

pub fn render_drawer() {
    let (episodes, season, episode) = STATE.with(|c| {
        let p = c.borrow();
        (
            p.episodes.clone(),
            p.season.clone(),
            p.episode.clone().unwrap_or(Value::Null),
        )
    });
    let mut seasons: Vec<String> = episodes.iter().map(season_of).collect();
    seasons.sort_by_key(|s| s.parse::<u32>().unwrap_or(0));
    seasons.dedup();
    let has_multiple_seasons = seasons.len() > 1;
    let active_season = if has_multiple_seasons {
        if seasons.contains(&season) {
            season
        } else {
            seasons.first().cloned().unwrap_or_else(|| "1".into())
        }
    } else {
        String::new()
    };
    if has_multiple_seasons {
        show("drawerSeasonTabs", true);
        html(
            "drawerSeasonTabs",
            &format!(
                "<span class=\"pill-indicator\" aria-hidden=\"true\"></span>{}",
                seasons
                    .iter()
                    .map(|s| {
                        format!(
                            "<button type=\"button\" class=\"season-tab {}\" data-player-action=\"season\" data-season=\"{}\">الموسم {}</button>",
                            if *s == active_season { "active" } else { "" },
                            esc(s),
                            esc(s)
                        )
                    })
                    .collect::<String>()
            ),
        );
        pill::sync_now();
    } else {
        show("drawerSeasonTabs", false);
    }
    let query = try_el("drawerEpisodeSearch")
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|i| catalogue::normalized(&i.value()))
        .unwrap_or_default();
    let artwork = s(&episode, "artwork");
    let current_url = s(&episode, "url");
    let series_url = s(&episode, "seriesUrl");
    let content = episodes
        .iter()
        .filter(|ep| !has_multiple_seasons || season_of(ep) == active_season)
        .filter(|ep| {
            query.is_empty()
                || catalogue::normalized(&format!(
                    "{} {}",
                    s(ep, "title"),
                    catalogue::episode_number(ep)
                ))
                .contains(&query)
        })
        .enumerate()
        .map(|(i, ep)| episode_card(ep, i, &artwork, &current_url, &series_url))
        .collect::<String>();
    if episodes.is_empty() {
        text("drawerCount", "فيلم");
        show("drawerEpisodeTools", false);
        html(
            "drawerEpisodesCarousel",
            "<p class=\"empty-note\">أنت تشاهد فيلماً.</p>",
        );
        return;
    }
    html(
        "drawerEpisodesCarousel",
        if content.is_empty() {
            "<p class=\"empty-note\">لا توجد حلقات مطابقة.</p>"
        } else {
            &content
        },
    );
    let ep_count = episodes.len();
    let ep_word = match ep_count {
        1 => "حلقة واحدة",
        2 => "حلقتان",
        3..=10 => "حلقات",
        _ => "حلقة",
    };
    let ep_label = if ep_count <= 2 {
        ep_word.to_owned()
    } else {
        format!("{ep_count} {ep_word}")
    };
    text("drawerCount", &ep_label);
    if let Some(scroller) = try_el("drawerEpisodesCarousel") {
        if let Ok(Some(active_el)) = scroller.query_selector(".episode-card.active") {
            let sr = scroller.get_bounding_client_rect();
            let er = active_el.get_bounding_client_rect();
            let cur = scroller.scroll_top() as f64;
            let target = cur + (er.top() - sr.top()) - (sr.height() - er.height()) / 2.;
            scroller.set_scroll_top(target.max(0.) as i32);
        }
    }
    if let Some(frame) = try_el("appFrame") {
        frame.set_scroll_top(0);
    }
}

pub fn all_episodes() {
    let (episodes, episode) = STATE.with(|c| {
        let p = c.borrow();
        (p.episodes.clone(), p.episode.clone().unwrap_or(Value::Null))
    });
    if episodes.is_empty() {
        app::open_sheet(
            "الفيلم",
            "<p class=\"empty-note\">أنت تشاهد فيلماً سينمائياً كاملاً.</p>",
        );
        return;
    }
    let artwork = s(&episode, "artwork");
    let current_url = s(&episode, "url");
    let series_url = s(&episode, "seriesUrl");
    let content = episodes
        .iter()
        .enumerate()
        .map(|(i, ep)| episode_card(ep, i, &artwork, &current_url, &series_url))
        .collect::<String>();
    app::open_sheet(
        "الحلقات",
        &format!(
            "<div class=\"episode-card-list\">{}</div>",
            if content.is_empty() {
                "<p class=\"empty-note\">قائمة الحلقات غير متاحة.</p>"
            } else {
                &content
            }
        ),
    );
}

pub fn open_sources() {
    open_settings_sheet("quality");
}

fn begin_switch(title: &str) -> (u64, u64, Option<AbortController>) {
    cancel_switch();
    app::open_sheet(
        title,
        "<p class=\"empty-note\" role=\"status\">المشاهدة مستمرة أثناء تجهيز النسخة الأخرى…</p>",
    );
    let controller = AbortController::new().ok();
    let (session, generation) = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.switching = controller.clone();
        (p.session, p.switch_generation)
    });
    (session, generation, controller)
}

fn switch_current(session: u64, generation: u64, controller: &Option<AbortController>) -> bool {
    STATE.with(|c| {
        let p = c.borrow();
        p.session == session && p.switch_generation == generation
    }) && controller.as_ref().is_none_or(|c| !c.signal().aborted())
        && is_open()
}

fn apply_player_resolved_counterpart(session: u64, found: Value) {
    if STATE.with(|c| c.borrow().session) != session {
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
    STATE.with(|c| {
        let mut p = c.borrow_mut();
        let mut offers = p.series["offers"].as_array().cloned().unwrap_or_default();
        if !offers.iter().any(|o| s(o, "url") == found_url) {
            offers.push(found.clone());
            p.series["offers"] = json!(offers);
            p.series["has_both_editions"] = json!(true);
        }
    });
    if let Some(btn) = try_el("playerEditionBtn") {
        let _ = btn.set_attribute("data-url", &found_url);
        let _ = btn.class_list().add_1("ready");
    }
}

fn edition_search_queries(identity: &Value, target_edition: &str) -> Vec<String> {
    let clean = catalogue::clean_series_title(&s(identity, "title"));
    let mut queries = vec![clean.clone()];
    if target_edition == "dubbed" {
        queries.push(format!("{clean} مدبلج"));
    } else {
        queries.push(format!("{clean} مترجم"));
    }
    for key in ["ar_title", "en_title", "other_title"] {
        let val = s(identity, key);
        if !val.is_empty() {
            let clean_val = catalogue::clean_series_title(&val);
            if !clean_val.is_empty() && !queries.contains(&clean_val) {
                queries.push(clean_val);
            }
        }
    }
    queries.retain(|q| !q.trim().is_empty());
    queries.truncate(4);
    queries
}

pub fn proactive_resolve_player_counterpart(
    series: Value,
    target_edition: &'static str,
    session: u64,
) {
    let raw_url = s(&series, "url");
    if raw_url.is_empty() {
        show("playerEditionBtn", false);
        return;
    }
    let cache_key = format!("{raw_url}:{target_edition}");
    if let Some(cached) = crate::state::STATE.with(|st| st.borrow().edition_cache.get(&cache_key).cloned()) {
        match cached {
            Some(found_url) => {
                if let Some(btn) = try_el("playerEditionBtn") {
                    let _ = btn.set_attribute("data-url", &found_url);
                    let _ = btn.class_list().add_1("ready");
                }
                show("playerEditionBtn", true);
            }
            None => show("playerEditionBtn", false),
        }
        return;
    }
    spawn_local(async move {
        let identity = catalogue::build_series_identity(&series, target_edition);
        let known = app::known_series();
        if let Some(found) =
            catalogue::find_counterpart_with_edition(&identity, &known, Some(target_edition))
        {
            let found_url = if !s(&found, "seriesUrl").is_empty() {
                s(&found, "seriesUrl")
            } else {
                s(&found, "url")
            };
            if !found_url.is_empty() {
                crate::state::STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key.clone(), Some(found_url)));
                apply_player_resolved_counterpart(session, found);
                show("playerEditionBtn", true);
                return;
            }
        }
        let mut queries = edition_search_queries(&identity, target_edition);
        queries.truncate(2);
        for q in queries {
            if let Ok(resp) = api::call("/api/search/title", &[("q", q)], None).await {
                if STATE.with(|c| c.borrow().session) != session {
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
                            crate::state::STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key.clone(), Some(found_url)));
                            apply_player_resolved_counterpart(session, found);
                            show("playerEditionBtn", true);
                            return;
                        }
                    }
                }
            }
        }
        crate::state::STATE.with(|st| st.borrow_mut().edition_cache.insert(cache_key, None));
        if STATE.with(|c| c.borrow().session) == session {
            show("playerEditionBtn", false);
        }
    });
}

pub fn switch_edition(target_edition: String, direct_url: Option<String>) {
    if episode_identity().is_none() {
        return;
    }
    let series = STATE.with(|c| c.borrow().series.clone());
    let target_label = if target_edition == "dubbed" {
        "المدبلجة"
    } else {
        "المترجمة"
    };

    let (session, generation, controller) =
        begin_switch(&format!("الانتقال إلى النسخة {target_label}"));
    spawn_local(async move {
        let signal = controller.as_ref().map(|c| c.signal());
        let mut target_series_url = direct_url.filter(|u| !u.is_empty());
        if target_series_url.is_none() {
            if let Some(offers) = series["offers"].as_array() {
                if let Some(offer) = offers
                    .iter()
                    .find(|o| catalogue::edition(o) == target_edition)
                {
                    let u = s(offer, "url");
                    if !u.is_empty() {
                        target_series_url = Some(u);
                    }
                }
            }
        }
        if let Some(url) = target_series_url {
            switch_provider(url);
            return;
        }

        let identity = catalogue::build_series_identity(&series, &target_edition);
        let known = app::known_series();
        if let Some(candidate) =
            catalogue::find_counterpart_with_edition(&identity, &known, Some(&target_edition))
        {
            let url = if !s(&candidate, "seriesUrl").is_empty() {
                s(&candidate, "seriesUrl")
            } else {
                s(&candidate, "url")
            };
            if !url.is_empty() {
                switch_provider(url);
                return;
            }
        }

        let mut queries = edition_search_queries(&identity, &target_edition);
        queries.truncate(2);
        for q in queries {
            if let Ok(resp) =
                api::call_with_signal("/api/search/title", &[("q", q)], None, signal.as_ref()).await
            {
                if !switch_current(session, generation, &controller) {
                    return;
                }
                let batch = rows(&resp, "results");
                if let Some(candidate) = catalogue::find_counterpart_with_edition(
                    &identity,
                    &batch,
                    Some(&target_edition),
                ) {
                    let url = if !s(&candidate, "seriesUrl").is_empty() {
                        s(&candidate, "seriesUrl")
                    } else {
                        s(&candidate, "url")
                    };
                    if !url.is_empty() {
                        switch_provider(url);
                        return;
                    }
                }
            }
        }
        app::open_sheet(
            "النسخة غير متاحة",
            &format!("<p class=\"empty-note\">لم نجد النسخة {target_label} لهذا العمل حالياً. المشاهدة الحالية مستمرة.</p>"),
        );
    });
}

fn switch_provider(url: String) {
    let Some(episode) = episode_identity() else {
        return;
    };
    let is_movie = s(&episode, "mediaType") == "movie"
        || s(&episode, "type") == "movie"
        || (url.starts_with("cinemana:") && s(&episode, "seriesUrl").is_empty());
    let (session, generation, controller) = begin_switch("تجهيز النسخة البديلة");
    spawn_local(async move {
        let signal = controller.as_ref().map(|c| c.signal());
        if is_movie {
            let result = api::call_with_signal(
                "/api/episode/detail",
                &[("url", url.clone())],
                None,
                signal.as_ref(),
            )
            .await;
            if !switch_current(session, generation, &controller) {
                return;
            }
            let Ok(mut candidate) = result else {
                app::open_sheet(
                    "النسخة غير متاحة",
                    "<p class=\"empty-note\">تعذر تجهيز رابط الفيلم. المشاهدة الحالية مستمرة.</p>",
                );
                return;
            };
            if rows(&candidate, "directStreams").is_empty() {
                app::open_sheet(
                    "الرابط غير متاح",
                    "<p class=\"empty-note\">لا يتوفر رابط مباشر لهذه النسخة حالياً. المشاهدة الحالية مستمرة.</p>",
                );
                return;
            }
            let settings = snapshot();
            let restore = restore_point();
            save_history(true);
            app::close_sheet();
            if s(&candidate, "artwork").is_empty() {
                candidate["artwork"] = Value::String(art(&episode));
            }
            let candidate_clone = candidate.clone();
            STATE.with(|c| {
                let mut p = c.borrow_mut();
                p.session += 1;
                p.attempt += 1;
                p.active_url = s(&candidate, "url");
                p.episode = Some(candidate);
                p.rollback = restore;
                p.refreshed = false;
                p.next_deadline = None;
                p.next_cancelled = false;
            });
            title_ui(&candidate_clone);
            attach_subtitles(&candidate_clone);
            backdrop(&art(&candidate_clone));
            play_direct(None, settings, false);
            return;
        }

        let result = api::call_with_signal(
            "/api/series/detail",
            &[("url", url.clone())],
            None,
            signal.as_ref(),
        )
        .await;
        if !switch_current(session, generation, &controller) {
            return;
        }
        let Ok(mut series) = result else {
            app::open_sheet(
                "النسخة غير متاحة",
                "<p class=\"empty-note\">تعذر جلب الحلقات. المشاهدة الحالية مستمرة.</p>",
            );
            return;
        };
        let prev_offers = STATE.with(|c| c.borrow().series["offers"].clone());
        if !prev_offers.is_null()
            && (series["offers"].is_null()
                || series["offers"].as_array().is_some_and(Vec::is_empty))
        {
            series["offers"] = prev_offers;
        }
        let target_episodes = rows(&series, "episodes");
        let current_all = STATE.with(|c| c.borrow().episodes.clone());
        let matched =
            catalogue::match_episode_cross_season(&episode, &current_all, &target_episodes);
        let Some(matched) = matched else {
            app::open_sheet(
                "ترقيم الحلقات مختلف",
                &format!(
                    "<p class=\"empty-note\">ما غيرنا الحلقة تلقائياً حتى ما نفتح حلقة مختلفة.</p><button class=\"sheet-row\" data-player-action=\"browse-source\" data-url=\"{}\">عرض حلقات هذه النسخة</button>",
                    esc(&url)
                ),
            );
            return;
        };
        let result = api::call_with_signal(
            "/api/episode/detail",
            &[("url", s(&matched, "url"))],
            None,
            signal.as_ref(),
        )
        .await;
        if !switch_current(session, generation, &controller) {
            return;
        }
        let Ok(mut candidate) = result else {
            app::open_sheet(
                "النسخة غير متاحة",
                "<p class=\"empty-note\">تعذر تجهيز رابط الحلقة. المشاهدة الحالية مستمرة.</p>",
            );
            return;
        };
        if rows(&candidate, "directStreams").is_empty() {
            app::open_sheet(
                "الرابط غير متاح",
                "<p class=\"empty-note\">لا يتوفر رابط مباشر لهذه الحلقة حالياً. المشاهدة الحالية مستمرة.</p>",
            );
            return;
        }
        let settings = snapshot();
        let restore = restore_point();
        save_history(true);
        app::close_sheet();
        if s(&candidate, "artwork").is_empty() {
            candidate["artwork"] = Value::String(art(&episode));
        }
        let candidate_clone = candidate.clone();
        let series_for_counterpart = series.clone();
        let new_session = STATE.with(|c| {
            let mut p = c.borrow_mut();
            p.session += 1;
            p.attempt += 1;
            p.active_url = s(&candidate, "url");
            p.episode = Some(candidate);
            p.series = series;
            p.episodes = target_episodes;
            p.rollback = restore;
            p.refreshed = false;
            p.next_deadline = None;
            p.next_cancelled = false;
            p.session
        });
        title_ui(&candidate_clone);
        attach_subtitles(&candidate_clone);
        backdrop(&art(&candidate_clone));
        play_direct(None, settings, false);
        let target_edition = if catalogue::edition(&candidate_clone) == "dubbed" {
            "original"
        } else {
            "dubbed"
        };
        let prev_offer_url = STATE.with(|c| {
            let p = c.borrow();
            p.series["offers"]
                .as_array()
                .and_then(|arr| {
                    arr.iter()
                        .find(|o| catalogue::edition(o) == target_edition)
                        .map(|o| {
                            let su = s(o, "seriesUrl");
                            if su.is_empty() { s(o, "url") } else { su }
                        })
                })
                .filter(|u| !u.is_empty())
        });
        if let Some(offer_url) = prev_offer_url {
            if let Some(btn) = try_el("playerEditionBtn") {
                let _ = btn.set_attribute("data-url", &offer_url);
                let _ = btn.class_list().add_1("ready");
            }
        } else {
            if !s(&candidate_clone, "seriesUrl").is_empty() {
                proactive_resolve_player_counterpart(
                    series_for_counterpart,
                    target_edition,
                    new_session,
                );
            }
        }
    });
}

pub fn open_quality() {
    open_settings_sheet("quality");
}

pub fn open_settings_sheet(active_tab: &str) {
    let Some(episode) = current_episode() else {
        return;
    };
    let v = video();
    let cur_rate = v.playback_rate();
    let cur_fit = storage("otium_fit_mode").unwrap_or_else(|| "contain".into());
    let cur_filter = storage("zoet_video_filter").unwrap_or_else(|| "normal".into());
    let cur_offset = STATE.with(|c| c.borrow().sub_offset);
    let has_subs = v.text_tracks().is_some_and(|tracks| {
        (0..tracks.length()).any(|i| tracks.get(i).as_ref().is_some_and(subtitles::is_caption_track))
    });
    let is_locked = STATE.with(|c| c.borrow().locked);
    let is_wide = try_el("mobilePlayer").is_some_and(|e| e.class_list().contains("wide-mode"));

    let mut html = String::from("<div class=\"player-tools-sheet\">");
    html.push_str("<div class=\"player-settings-tabs pill-group\" data-pill-group=\"player-settings-tabs\" role=\"tablist\" aria-label=\"إعدادات المشغل\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for (tab_id, tab_label) in [
        ("quality", "الجودة"),
        ("speed", "السرعة"),
        ("subtitles", "الترجمة"),
        ("display", "العرض"),
    ] {
        let is_active = active_tab == tab_id;
        html.push_str(&format!(
            "<button type=\"button\" class=\"player-settings-tab {}\" role=\"tab\" aria-selected=\"{is_active}\" data-player-action=\"settings-tab\" data-tab=\"{tab_id}\">{tab_label}</button>",
            if is_active { "active" } else { "" }
        ));
    }
    html.push_str("</div>");

    // Pane 1: Quality + Audio + Edition
    html.push_str(&format!(
        "<div class=\"player-settings-pane {}\" data-settings-pane=\"quality\">",
        if active_tab == "quality" { "" } else { "hidden" }
    ));
    let levels = hls::hls_levels();
    let is_manual = storage("krmzi_quality_mode").as_deref() == Some("manual");
    let pref_quality = storage("krmzi_pref_quality").unwrap_or_default();
    if levels.len() > 1 {
        let auto_icon = if !is_manual { icons::CHECK } else { "" };
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-row\" data-player-action=\"quality-auto\"><span class=\"sheet-row-label\">{auto_icon}تلقائي (تكيف ديناميكي)</span></button>"
        ));
    }
    if !levels.is_empty() {
        for (index, height) in levels.iter().enumerate() {
            let label = if *height >= 2160 {
                "4K".to_owned()
            } else if *height > 0 {
                format!("{height}p")
            } else {
                format!("المستوى {}", index + 1)
            };
            let is_active =
                is_manual && (label == pref_quality || format!("{height}p") == pref_quality);
            let icon = if is_active { icons::CHECK } else { "" };
            html.push_str(&format!(
                "<button type=\"button\" class=\"sheet-row\" data-player-action=\"quality-hls\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{label}</span></button>"
            ));
        }
    } else {
        let streams = rows(&episode, "directStreams");
        if streams.iter().filter(|stream| stream["type"] != "hls").count() > 1 && is_manual {
            html.push_str("<button type=\"button\" class=\"sheet-row\" data-player-action=\"quality-default\"><span>الجودة الافتراضية</span></button>");
        }
        for (index, stream) in streams.iter().enumerate() {
            if stream["type"] != "hls" {
                let q_str = s(stream, "quality");
                let is_active = is_manual
                    && (q_str == pref_quality
                        || format!("{}p", quality_height(stream)) == pref_quality);
                let icon = if is_active { icons::CHECK } else { "" };
                html.push_str(&format!(
                    "<button type=\"button\" class=\"sheet-row\" data-player-action=\"quality\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{}</span></button>",
                    esc(&q_str)
                ));
            }
        }
    }
    let audio_tracks = hls::hls_audio_tracks();
    if audio_tracks.len() > 1 {
        html.push_str("<div class=\"sheet-sub-title\">المسار الصوتي</div>");
        let active = hls::current_hls_audio_track();
        for (index, name) in &audio_tracks {
            let icon = if *index == active { icons::CHECK } else { "" };
            html.push_str(&format!(
                "<button type=\"button\" class=\"sheet-row\" data-player-action=\"audio-track\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{}</span></button>",
                esc(name)
            ));
        }
    }
    let ed = catalogue::edition(&episode);
    let is_dubbed = ed == "dubbed";
    let target_ed = if is_dubbed { "original" } else { "dubbed" };
    let target_label = if is_dubbed { "المترجمة" } else { "المدبلجة" };
    let target_pill = if is_dubbed {
        format!("<span class=\"sheet-pill subbed\">{} مترجم</span>", icons::SUBTITLES)
    } else {
        format!("<span class=\"sheet-pill dubbed\">{} مدبلج</span>", icons::DUBBED)
    };
    let group = app::known_series().into_iter().find(|item| {
        s(item, "url") == s(&episode, "seriesUrl")
            || rows(item, "offers")
                .iter()
                .any(|o| s(o, "url") == s(&episode, "seriesUrl"))
    });
    let direct_url = group
        .as_ref()
        .map(|g| rows(g, "offers"))
        .unwrap_or_default()
        .iter()
        .find(|o| catalogue::edition(o) == target_ed)
        .map(|o| s(o, "url"))
        .unwrap_or_default();
    html.push_str(&format!(
        "<div class=\"sheet-sub-title\">النسخة</div>\
        <button type=\"button\" class=\"sheet-row highlight-edition\" data-player-action=\"switch-edition\" data-edition=\"{target_ed}\" data-url=\"{}\"><span>التبديل إلى النسخة {target_label}</span>{target_pill}</button></div>",
        esc(&direct_url)
    ));

    // Pane 2: Speed
    html.push_str(&format!(
        "<div class=\"player-settings-pane {}\" data-settings-pane=\"speed\">",
        if active_tab == "speed" { "" } else { "hidden" }
    ));
    html.push_str("<div class=\"sheet-sub-title\">سرعة التشغيل</div><div class=\"sheet-chip-grid pill-group\" data-pill-group=\"speed\" role=\"group\" aria-label=\"سرعة التشغيل\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for rate in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
        let active = (cur_rate - rate).abs() < 0.05;
        let label = format!("{rate}×");
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-chip-btn {}\" data-player-action=\"speed\" data-rate=\"{rate}\" aria-pressed=\"{active}\" dir=\"ltr\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div></div>");

    // Pane 3: Subtitles
    html.push_str(&format!(
        "<div class=\"player-settings-pane {}\" data-settings-pane=\"subtitles\">",
        if active_tab == "subtitles" { "" } else { "hidden" }
    ));
    html.push_str("<div class=\"sheet-sub-title\">حجم خط الترجمة</div>");
    let current_size = storage("zoet_sub_size").unwrap_or_else(|| "medium".into());
    html.push_str("<div class=\"sheet-chip-grid pill-group\" data-pill-group=\"sub-size\" role=\"group\" aria-label=\"حجم خط الترجمة\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for (sz_key, sz_label) in [
        ("small", "صغير"),
        ("medium", "متوسط"),
        ("large", "كبير"),
    ] {
        let is_active = current_size == sz_key;
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-chip-btn {}\" data-player-action=\"sub-size\" data-size=\"{sz_key}\" aria-pressed=\"{is_active}\">{sz_label}</button>",
            if is_active { "active" } else { "" }
        ));
    }
    html.push_str("</div><div class=\"sheet-sub-title\">لون خط الترجمة</div>");
    let current_color = storage("zoet_sub_color").unwrap_or_else(|| "yellow".into());
    html.push_str("<div class=\"sheet-chip-grid pill-group\" data-pill-group=\"sub-color\" role=\"group\" aria-label=\"لون خط الترجمة\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for (c_key, c_label, _) in SUB_COLORS {
        let is_active = current_color == c_key;
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-chip-btn {}\" data-player-action=\"sub-color\" data-color=\"{c_key}\" aria-pressed=\"{is_active}\">{c_label}</button>",
            if is_active { "active" } else { "" }
        ));
    }
    html.push_str("</div><div class=\"sheet-sub-title\">التزامن والملفات</div><div class=\"sheet-chip-grid\">");
    if has_subs {
        html.push_str("<button type=\"button\" class=\"sheet-chip-btn\" data-player-action=\"sub-toggle\">تشغيل / إيقاف</button>");
    }
    let offset_label = if cur_offset.abs() < 0.05 {
        "0.0ث".to_owned()
    } else {
        format!("{cur_offset:+.1}ث")
    };
    html.push_str(&format!(
        "<button type=\"button\" class=\"sheet-chip-btn\" data-player-action=\"sub-delay\" data-delta=\"-0.5\">تقديم <bdi dir=\"ltr\">-0.5</bdi>ث</button>\
        <button type=\"button\" class=\"sheet-chip-btn\" id=\"subDelayResetBtn\" data-player-action=\"sub-delay-reset\">تصفير (<bdi dir=\"ltr\">{offset_label}</bdi>)</button>\
        <button type=\"button\" class=\"sheet-chip-btn\" data-player-action=\"sub-delay\" data-delta=\"0.5\">تأخير <bdi dir=\"ltr\">+0.5</bdi>ث</button>"
    ));
    html.push_str("<button type=\"button\" class=\"sheet-chip-btn\" data-player-action=\"sub-import\">تحميل ملف <bdi dir=\"ltr\">SRT / VTT</bdi></button></div></div>");

    // Pane 4: Display & Extras
    html.push_str(&format!(
        "<div class=\"player-settings-pane {}\" data-settings-pane=\"display\">",
        if active_tab == "display" { "" } else { "hidden" }
    ));
    html.push_str("<div class=\"sheet-sub-title\">أبعاد العرض</div><div class=\"sheet-chip-grid pill-group\" data-pill-group=\"fit\" role=\"group\" aria-label=\"أبعاد العرض\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for (mode, label) in [
        ("contain", "ملاءمة"),
        ("cover", "ملء الشاشة"),
        ("fill", "تمديد"),
    ] {
        let active = cur_fit == mode;
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-chip-btn {}\" data-player-action=\"fit-mode\" data-mode=\"{mode}\" aria-pressed=\"{active}\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div><div class=\"sheet-sub-title\">فلاتر الصورة</div><div class=\"sheet-chip-grid pill-group\" data-pill-group=\"filter\" role=\"group\" aria-label=\"فلاتر الصورة\"><span class=\"pill-indicator\" aria-hidden=\"true\"></span>");
    for (id, label, _) in FILTERS {
        let active = cur_filter == id;
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-chip-btn {}\" data-player-action=\"filter-preset\" data-filter=\"{id}\" aria-pressed=\"{active}\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div><div class=\"sheet-sub-title\">أدوات</div>");
    html.push_str(&format!(
        "<button type=\"button\" class=\"sheet-row\" data-player-action=\"open-external\"><span class=\"sheet-row-label\">{}<span>مشغل خارجي (VLC / MX Player)</span></span></button>",
        icons::EXTERNAL_LINK
    ));
    html.push_str(&format!(
        "<button type=\"button\" class=\"sheet-row\" data-player-action=\"lock-touch\"><span class=\"sheet-row-label\">{}<span>{}</span></span></button>",
        icons::LOCK,
        if is_locked { "إلغاء قفل شاشة اللمس" } else { "قفل شاشة اللمس" }
    ));
    html.push_str(&format!(
        "<button type=\"button\" class=\"sheet-row\" data-player-action=\"snapshot\"><span class=\"sheet-row-label\">{}<span>التقاط لقطة شاشة (PNG)</span></span></button>",
        icons::CAMERA
    ));
    if window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.)
        >= 1024.
    {
        html.push_str(&format!(
            "<button type=\"button\" class=\"sheet-row\" data-player-action=\"toggle-theater\"><span>{}</span><span class=\"sheet-pill\">T</span></button>",
            if is_wide { "إظهار قائمة الحلقات الجانبية" } else { "وضع الشاشة العريضة" }
        ));
    }
    html.push_str("<button type=\"button\" class=\"sheet-row\" data-player-action=\"controls-help\"><span>اختصارات التحكم</span><span class=\"sheet-pill\">؟</span></button>");
    html.push_str("</div></div>");

    app::open_sheet("إعدادات المشغل", &html);
    pill::sync_now();
}

fn mark_group_active(row: &Element) {
    if let Ok(Some(group)) = row.closest(".pill-group") {
        if let Ok(buttons) = group.query_selector_all(":scope > button") {
            for i in 0..buttons.length() {
                if let Some(btn) = buttons.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let is_active = btn == *row;
                    let _ = btn.class_list().toggle_with_force("active", is_active);
                    let _ = btn.set_attribute("aria-pressed", if is_active { "true" } else { "false" });
                }
            }
        }
        pill::sync_now();
    }
}

pub fn action(row: Element) {
    let kind = row.get_attribute("data-player-action").unwrap_or_default();
    let url = row.get_attribute("data-url").unwrap_or_default();
    let index = row
        .get_attribute("data-index")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    match kind.as_str() {
        "settings-tab" => {
            let tab = row.get_attribute("data-tab").unwrap_or_else(|| "quality".into());
            mark_group_active(&row);
            if let Ok(panes) = document().query_selector_all("[data-settings-pane]") {
                for i in 0..panes.length() {
                    if let Some(pane) = panes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let show_pane =
                            pane.get_attribute("data-settings-pane").as_deref() == Some(&tab);
                        let _ = pane.class_list().toggle_with_force("hidden", !show_pane);
                    }
                }
            }
            pill::sync_now();
        }
        "episode" => {
            app::close_sheet();
            open_episode(url, None);
        }
        "retry" => {
            let url = STATE.with(|c| c.borrow().active_url.clone());
            if !url.is_empty() {
                open(url, Some(snapshot()), true);
            }
        }
        "sources" => open_sources(),
        "switch-edition" => {
            let target_edition = row.get_attribute("data-edition").unwrap_or_default();
            let direct_url = row.get_attribute("data-url").filter(|s| !s.is_empty());
            switch_edition(target_edition, direct_url);
        }
        "browse-source" => app::open_series(url),
        "season" => {
            STATE.with(|c| {
                c.borrow_mut().season = row
                    .get_attribute("data-season")
                    .unwrap_or_else(|| "1".into())
            });
            render_drawer();
        }
        "direct" => {
            app::close_sheet();
            if try_el("mobilePlayer").is_some_and(|e| e.class_list().contains("player-error")) {
                play_direct(None, snapshot(), true);
            }
        }
        "quality" => {
            let settings = snapshot();
            if let Some(ep) = current_episode() {
                if let Some(stream) = rows(&ep, "directStreams").get(index) {
                    let q = s(stream, "quality");
                    store("krmzi_quality_mode", "manual");
                    store("krmzi_pref_quality", &q);
                    app::close_sheet();
                    pill(&format!("تم تثبيت الجودة على {q}"));
                    play_direct(Some(index), settings, true);
                }
            }
        }
        "quality-auto" => {
            if hls::hls_levels().len() < 2 {
                return;
            }
            store("krmzi_quality_mode", "auto");
            hls::hls_level(-1);
            app::close_sheet();
            pill("تم تفعيل الجودة التلقائية (تكيف ديناميكي)");
        }
        "quality-default" => {
            store("krmzi_quality_mode", "auto");
            app::close_sheet();
            pill("تم تفعيل الجودة الافتراضية");
            play_direct(None, snapshot(), true);
        }
        "quality-hls" => {
            if let Some(height) = hls::hls_levels().get(index) {
                hls::hls_level(index as i32);
                store("krmzi_quality_mode", "manual");
                store("krmzi_pref_quality", &format!("{height}p"));
                app::close_sheet();
                pill(&format!("تم تثبيت الجودة على {height}p"));
            }
        }
        "audio-track" => {
            hls::set_hls_audio_track(index as i32);
            app::close_sheet();
            pill("تم تغيير المسار الصوتي");
        }
        "sub-size" => {
            if let Some(sz) = row.get_attribute("data-size") {
                store("zoet_sub_size", &sz);
                apply_sub_size();
                mark_group_active(&row);
                pill("تم ضبط حجم الترجمة");
            }
        }
        "sub-color" => {
            if let Some(c) = row.get_attribute("data-color") {
                store("zoet_sub_color", &c);
                if let Some((_, label, hex)) = SUB_COLORS.iter().find(|(id, _, _)| id == &c) {
                    apply_sub_color(hex);
                    mark_group_active(&row);
                    pill(&format!("لون الترجمة: {label}"));
                }
            }
        }
        "speed" => {
            if let Ok(rate) = row.get_attribute("data-rate").unwrap_or_default().parse::<f64>() {
                controls::set_speed(rate);
                mark_group_active(&row);
            }
        }
        "fit-mode" => {
            let mode = row
                .get_attribute("data-mode")
                .unwrap_or_else(|| "contain".into());
            controls::apply_fit_mode(&mode);
            mark_group_active(&row);
        }
        "filter-preset" => {
            let fid = row
                .get_attribute("data-filter")
                .unwrap_or_else(|| "normal".into());
            if let Some((id, label, css)) = FILTERS.iter().find(|(id, _, _)| *id == fid) {
                store("zoet_video_filter", id);
                apply_video_filter(css);
                sync_tool_states();
                mark_group_active(&row);
                pill(&format!("فلتر الصورة: {label}"));
            }
        }
        "sub-toggle" => {
            toggle_subtitles();
        }
        "sub-delay" => {
            if let Ok(delta) = row.get_attribute("data-delta").unwrap_or_default().parse::<f64>() {
                controls::adjust_sub_delay(delta);
                let cur_offset = STATE.with(|c| c.borrow().sub_offset);
                text("subDelayResetBtn", &format!("تصفير ({:+.1}ث)", cur_offset));
            }
        }
        "sub-delay-reset" => {
            controls::reset_sub_delay();
            text("subDelayResetBtn", "تصفير (+0.0ث)");
        }
        "sub-import" => {
            app::close_sheet();
            if let Some(el) =
                try_el("subFileInput").and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                el.click();
            }
        }
        "lock-touch" => {
            let locked = STATE.with(|c| c.borrow().locked);
            controls::set_touch_locked(!locked);
        }
        "snapshot" => {
            app::close_sheet();
            controls::take_snapshot();
        }
        "toggle-pip" => {
            app::close_sheet();
            controls::pip();
        }
        "toggle-theater" => {
            app::close_sheet();
            toggle_theater();
        }
        "controls-help" => controls_help(),
        "skip-intro" => controls::skip_intro(),
        "open-external" => controls::open_external_player(),
        _ => {}
    }
}
