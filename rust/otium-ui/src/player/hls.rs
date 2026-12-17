//! Scoped HLS.js adaptive streaming lifecycle and audio/quality selectors.

use super::{args, call, current, schedule_failure, STATE, video};
use crate::dom::*;
use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};

pub struct HlsSession {
    pub instance: JsValue,
    _handlers: Vec<Closure<dyn FnMut(JsValue, JsValue)>>,
}

pub fn stop_hls() {
    let previous = STATE.with(|c| c.borrow_mut().hls.take());
    if let Some(previous) = previous {
        let _ = call(&previous.instance, "destroy", &Array::new());
    }
}

pub fn install_hls(url: &str, session: u64, attempt: u64) -> bool {
    let Ok(constructor) = Reflect::get(window().as_ref(), &"Hls".into()) else {
        return false;
    };
    if call(&constructor, "isSupported", &Array::new())
        .ok()
        .and_then(|v| v.as_bool())
        != Some(true)
    {
        return false;
    }
    let Ok(constructor_fn) = constructor.clone().dyn_into::<Function>() else {
        return false;
    };
    let is_tv = is_tv_mode();
    let max_buf = if is_tv { 60. } else { 35. };
    let back_buf = if is_tv { 30. } else { 20. };
    let config = Object::new();
    for (key, value) in [
        ("enableWorker", if is_tv { JsValue::FALSE } else { JsValue::TRUE }),
        ("autoStartLoad", JsValue::FALSE),
        ("maxBufferLength", max_buf.into()),
        ("maxMaxBufferLength", 120.into()),
        ("backBufferLength", back_buf.into()),
        ("fragLoadingTimeOut", 20000.into()),
        ("manifestLoadingTimeOut", 15000.into()),
        ("fragLoadingMaxRetry", 6.into()),
        ("levelLoadingMaxRetry", 6.into()),
    ] {
        let _ = Reflect::set(&config, &key.into(), &value);
    }
    let Ok(engine) = Reflect::construct(&constructor_fn, &args(&[config.into()])) else {
        return false;
    };
    let events = Reflect::get(&constructor, &"Events".into()).unwrap_or(JsValue::UNDEFINED);
    let mut handlers = vec![];
    for name in ["MANIFEST_PARSED", "ERROR"] {
        let name = name.to_string();
        let instance = engine.clone();
        let event = Reflect::get(&events, &JsValue::from_str(&name))
            .unwrap_or_else(|_| JsValue::from_str(&name));
        let callback = Closure::wrap(Box::new(move |_event: JsValue, data: JsValue| {
            if !current(session, attempt) {
                return;
            }
            match name.as_str() {
                "ERROR" => {
                    if Reflect::get(&data, &"fatal".into())
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true)
                    {
                        schedule_failure(session, attempt);
                    }
                }
                "MANIFEST_PARSED" => {
                    let levels = Reflect::get(&instance, &"levels".into())
                        .map(|v| Array::from(&v))
                        .unwrap_or_default();
                    let manual = storage("krmzi_quality_mode").as_deref() == Some("manual");
                    let target = if manual {
                        storage("krmzi_pref_quality")
                            .unwrap_or_default()
                            .chars()
                            .take_while(char::is_ascii_digit)
                            .collect::<String>()
                            .parse::<u32>()
                            .ok()
                            .filter(|&v| v > 0)
                            .unwrap_or(720)
                    } else {
                        720
                    };
                    let mut chosen = 0;
                    let mut best = 0;
                    for (i, level) in levels.iter().enumerate() {
                        let height = Reflect::get(&level, &"height".into())
                            .ok()
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.) as u32;
                        if height <= target && height >= best {
                            chosen = i;
                            best = height;
                        }
                    }
                    let _ = Reflect::set(&instance, &"startLevel".into(), &(chosen as u32).into());
                    if manual {
                        let chosen_val = (chosen as u32).into();
                        let _ = Reflect::set(&instance, &"currentLevel".into(), &chosen_val);
                        let _ = Reflect::set(&instance, &"loadLevel".into(), &chosen_val);
                        let _ = Reflect::set(&instance, &"nextLevel".into(), &chosen_val);
                    }
                    let position = STATE.with(|c| c.borrow().settings.time);
                    let _ = call(
                        &instance,
                        "startLoad",
                        &args(&[JsValue::from_f64(if position > 0. {
                            position
                        } else {
                            -1.
                        })]),
                    );
                }
                _ => {}
            }
        }) as Box<dyn FnMut(JsValue, JsValue)>);
        let _ = call(&engine, "on", &args(&[event, callback.as_ref().clone()]));
        handlers.push(callback);
    }
    STATE.with(|c| {
        c.borrow_mut().hls = Some(HlsSession {
            instance: engine.clone(),
            _handlers: handlers,
        })
    });
    let _ = call(&engine, "loadSource", &args(&[JsValue::from_str(url)]));
    let _ = call(&engine, "attachMedia", &args(&[video().into()]));
    true
}

pub fn hls_levels() -> Vec<u32> {
    STATE.with(|c| {
        c.borrow()
            .hls
            .as_ref()
            .map(|h| {
                let levels =
                    Reflect::get(&h.instance, &"levels".into()).unwrap_or(JsValue::UNDEFINED);
                if Array::is_array(&levels) {
                    Array::from(&levels)
                        .iter()
                        .map(|level| {
                            Reflect::get(&level, &"height".into())
                                .ok()
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.) as u32
                        })
                        .collect()
                } else {
                    vec![]
                }
            })
            .unwrap_or_default()
    })
}

pub fn hls_audio_tracks() -> Vec<(i32, String)> {
    STATE.with(|c| {
        c.borrow()
            .hls
            .as_ref()
            .map(|h| {
                let tracks =
                    Reflect::get(&h.instance, &"audioTracks".into()).unwrap_or(JsValue::UNDEFINED);
                if Array::is_array(&tracks) {
                    Array::from(&tracks)
                        .iter()
                        .enumerate()
                        .map(|(i, track)| {
                            let name = Reflect::get(&track, &"name".into())
                                .ok()
                                .and_then(|v| v.as_string())
                                .or_else(|| {
                                    Reflect::get(&track, &"lang".into())
                                        .ok()
                                        .and_then(|v| v.as_string())
                                })
                                .unwrap_or_else(|| format!("مسار {}", i + 1));
                            (i as i32, name)
                        })
                        .collect()
                } else {
                    vec![]
                }
            })
            .unwrap_or_default()
    })
}

pub fn current_hls_audio_track() -> i32 {
    STATE.with(|c| {
        c.borrow()
            .hls
            .as_ref()
            .and_then(|h| {
                Reflect::get(&h.instance, &"audioTrack".into())
                    .ok()
                    .and_then(|v| v.as_f64())
                    .map(|v| v as i32)
            })
            .unwrap_or(-1)
    })
}

pub fn set_hls_audio_track(index: i32) {
    let instance = STATE.with(|c| c.borrow().hls.as_ref().map(|h| h.instance.clone()));
    if let Some(h) = instance {
        let _ = Reflect::set(&h, &"audioTrack".into(), &index.into());
    }
}

pub fn hls_level(index: i32) {
    let instance = STATE.with(|c| c.borrow().hls.as_ref().map(|h| h.instance.clone()));
    if let Some(h) = instance {
        let val: JsValue = index.into();
        let _ = Reflect::set(&h, &"currentLevel".into(), &val);
        let _ = Reflect::set(&h, &"loadLevel".into(), &val);
        let _ = Reflect::set(&h, &"nextLevel".into(), &val);
    }
}
