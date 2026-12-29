//! Player user interaction: keyboard shortcuts, TV remote navigation, touch gestures,
//! timeline scrub bar, subtitle drop/import, and screenshot/external player actions.

use super::*;
use crate::{app, subtitles};
use gloo_timers::callback::Timeout;
use js_sys::{Array, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    CanvasRenderingContext2d, DragEvent, Element, Event, HtmlCanvasElement, HtmlElement,
    HtmlInputElement, KeyboardEvent, PointerEvent,
};

pub fn set_speed(rate: f64) {
    let rate = rate.clamp(0.5, 2.0);
    video().set_playback_rate(rate);
    STATE.with(|c| c.borrow_mut().settings.rate = rate);
    pill(&format!("السرعة: {}", format_rate(rate)));
}

pub fn reveal_unlock_pill() {
    show("unlockTouchBtn", true);
    let timer = Timeout::new(2400, || {
        if STATE.with(|c| c.borrow().locked) {
            show("unlockTouchBtn", false);
        }
    });
    STATE.with(|c| c.borrow_mut().unlock_timer = Some(timer));
}

pub fn set_touch_locked(locked: bool) {
    STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.locked = locked;
        p.unlock_timer = None;
    });
    class("mobilePlayer", "touch-locked", locked);
    if locked {
        app::close_sheet();
        hide_hud();
        reveal_unlock_pill();
        pill("تم قفل شاشة اللمس");
    } else {
        show("unlockTouchBtn", false);
        show_hud(true);
        pill("تم إلغاء قفل الشاشة");
    }
}

pub fn adjust_sub_delay(delta_seconds: f64) {
    let new_offset = STATE.with(|c| {
        let mut p = c.borrow_mut();
        p.sub_offset += delta_seconds;
        p.sub_offset
    });
    subtitles::shift_all_caption_tracks(&video(), delta_seconds);
    pill(&format!("مزامنة الترجمة: {:+.2} ثانية", new_offset));
}

pub fn reset_sub_delay() {
    let offset = STATE.with(|c| c.borrow().sub_offset);
    if offset.abs() > 0.001 {
        adjust_sub_delay(-offset);
    } else {
        pill("مزامنة الترجمة: +0.00 ثانية");
    }
}

pub fn skip_intro() {
    let v = video();
    if let Some(end) = intro_end(&v) {
        v.set_current_time(end);
        progress();
        pill("تم تخطي شارة البداية");
        return;
    }
    let cur = v.current_time();
    let dur = v.duration();
    if dur > 0. && cur < dur {
        let target = (cur + 85.0).min(if dur > 90.0 { dur - 5.0 } else { dur });
        v.set_current_time(target);
        pill("تخطي شارة البداية (+85 ث)");
    }
}

pub fn open_external_player() {
    let (stream_url, title) = STATE.with(|c| {
        let p = c.borrow();
        let ep = p.episode.as_ref();
        let stream_url = ep
            .and_then(|e| {
                let streams = rows(e, "directStreams");
                streams.get(p.stream_index).map(|st| s(st, "url"))
            })
            .filter(|u| !u.is_empty())
            .or_else(|| {
                let src = video().src();
                if !src.is_empty() {
                    Some(src)
                } else {
                    None
                }
            });

        let ep_title = ep.map(|e| s(e, "title")).unwrap_or_default();
        let s_title = s(&p.series, "title");
        let full_title = if !s_title.is_empty() && !ep_title.is_empty() {
            format!("{s_title} - {ep_title}")
        } else if !ep_title.is_empty() {
            ep_title
        } else if !s_title.is_empty() {
            s_title
        } else {
            "فيديو ZOET".to_owned()
        };

        (stream_url, full_title)
    });

    let Some(url) = stream_url.filter(|u| !safe_url(u).is_empty()) else {
        pill("لا يوجد رابط بث مباشر متاح للتشغيل الخارجي");
        return;
    };

    let _ = video().pause();
    app::close_sheet();

    let native = app::native_call(
        "openExternalPlayer",
        &[JsValue::from_str(&url), JsValue::from_str(&title)],
    );
    if native.is_undefined() {
        let _ = window().open_with_url_and_target_and_features(
            &url,
            "_blank",
            "noopener,noreferrer",
        );
    }
    pill("تم فتح المشغل الخارجي");
}

pub fn take_snapshot() {
    let v = video();
    let width = v.video_width();
    let height = v.video_height();
    if width == 0 || height == 0 {
        pill("الفيديو غير متاح لالتقاط الصورة");
        return;
    }
    let Ok(canvas) = document().create_element("canvas") else {
        return;
    };
    let Ok(canvas) = canvas.dyn_into::<HtmlCanvasElement>() else {
        return;
    };
    canvas.set_width(width);
    canvas.set_height(height);
    let Ok(Some(ctx_obj)) = canvas.get_context("2d") else {
        return;
    };
    let Ok(ctx) = ctx_obj.dyn_into::<CanvasRenderingContext2d>() else {
        return;
    };
    if ctx.draw_image_with_html_video_element(&v, 0., 0.).is_err() {
        pill("تعذر التقاط لقطة الشاشة لمصدر البث");
        return;
    }
    if let Ok(data_url) = canvas.to_data_url() {
        if let Ok(link) = document().create_element("a") {
            let title = STATE.with(|c| {
                c.borrow()
                    .episode
                    .as_ref()
                    .map(|e| s(e, "title"))
                    .unwrap_or_else(|| "ZOET".into())
            });
            let clean_title: String = title
                .chars()
                .map(|ch| if matches!(ch, ' ' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { ch })
                .collect();
            let _ = link.set_attribute("href", &data_url);
            let _ = link.set_attribute(
                "download",
                &format!("ZOET_{clean_title}_{:.0}.png", v.current_time()),
            );
            if let Ok(link_el) = link.dyn_into::<HtmlElement>() {
                if let Some(body) = document().body() {
                    let _ = body.append_child(&link_el);
                    link_el.click();
                    let _ = body.remove_child(&link_el);
                } else {
                    link_el.click();
                }
                pill("تم حفظ لقطة الشاشة");
                return;
            }
        }
    }
    pill("تعذر استخراج صورة المشهد لمصدر البث");
}

pub fn fullscreen() {
    if document().fullscreen_element().is_some() {
        document().exit_fullscreen();
        bridge("setLandscape", false.into());
    } else if let Some(frame) = try_el("appFrame") {
        let _ = frame.request_fullscreen();
        bridge("setLandscape", true.into());
    }
    sync_tool_states();
}

pub fn pip() {
    let document: JsValue = document().into();
    let active =
        Reflect::get(&document, &"pictureInPictureElement".into()).unwrap_or(JsValue::NULL);
    let result = if active.is_null() || active.is_undefined() {
        call(video().as_ref(), "requestPictureInPicture", &Array::new())
    } else {
        call(&document, "exitPictureInPicture", &Array::new())
    };
    if let Ok(promise) = result {
        if let Ok(promise) = promise.dyn_into::<Promise>() {
            spawn_local(async move {
                let _ = JsFuture::from(promise).await;
            });
        }
    }
}

pub fn apply_fit_mode(mode: &str) {
    for name in ["contain", "cover", "fill"] {
        class("playerCanvas", &format!("fit-{name}"), name == mode);
    }
    store("otium_fit_mode", mode);
    sync_tool_states();
    pill(match mode {
        "cover" => "ملء الشاشة مع قص الأطراف",
        "fill" => "تمدد الفيديو",
        _ => "إظهار الفيديو بالكامل",
    });
}

fn load_subtitle_file(file: web_sys::File) {
    subtitles::read_file_and_attach(file, |file_name, vtt_text| {
        let array = js_sys::Array::new();
        array.push(&JsValue::from_str(&vtt_text));
        let Ok(blob) = web_sys::Blob::new_with_str_sequence(&array) else {
            return;
        };
        if let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) {
            subtitles::register_blob_url(url.clone());
            let v = video();
            if let Ok(node) = document().create_element("track") {
                let _ = node.set_attribute("kind", "subtitles");
                let _ = node.set_attribute("label", &format!("ترجمة: {}", file_name));
                let _ = node.set_attribute("srclang", "ar");
                let _ = node.set_attribute("src", &url);
                let _ = node.set_attribute("default", "true");
                let _ = v.append_child(&node);
                if let Some(tracks) = v.text_tracks() {
                    if let Some(last) = tracks.get(tracks.length() - 1) {
                        last.set_mode(TextTrackMode::Showing);
                    }
                }
                let offset = STATE.with(|c| c.borrow().sub_offset);
                if offset.abs() > 0.001 {
                    let v_clone = v.clone();
                    let on_load = wasm_bindgen::closure::Closure::<dyn FnMut(Event)>::new(move |_: Event| {
                        let current_offset = STATE.with(|c| c.borrow().sub_offset);
                        if current_offset.abs() > 0.001 {
                            if let Some(tracks) = v_clone.text_tracks() {
                                if let Some(last) = tracks.get(tracks.length().saturating_sub(1)) {
                                    subtitles::shift_track(&last, current_offset);
                                }
                            }
                        }
                    });
                    let _ = node.add_event_listener_with_callback(
                        "load",
                        on_load.as_ref().unchecked_ref(),
                    );
                    on_load.forget();
                }
                show("toggleSubtitlesBtn", true);
                sync_tool_states();
                pill(&format!("تم تحميل الترجمة: {}", file_name));
            }
        }
    });
}

fn keyboard(event: Event) {
    let Ok(event) = event.dyn_into::<KeyboardEvent>() else {
        return;
    };
    if !is_open() || event.ctrl_key() || event.alt_key() || event.meta_key() {
        return;
    }
    if event
        .target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .is_some_and(|e| {
            e.matches("input,textarea,select,[contenteditable=true]")
                .unwrap_or(false)
        })
    {
        return;
    }
    if !is_hidden("sheetBackdrop") {
        return;
    }
    let key = event.key().to_lowercase();
    let tv = is_tv_mode();
    if tv && ["arrowleft", "arrowright", "arrowup", "arrowdown"].contains(&key.as_str()) {
        event.prevent_default();
        remote_arrow(&key);
        return;
    }
    if tv && key == "enter" {
        event.prevent_default();
        if !is_hud_visible() {
            show_hud(true);
            focus("centerPlay");
            return;
        }
        if let Some(active) = document().active_element() {
            if active.id() == "centerPlay" {
                toggle();
                return;
            }
            if active.id() == "centerRewind" {
                seek(-10.);
                pill("-10 ثوانٍ");
                return;
            }
            if active.id() == "centerForward" {
                seek(10.);
                pill("+10 ثوانٍ");
                return;
            }
            if active
                .tag_name()
                .eq_ignore_ascii_case("BUTTON")
                || active.has_attribute("data-player-action")
            {
                if let Ok(btn) = active.dyn_into::<HtmlElement>() {
                    btn.click();
                    return;
                }
            }
        }
        toggle();
        return;
    }
    let v = video();
    let mut handled = true;
    match key.as_str() {
        "escape" => {
            if is_hud_visible() {
                hide_hud();
                return;
            }
            close();
            return;
        }
        " " | "k" | "mediaplaypause" => {
            if key == " "
                && event
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .is_some_and(|e| e.tag_name() == "BUTTON")
            {
                return;
            }
            toggle();
        }
        "j" | "mediarewind" => seek(-10.),
        "l" | "mediafastforward" => seek(10.),
        "arrowleft" => seek(if event.shift_key() { -30. } else { -5. }),
        "arrowright" => seek(if event.shift_key() { 30. } else { 5. }),
        "arrowup" => {
            let vol = (v.volume() + 0.1).clamp(0.0, 1.0);
            v.set_muted(false);
            v.set_volume(vol);
            STATE.with(|c| c.borrow_mut().settings.volume = vol);
            pill(&format!("الصوت: {}%", (vol * 100.0).round() as u32));
        }
        "arrowdown" => {
            let vol = (v.volume() - 0.1).clamp(0.0, 1.0);
            v.set_volume(vol);
            if vol <= 0.001 {
                v.set_muted(true);
            }
            STATE.with(|c| c.borrow_mut().settings.volume = vol);
            pill(&format!("الصوت: {}%", (vol * 100.0).round() as u32));
        }
        "g" => adjust_sub_delay(if event.shift_key() { -1.0 } else { -0.25 }),
        "h" => adjust_sub_delay(if event.shift_key() { 1.0 } else { 0.25 }),
        "m" => toggle_mute(),
        "f" => fullscreen(),
        "t" => toggle_theater(),
        "v" => cycle_video_filter(),
        "p" => pip(),
        "c" => {
            if event.shift_key() {
                cycle_sub_color();
            } else {
                toggle_subtitles();
            }
        }
        "q" => sheets::open_quality(),
        "s" => {
            if event.shift_key() {
                take_snapshot();
            } else {
                sheets::open_sources();
            }
        }
        "e" => sheets::all_episodes(),
        "i" => skip_intro(),
        "n" | "mediatracknext" => next_episode(),
        "a" => fit(),
        "[" | "]" => {
            let rate = (v.playback_rate() + if key == "]" { 0.25 } else { -0.25 }).clamp(0.5, 2.);
            v.set_playback_rate(rate);
            STATE.with(|c| c.borrow_mut().settings.rate = rate);
            pill(&format!("السرعة: {}", format_rate(rate)));
        }
        "?" | "/" => controls_help(),
        _ => {
            if key.len() == 1 && key.chars().all(|c| c.is_ascii_digit()) && v.duration().is_finite()
            {
                v.set_current_time(key.parse::<f64>().unwrap_or(0.) / 10. * v.duration());
                progress();
            } else {
                handled = false;
            }
        }
    }
    if handled {
        event.prevent_default();
    }
}

pub fn remote_arrow(key: &str) {
    if !is_hud_visible() {
        if key == "arrowleft" || key == "arrowright" {
            let delta = if key == "arrowleft" { -10. } else { 10. };
            seek(delta);
            pill(if delta > 0. { "+10 ثوانٍ" } else { "-10 ثوانٍ" });
            show_hud(true);
            focus("centerPlay");
            return;
        }
        if key == "arrowdown" {
            show_hud(true);
            focus("openEpisodesSheetBtn");
            return;
        }
        show_hud(true);
        focus("centerPlay");
        return;
    }

    let curr_id = document()
        .active_element()
        .map(|e| e.id())
        .unwrap_or_default();
    match curr_id.as_str() {
        "centerPlay" | "centerRewind" | "centerForward" => {
            if key == "arrowdown" {
                focus("openEpisodesSheetBtn");
                return;
            }
            if key == "arrowup" {
                focus("dismissPlayerBtn");
                return;
            }
            if key == "arrowleft" {
                if curr_id == "centerForward" {
                    focus("centerPlay");
                } else if curr_id == "centerPlay" {
                    focus("centerRewind");
                }
                return;
            }
            if key == "arrowright" {
                if curr_id == "centerRewind" {
                    focus("centerPlay");
                } else if curr_id == "centerPlay" {
                    focus("centerForward");
                }
                return;
            }
        }
        "dismissPlayerBtn" | "playerFavBtn" => {
            if key == "arrowdown" {
                focus("centerPlay");
                return;
            }
            if key == "arrowleft" || key == "arrowright" {
                if curr_id == "dismissPlayerBtn" {
                    focus("playerFavBtn");
                } else {
                    focus("dismissPlayerBtn");
                }
                return;
            }
        }
        "openEpisodesSheetBtn"
        | "openSettingsSheetBtn"
        | "toggleSubtitlesBtn"
        | "bottomPlayBtn" => {
            if key == "arrowup" {
                focus("centerPlay");
                return;
            }
            let bottom_btns: Vec<&str> = [
                "bottomPlayBtn",
                "openEpisodesSheetBtn",
                "toggleSubtitlesBtn",
                "openSettingsSheetBtn",
            ]
            .into_iter()
            .filter(|id| {
                try_el(id).is_some_and(|e| {
                    !e.class_list().contains("hidden")
                        && e.closest(".is-movie .series-only-ctrl").ok().flatten().is_none()
                })
            })
            .collect();
            if let Some(pos) = bottom_btns.iter().position(|&id| id == curr_id) {
                if key == "arrowright" && pos + 1 < bottom_btns.len() {
                    focus(bottom_btns[pos + 1]);
                    return;
                }
                if key == "arrowleft" && pos > 0 {
                    focus(bottom_btns[pos - 1]);
                    return;
                }
            }
        }
        _ => {
            if key == "arrowup" {
                focus("centerPlay");
                return;
            }
        }
    }

    let Some(player_el) = try_el("mobilePlayer") else {
        return;
    };
    let Ok(nodes) =
        player_el.query_selector_all("button,input,select,[tabindex='0'],[role='slider']")
    else {
        return;
    };
    let nodes = (0..nodes.length())
        .filter_map(|index| nodes.item(index)?.dyn_into::<HtmlElement>().ok())
        .filter(|node| {
            node.offset_width() > 0
                && node.offset_height() > 0
                && !node.has_attribute("disabled")
                && node.closest(".hidden,.hud-hidden").ok().flatten().is_none()
        })
        .collect::<Vec<_>>();
    let Some(current) = document().active_element() else {
        focus("centerPlay");
        return;
    };
    if !nodes
        .iter()
        .any(|node| node.unchecked_ref::<Element>() == &current)
    {
        focus("centerPlay");
        return;
    }
    let rect = current.get_bounding_client_rect();
    let horizontal = key == "arrowleft" || key == "arrowright";
    let sign = if key == "arrowleft" || key == "arrowup" {
        -1.
    } else {
        1.
    };
    let mut ranked = nodes
        .iter()
        .filter(|node| node.unchecked_ref::<Element>() != &current)
        .filter_map(|node| {
            let other = node.get_bounding_client_rect();
            let dx = other.x() + other.width() / 2. - rect.x() - rect.width() / 2.;
            let dy = other.y() + other.height() / 2. - rect.y() - rect.height() / 2.;
            let distance = if horizontal { dx } else { dy } * sign;
            if distance <= 2. {
                return None;
            }
            let side = if horizontal { dy.abs() } else { dx.abs() };
            Some((distance + side * 1.5, node))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, next)) = ranked.first() {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = next.focus_with_options(&options);
        next.scroll_into_view_with_bool(false);
    }
}

fn pointer_seek(event: &PointerEvent) {
    let Some(bar) = try_el("timelineBar") else {
        return;
    };
    let rect = bar.get_bounding_client_rect();
    let v = video();
    if v.duration().is_finite() && rect.width() > 0. {
        v.set_current_time(
            ((event.client_x() as f64 - rect.left()) / rect.width()).clamp(0., 1.) * v.duration(),
        );
        progress();
        show_hud(true);
    }
}

fn gestures() {
    on("gesturesLayer", "pointerdown", |event| {
        let Ok(event) = event.dyn_into::<PointerEvent>() else {
            return;
        };
        if STATE.with(|c| c.borrow().locked) {
            reveal_unlock_pill();
            return;
        }
        let v = video();
        let gesture = Gesture {
            x: event.client_x() as f64,
            y: event.client_y() as f64,
            at: now(),
            moved: false,
            hold: false,
            previous_rate: v.playback_rate(),
        };
        let hold = Timeout::new(350, || {
            let enable = STATE.with(|c| {
                let mut p = c.borrow_mut();
                if p.gesture.moved || p.locked || video().paused() {
                    return false;
                }
                p.gesture.hold = true;
                true
            });
            if enable {
                video().set_playback_rate(2.);
                show("speed2xPill", true);
            }
        });
        STATE.with(|c| {
            let mut p = c.borrow_mut();
            p.gesture = gesture;
            p.hold = Some(hold);
        });
        if let Some(layer) = try_el("gesturesLayer") {
            let _ = layer.set_pointer_capture(event.pointer_id());
        }
    });
    on("gesturesLayer", "pointermove", |event| {
        let Ok(event) = event.dyn_into::<PointerEvent>() else {
            return;
        };
        if !try_el("gesturesLayer").is_some_and(|l| l.has_pointer_capture(event.pointer_id())) {
            return;
        }
        let gesture = STATE.with(|c| c.borrow().gesture.clone());
        if gesture.hold {
            return;
        }
        let dx = event.client_x() as f64 - gesture.x;
        let dy = event.client_y() as f64 - gesture.y;
        if !gesture.moved && (dx.abs() > 10. || dy.abs() > 10.) {
            STATE.with(|c| {
                let mut p = c.borrow_mut();
                p.gesture.moved = true;
                p.hold = None;
            });
        }
    });
    for name in ["pointerup", "pointercancel"] {
        let cancel = name == "pointercancel";
        on("gesturesLayer", name, move |event| {
            let Ok(event) = event.dyn_into::<PointerEvent>() else {
                return;
            };
            if let Some(layer) = try_el("gesturesLayer") {
                if layer.has_pointer_capture(event.pointer_id()) {
                    let _ = layer.release_pointer_capture(event.pointer_id());
                }
            }
            let gesture = STATE.with(|c| {
                let mut p = c.borrow_mut();
                p.hold = None;
                p.gesture.clone()
            });
            if gesture.hold {
                video().set_playback_rate(gesture.previous_rate);
                show("speed2xPill", false);
                return;
            }
            if cancel || gesture.moved || STATE.with(|c| c.borrow().locked) {
                return;
            }

            if is_hud_visible() {
                hide_hud();
                STATE.with(|c| {
                    let mut p = c.borrow_mut();
                    p.tap_timer = None;
                    p.last_tap = 0.;
                });
            } else {
                let double = STATE.with(|c| {
                    let mut p = c.borrow_mut();
                    let is_double = gesture.at - p.last_tap < 280. && p.last_tap > 0.;
                    p.last_tap = if is_double { 0. } else { gesture.at };
                    is_double
                });
                if double {
                    STATE.with(|c| {
                        c.borrow_mut().tap_timer = None;
                    });
                    if let Some(layer) = try_el("gesturesLayer") {
                        let rect = layer.get_bounding_client_rect();
                        let forward = gesture.x - rect.left() >= rect.width() / 2.;
                        seek(if forward { 10. } else { -10. });
                        pill(if forward { "+10 ث" } else { "-10 ث" });
                    }
                } else {
                    let timer = Timeout::new(290, || {
                        show_hud(true);
                    });
                    STATE.with(|c| {
                        c.borrow_mut().tap_timer = Some(timer);
                    });
                }
            }
        });
    }
}

pub fn bind_controls() {
    on("dismissPlayerBtn", "click", |_| close());
    on("centerPlay", "click", |_| toggle());
    on("bottomPlayBtn", "click", |_| toggle());
    on("centerRewind", "click", |_| {
        seek(-10.);
        show_hud(true);
    });
    on("bottomRewindBtn", "click", |_| {
        seek(-10.);
        show_hud(true);
    });
    on("centerForward", "click", |_| {
        seek(10.);
        show_hud(true);
    });
    on("bottomForwardBtn", "click", |_| {
        seek(10.);
        show_hud(true);
    });
    on("volumeSlider", "input", |_| {
        if let Some(slider) =
            try_el("volumeSlider").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            let vol = slider.value().parse::<f64>().unwrap_or(1.0).clamp(0.0, 1.0);
            let v = video();
            v.set_volume(vol);
            v.set_muted(vol <= 0.001);
            STATE.with(|c| {
                let mut p = c.borrow_mut();
                p.settings.volume = vol;
                p.settings.muted = vol <= 0.001;
            });
            sync_tool_states();
        }
    });
    on("skipIntroBtn", "click", |_| {
        let v = video();
        if let Some(end) = intro_end(&v) {
            v.set_current_time(end);
            progress();
        }
    });
    on("openSettingsSheetBtn", "click", |_| sheets::open_settings_sheet("quality"));
    on("openEpisodesSheetBtn", "click", |_| sheets::all_episodes());
    on("toggleSubtitlesBtn", "click", |_| toggle_subtitles());
    on("toggleMuteBtn", "click", |_| toggle_mute());
    on("toggleFullscreenBtn", "click", |_| fullscreen());
    on("togglePipBtn", "click", |_| pip());
    on("lockTouchBtn", "click", |_| set_touch_locked(true));
    on("unlockTouchBtn", "click", |_| set_touch_locked(false));
    listen(document().as_ref(), "fullscreenchange", |_| sync_tool_states());
    on("playerFavBtn", "click", |_| {
        if let Some(ep) = current_episode() {
            app::toggle_favorite(&ep);
            title_ui(&ep);
        }
    });
    on("drawerEpisodeSearch", "input", |_| sheets::render_drawer());
    on("autoNextPlayBtn", "click", |_| next_episode());
    on("autoNextCancelBtn", "click", |_| {
        STATE.with(|c| {
            let mut p = c.borrow_mut();
            p.next_deadline = None;
            p.next_cancelled = true;
        });
        show("autoNextCard", false);
    });
    on("timelineBar", "pointerdown", |event| {
        if let Ok(event) = event.dyn_into::<PointerEvent>() {
            event.prevent_default();
            if let Some(bar) = try_el("timelineBar") {
                let _ = bar.set_pointer_capture(event.pointer_id());
            }
            pointer_seek(&event);
        }
    });
    on("timelineBar", "pointermove", |event| {
        if let Ok(event) = event.dyn_into::<PointerEvent>() {
            let Some(bar) = try_el("timelineBar") else {
                return;
            };
            let rect = bar.get_bounding_client_rect();
            let v = video();
            if v.duration().is_finite() && rect.width() > 0. {
                let ratio = ((event.client_x() as f64 - rect.left()) / rect.width()).clamp(0., 1.);
                update_hover_preview(ratio, v.duration());
            }
            if bar.has_pointer_capture(event.pointer_id()) {
                pointer_seek(&event);
            }
        }
    });
    on("timelineBar", "pointerleave", |_| show("timelineHoverWrap", false));
    for ev in ["pointerup", "pointercancel"] {
        on("timelineBar", ev, |event| {
            if let Ok(event) = event.dyn_into::<PointerEvent>() {
                if let Some(bar) = try_el("timelineBar") {
                    if bar.has_pointer_capture(event.pointer_id()) {
                        let _ = bar.release_pointer_capture(event.pointer_id());
                    }
                }
            }
        });
    }
    on("playerCanvas", "dragover", |event| {
        if let Ok(event) = event.dyn_into::<DragEvent>() {
            event.prevent_default();
        }
    });
    on("playerCanvas", "drop", |event| {
        if let Ok(event) = event.dyn_into::<DragEvent>() {
            event.prevent_default();
            if let Some(file) = event
                .data_transfer()
                .and_then(|dt| dt.files())
                .and_then(|f| f.item(0))
            {
                load_subtitle_file(file);
            }
        }
    });
    on("subFileInput", "change", |_| {
        if let Some(input) = try_el("subFileInput").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        {
            if let Some(file) = input.files().and_then(|f| f.item(0)) {
                load_subtitle_file(file);
            }
            input.set_value("");
        }
    });
    for event in ["pointerleave", "focusout"] {
        on("playerHudBottom", event, |_| {
            if is_open()
                && !try_el("playerHudBottom")
                    .is_some_and(|e| e.class_list().contains("hud-hidden"))
                && !STATE.with(|c| c.borrow().locked)
            {
                show_hud(true);
            }
        });
    }
    on("playerCanvas", "pointermove", |event| {
        if let Ok(event) = event.dyn_into::<PointerEvent>() {
            if event.pointer_type() == "mouse" {
                show_hud(true);
            }
        }
    });
    on("timelineBar", "keydown", |event| {
        if is_tv_mode() {
            return;
        }
        if let Ok(event) = event.dyn_into::<KeyboardEvent>() {
            if ["ArrowLeft", "ArrowRight"].contains(&event.key().as_str()) {
                event.prevent_default();
                event.stop_propagation();
                seek(if event.key() == "ArrowLeft" { -5. } else { 5. });
            }
        }
    });
    listen(document().as_ref(), "click", |event| {
        if let Some(row) = event
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|e| e.closest("[data-player-action]").ok().flatten())
        {
            event.prevent_default();
            sheets::action(row);
        }
    });
    listen(document().as_ref(), "keydown", keyboard);
    listen(window().as_ref(), "pagehide", |_| save_history(true));
    gestures();
}
