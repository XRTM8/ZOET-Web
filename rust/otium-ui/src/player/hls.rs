//! Scoped HLS.js adaptive streaming lifecycle with transient retry, media-error
//! recovery, expired-link (401/403/410) refresh, and audio/quality selectors.

use super::{args, call, current, refresh_expired_link, schedule_failure, video, STATE};
use crate::dom::*;
use gloo_timers::callback::Timeout;
use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};

pub struct HlsSession {
    pub instance: JsValue,
    pub media_recoveries: u8,
    pub network_retries: u8,
    pub retry_timer: Option<Timeout>,
    _handlers: Vec<Closure<dyn FnMut(JsValue, JsValue)>>,
}

pub fn stop_hls() {
    let previous = STATE.with(|c| c.borrow_mut().hls.take());
    if let Some(mut previous) = previous {
        previous.retry_timer = None;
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
        ("fragLoadingMaxRetry", 4.into()),
        ("levelLoadingMaxRetry", 4.into()),
    ] {
        let _ = Reflect::set(&config, &key.into(), &value);
    }
    let Ok(engine) = Reflect::construct(&constructor_fn, &args(&[config.into()])) else {
        return false;
    };
    let events = Reflect::get(&constructor, &"Events".into()).unwrap_or(JsValue::UNDEFINED);
    let error_types = Reflect::get(&constructor, &"ErrorTypes".into()).unwrap_or(JsValue::UNDEFINED);
    let media_err_type = Reflect::get(&error_types, &"MEDIA_ERROR".into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "mediaError".into());
    let net_err_type = Reflect::get(&error_types, &"NETWORK_ERROR".into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "networkError".into());

    let mut handlers = vec![];
    for name in ["MANIFEST_PARSED", "ERROR"] {
        let name = name.to_string();
        let instance = engine.clone();
        let media_err_type = media_err_type.clone();
        let net_err_type = net_err_type.clone();
        let event = Reflect::get(&events, &JsValue::from_str(&name))
            .unwrap_or_else(|_| JsValue::from_str(&name));
        let callback = Closure::wrap(Box::new(move |_event: JsValue, data: JsValue| {
            if !current(session, attempt) {
                return;
            }
            match name.as_str() {
                "ERROR" => {
                    let fatal = Reflect::get(&data, &"fatal".into())
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true);
                    if !fatal {
                        return;
                    }
                    let err_type = Reflect::get(&data, &"type".into())
                        .ok()
                        .and_then(|v| v.as_string())
                        .unwrap_or_default();
                    let status_code = Reflect::get(&data, &"response".into())
                        .ok()
                        .and_then(|resp| Reflect::get(&resp, &"code".into()).ok())
                        .and_then(|v| v.as_f64())
                        .map(|n| n as u16)
                        .unwrap_or(0);

                    if err_type == net_err_type && matches!(status_code, 401 | 403 | 410) {
                        if refresh_expired_link(session, attempt) {
                            return;
                        }
                        schedule_failure(session, attempt);
                        return;
                    }

                    if err_type == media_err_type {
                        let recover = STATE.with(|c| {
                            let mut p = c.borrow_mut();
                            let hls = p.hls.as_mut()?;
                            if hls.media_recoveries < 2 {
                                hls.media_recoveries += 1;
                                Some(hls.instance.clone())
                            } else {
                                None
                            }
                        });
                        if let Some(inst) = recover {
                            let _ = call(&inst, "recoverMediaError", &Array::new());
                            return;
                        }
                    }

                    if err_type == net_err_type {
                        let retry_delay = STATE.with(|c| {
                            let mut p = c.borrow_mut();
                            let hls = p.hls.as_mut()?;
                            if hls.network_retries < 2 {
                                hls.network_retries += 1;
                                Some(if hls.network_retries == 1 { 600 } else { 1500 })
                            } else {
                                None
                            }
                        });
                        if let Some(delay_ms) = retry_delay {
                            let inst_retry = instance.clone();
                            let timer = Timeout::new(delay_ms, move || {
                                if current(session, attempt) {
                                    let _ = call(
                                        &inst_retry,
                                        "startLoad",
                                        &args(&[JsValue::from_f64(-1.)]),
                                    );
                                }
                            });
                            STATE.with(|c| {
                                if let Some(hls) = c.borrow_mut().hls.as_mut() {
                                    hls.retry_timer = Some(timer);
                                }
                            });
                            return;
                        }
                    }

                    schedule_failure(session, attempt);
                }
                "MANIFEST_PARSED" => {
                    STATE.with(|c| {
                        if let Some(hls) = c.borrow_mut().hls.as_mut() {
                            hls.network_retries = 0;
                        }
                    });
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
            media_recoveries: 0,
            network_retries: 0,
            retry_timer: None,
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
