//! Player sheets, episode drawer, quality/audio/subtitle options, and edition switcher.

use super::*;
use crate::{api, app, catalogue, dom::*, icons, state};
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
                "<img src=\"{}\" alt=\"\" loading=\"lazy\" decoding=\"async\">",
                esc(artwork)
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
            &seasons
                .iter()
                .map(|s| {
                    format!(
                        "<button class=\"season-tab {}\" data-player-action=\"season\" data-season=\"{}\">الموسم {}</button>",
                        if *s == active_season { "active" } else { "" },
                        esc(s),
                        esc(s)
                    )
                })
                .collect::<String>(),
        );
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
    text("drawerCount", &format!("{} حلقة", episodes.len()));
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
    let Some(episode) = episode_identity() else {
        return;
    };
    let group = app::known_series().into_iter().find(|item| {
        s(item, "url") == s(&episode, "seriesUrl")
            || rows(item, "offers")
                .iter()
                .any(|o| s(o, "url") == s(&episode, "seriesUrl"))
    });
    let offers = group
        .as_ref()
        .map(|g| rows(g, "offers"))
        .unwrap_or_default();
    let mut content = String::new();
    let ed = catalogue::edition(&episode);
    let is_dubbed = ed == "dubbed";
    let target_ed = if is_dubbed { "original" } else { "dubbed" };
    let target_label = if is_dubbed { "المترجمة" } else { "المدبلجة" };
    let target_pill = if is_dubbed {
        format!("<span class=\"sheet-pill subbed\">{} مترجم</span>", icons::SUBTITLES)
    } else {
        format!("<span class=\"sheet-pill dubbed\">{} مدبلج</span>", icons::DUBBED)
    };
    let direct_url = offers
        .iter()
        .find(|o| catalogue::edition(o) == target_ed)
        .map(|o| s(o, "url"))
        .unwrap_or_default();
    let instant_label = if !direct_url.is_empty() { " (فوري)" } else { "" };
    content.push_str(&format!(
        "<button class=\"sheet-row highlight-edition\" data-player-action=\"switch-edition\" data-edition=\"{}\" data-url=\"{}\"><span>التبديل إلى النسخة {}{}</span>{}</button>",
        target_ed,
        esc(&direct_url),
        target_label,
        instant_label,
        target_pill
    ));
    if !rows(&episode, "directStreams").is_empty() {
        content.push_str(&format!(
            "<button class=\"sheet-row\" data-player-action=\"direct\"><span>بث سينمانا المباشر</span><span class=\"sheet-pill\">{}</span></button>",
            "يعمل الآن"
        ));
    }
    content.push_str("<p class=\"source-switch-note\">يعمل البث مباشرة من خوادم شبكتي سينمانا مع حفظ موضع وزمن المشاهدة تلقائياً عند التبديل بين المترجم والمدبلج.</p>");
    app::open_sheet("خيارات المصدر والنسخة", &content);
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
    let Some(episode) = current_episode() else {
        return;
    };
    let mut content = "<div class=\"sheet-sub-title\">جودة الفيديو</div>".to_string();
    let levels = hls::hls_levels();
    let is_manual = storage("krmzi_quality_mode").as_deref() == Some("manual");
    let pref_quality = storage("krmzi_pref_quality").unwrap_or_default();
    if levels.len() > 1 {
        let auto_icon = if !is_manual { icons::CHECK } else { "" };
        content.push_str(&format!(
            "<button class=\"sheet-row\" data-player-action=\"quality-auto\"><span class=\"sheet-row-label\">{auto_icon}تلقائي (تكيف ديناميكي)</span></button>"
        ));
    }
    if !levels.is_empty() {
        for (index, height) in levels.iter().enumerate() {
            let label = if *height > 0 {
                format!("{height}p")
            } else {
                format!("المستوى {}", index + 1)
            };
            let is_active =
                is_manual && (label == pref_quality || format!("{height}p") == pref_quality);
            let icon = if is_active { icons::CHECK } else { "" };
            content.push_str(&format!(
                "<button class=\"sheet-row\" data-player-action=\"quality-hls\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{label}</span></button>"
            ));
        }
    } else {
        let streams = rows(&episode, "directStreams");
        if streams.iter().filter(|stream| stream["type"] != "hls").count() > 1 && is_manual {
            content.push_str("<button class=\"sheet-row\" data-player-action=\"quality-default\"><span>الجودة الافتراضية</span></button>");
        }
        for (index, stream) in streams.iter().enumerate() {
            if stream["type"] != "hls" {
                let q_str = s(stream, "quality");
                let is_active = is_manual
                    && (q_str == pref_quality
                        || format!("{}p", quality_height(stream)) == pref_quality);
                let icon = if is_active { icons::CHECK } else { "" };
                content.push_str(&format!(
                    "<button class=\"sheet-row\" data-player-action=\"quality\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{}</span></button>",
                    esc(&q_str)
                ));
            }
        }
    }
    let audio_tracks = hls::hls_audio_tracks();
    if audio_tracks.len() > 1 {
        content.push_str("<div class=\"sheet-sub-title\" style=\"margin-top:14px;\">المسار الصوتي</div>");
        let active = hls::current_hls_audio_track();
        for (index, name) in &audio_tracks {
            let is_active = *index == active;
            let icon = if is_active { icons::CHECK } else { "" };
            content.push_str(&format!(
                "<button class=\"sheet-row\" data-player-action=\"audio-track\" data-index=\"{index}\"><span class=\"sheet-row-label\">{icon}{}</span></button>",
                esc(name)
            ));
        }
    }
    content.push_str("<div class=\"sheet-sub-title\" style=\"margin-top:14px;\">حجم خط الترجمة</div>");
    let current_size = storage("zoet_sub_size").unwrap_or_else(|| "medium".into());
    for (sz_key, sz_label) in [
        ("small", "صغير"),
        ("medium", "متوسط (افتراضي)"),
        ("large", "كبير"),
    ] {
        let is_active = current_size == sz_key;
        let icon = if is_active { icons::CHECK } else { "" };
        content.push_str(&format!(
            "<button class=\"sheet-row\" data-player-action=\"sub-size\" data-size=\"{sz_key}\"><span class=\"sheet-row-label\">{icon}{sz_label}</span></button>"
        ));
    }
    content.push_str("<div class=\"sheet-sub-title\" style=\"margin-top:14px;\">لون خط الترجمة</div>");
    let current_color = storage("zoet_sub_color").unwrap_or_else(|| "yellow".into());
    for (c_key, c_label, _) in SUB_COLORS {
        let is_active = current_color == c_key;
        let icon = if is_active { icons::CHECK } else { "" };
        content.push_str(&format!(
            "<button class=\"sheet-row\" data-player-action=\"sub-color\" data-color=\"{c_key}\"><span class=\"sheet-row-label\">{icon}{c_label}</span></button>"
        ));
    }
    app::open_sheet("خيارات المشغل والصوت", &content);
}

pub fn open_tools_sheet() {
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

    html.push_str("<div class=\"sheet-sub-title\">سرعة التشغيل</div><div class=\"sheet-chip-grid\">");
    for rate in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] {
        let active = (cur_rate - rate).abs() < 0.05;
        let label = if (rate - 1.0).abs() < 0.01 {
            "عادي 1×".into()
        } else {
            format!("{rate}×")
        };
        html.push_str(&format!(
            "<button class=\"sheet-chip-btn {}\" data-player-action=\"speed\" data-rate=\"{rate}\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div>");

    html.push_str("<div class=\"sheet-sub-title\">أبعاد العرض</div><div class=\"sheet-chip-grid\">");
    for (mode, label) in [
        ("contain", "الإطار الكامل"),
        ("cover", "ملء الشاشة"),
        ("fill", "تمدد"),
    ] {
        let active = cur_fit == mode;
        html.push_str(&format!(
            "<button class=\"sheet-chip-btn {}\" data-player-action=\"fit-mode\" data-mode=\"{mode}\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div>");

    html.push_str("<div class=\"sheet-sub-title\">فلاتر الصورة</div><div class=\"sheet-chip-grid\">");
    for (id, label, _) in FILTERS {
        let active = cur_filter == id;
        html.push_str(&format!(
            "<button class=\"sheet-chip-btn {}\" data-player-action=\"filter-preset\" data-filter=\"{id}\">{label}</button>",
            if active { "active" } else { "" }
        ));
    }
    html.push_str("</div>");

    html.push_str("<div class=\"sheet-sub-title\">الترجمة والتزامن</div><div class=\"sheet-chip-grid\">");
    if has_subs {
        html.push_str("<button class=\"sheet-chip-btn\" data-player-action=\"sub-toggle\">تشغيل / إيقاف الترجمة</button>");
    }
    html.push_str(&format!(
        "<button class=\"sheet-chip-btn\" data-player-action=\"sub-delay\" data-delta=\"-0.5\">تقديم -0.5ث</button>\
        <button class=\"sheet-chip-btn\" data-player-action=\"sub-delay-reset\">تصفير ({:+.1}ث)</button>\
        <button class=\"sheet-chip-btn\" data-player-action=\"sub-delay\" data-delta=\"0.5\">تأخير +0.5ث</button>",
        cur_offset
    ));
    html.push_str("<button class=\"sheet-chip-btn\" data-player-action=\"sub-import\">تحميل ملف (.srt / .vtt)</button></div>");

    html.push_str("<div class=\"sheet-sub-title\">إجراءات سريعة</div>");
    html.push_str(&format!(
        "<button class=\"sheet-row\" data-player-action=\"skip-intro\"><span class=\"sheet-row-label\">{}<span>تخطي شارة البداية (+85 ثانية)</span></span><span class=\"sheet-pill\">مقدمة [I]</span></button>",
        icons::FAST_FORWARD
    ));
    html.push_str(&format!(
        "<button class=\"sheet-row\" data-player-action=\"open-external\"><span class=\"sheet-row-label\">{}<span>تشغيل بمشغل خارجي (VLC / MX Player)</span></span><span class=\"sheet-pill\">مشغل خارجي</span></button>",
        icons::EXTERNAL_LINK
    ));
    html.push_str(&format!(
        "<button class=\"sheet-row\" data-player-action=\"lock-touch\"><span class=\"sheet-row-label\">{}<span>{}</span></span><span class=\"sheet-pill\">لمنع النقرات العرضية</span></button>",
        icons::LOCK,
        if is_locked { "إلغاء قفل شاشة اللمس" } else { "قفل شاشة اللمس" }
    ));
    html.push_str(&format!(
        "<button class=\"sheet-row\" data-player-action=\"snapshot\"><span class=\"sheet-row-label\">{}<span>التقاط صورة من المشهد</span></span><span class=\"sheet-pill\">PNG</span></button>",
        icons::CAMERA
    ));
    html.push_str("<button class=\"sheet-row\" data-player-action=\"toggle-pip\"><span>صورة داخل صورة (نافذة عائمة)</span><span class=\"sheet-pill\">PiP</span></button>");
    if window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.)
        >= 1024.
    {
        html.push_str(&format!(
            "<button class=\"sheet-row\" data-player-action=\"toggle-theater\"><span>{}</span><span class=\"sheet-pill\">T</span></button>",
            if is_wide { "إظهار قائمة الحلقات الجانبية" } else { "وضع الشاشة العريضة" }
        ));
    }
    html.push_str("<button class=\"sheet-row\" data-player-action=\"controls-help\"><span>اختصارات التحكم والريموت</span><span class=\"sheet-pill\">؟</span></button>");
    html.push_str("</div>");
    app::open_sheet("أدوات المشغل", &html);
}

pub fn action(row: Element) {
    let kind = row.get_attribute("data-player-action").unwrap_or_default();
    let url = row.get_attribute("data-url").unwrap_or_default();
    let index = row
        .get_attribute("data-index")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    match kind.as_str() {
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
                app::close_sheet();
                pill("تم ضبط حجم الترجمة");
            }
        }
        "sub-color" => {
            if let Some(c) = row.get_attribute("data-color") {
                store("zoet_sub_color", &c);
                if let Some((_, label, hex)) = SUB_COLORS.iter().find(|(id, _, _)| id == &c) {
                    apply_sub_color(hex);
                    pill(&format!("لون الترجمة: {label}"));
                }
                app::close_sheet();
            }
        }
        "speed" => {
            if let Ok(rate) = row.get_attribute("data-rate").unwrap_or_default().parse::<f64>() {
                controls::set_speed(rate);
                open_tools_sheet();
            }
        }
        "fit-mode" => {
            let mode = row
                .get_attribute("data-mode")
                .unwrap_or_else(|| "contain".into());
            controls::apply_fit_mode(&mode);
            open_tools_sheet();
        }
        "filter-preset" => {
            let fid = row
                .get_attribute("data-filter")
                .unwrap_or_else(|| "normal".into());
            if let Some((id, label, css)) = FILTERS.iter().find(|(id, _, _)| *id == fid) {
                store("zoet_video_filter", id);
                apply_video_filter(css);
                sync_tool_states();
                pill(&format!("فلتر الصورة: {label}"));
                open_tools_sheet();
            }
        }
        "sub-toggle" => {
            toggle_subtitles();
            open_tools_sheet();
        }
        "sub-delay" => {
            if let Ok(delta) = row.get_attribute("data-delta").unwrap_or_default().parse::<f64>() {
                controls::adjust_sub_delay(delta);
                open_tools_sheet();
            }
        }
        "sub-delay-reset" => {
            controls::reset_sub_delay();
            open_tools_sheet();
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
