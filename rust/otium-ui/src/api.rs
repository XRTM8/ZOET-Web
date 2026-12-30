use crate::{catalogue, search};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::future::join_all;
use gloo_timers::callback::Timeout;
use serde_json::{json, Value};
use wasm_bindgen::{closure::Closure, JsCast};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, AbortSignal, Request, RequestCache, RequestInit, Response};

struct AbortLink {
    signal: AbortSignal,
    listener: Closure<dyn FnMut()>,
}
impl Drop for AbortLink {
    fn drop(&mut self) {
        let _ = self
            .signal
            .remove_event_listener_with_callback("abort", self.listener.as_ref().unchecked_ref());
    }
}

struct RequestLifetime(AbortController);
impl Drop for RequestLifetime {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn encoded(value: &str) -> String {
    js_sys::encode_uri_component(value)
        .as_string()
        .unwrap_or_default()
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

// Cinemana decodes `urldecode(base64decode(segment))`.
// Percent-encoding the query, then base64url-encoding keeps literal '+', '%',
// '&', Arabic, and punctuation intact.
fn search_keyword(value: &str) -> String {
    let pct = percent_encode_component(value.trim());
    URL_SAFE_NO_PAD.encode(pct.as_bytes())
}

fn parameter<'a>(params: &'a [(&str, String)], name: &str) -> &'a str {
    params
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or("")
}

fn text(value: &Value, key: &str) -> String {
    match &value[key] {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => String::new(),
    }
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| text(value, key))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn rows(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .or_else(|| value["data"].as_array())
        .cloned()
        .unwrap_or_default()
}

async fn request(url: &str, signal: Option<&AbortSignal>) -> Result<Value, String> {
    let controller = AbortController::new().map_err(|_| "تعذر بدء الاتصال".to_owned())?;
    let _lifetime = RequestLifetime(controller.clone());
    let _link = if let Some(signal) = signal {
        let linked = controller.clone();
        let listener = Closure::<dyn FnMut()>::new(move || linked.abort());
        signal
            .add_event_listener_with_callback("abort", listener.as_ref().unchecked_ref())
            .map_err(|_| "تعذر بدء الاتصال".to_owned())?;
        if signal.aborted() {
            controller.abort();
        }
        Some(AbortLink {
            signal: signal.clone(),
            listener,
        })
    } else {
        None
    };
    let timed = controller.clone();
    let _timer = Timeout::new(12_000, move || timed.abort());
    let options = RequestInit::new();
    options.set_method("GET");
    options.set_cache(RequestCache::NoStore);
    options.set_signal(Some(&controller.signal()));
    let resolved_url = resolve_api_url(url);
    let request = Request::new_with_str_and_init(&resolved_url, &options)
        .map_err(|_| "رابط الطلب غير صالح".to_owned())?;
    let _ = request.headers().set("Accept", "application/json");
    let window = web_sys::window().ok_or_else(|| "المتصفح غير متاح".to_owned())?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|_| {
            if signal.is_some_and(AbortSignal::aborted) {
                "cancelled".to_owned()
            } else {
                "تعذر الاتصال بالمصدر أو انتهت مهلة الاتصال".to_owned()
            }
        })?
        .dyn_into::<Response>()
        .map_err(|_| "استجابة غير صالحة".to_owned())?;
    if !response.ok() {
        return Err(format!("المصدر غير متاح ({})", response.status()));
    }
    let body = JsFuture::from(
        response
            .text()
            .map_err(|_| "تعذر قراءة الاستجابة".to_owned())?,
    )
    .await
    .map_err(|_| "تعذر قراءة الاستجابة".to_owned())?
    .as_string()
    .unwrap_or_default();
    let data: Value =
        serde_json::from_str(&body).map_err(|_| "استجابة المصدر غير صالحة".to_owned())?;
    let failed = match &data["error"] {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.0),
        _ => true,
    };
    if data.is_null() || failed || data["status"] == false || data["isSuccess"] == false {
        return Err("المصدر غير متاح على اتصالك الحالي".to_owned());
    }
    Ok(data)
}

pub fn resolve_api_url(url: &str) -> String {
    if url.starts_with("/api/") {
        if let Some(custom) = crate::dom::storage("zoet_server_url")
            .or_else(|| crate::dom::storage("otium_server_url"))
        {
            let clean = custom.trim().trim_end_matches('/');
            let lower = clean.to_ascii_lowercase();
            if (lower.starts_with("https://") || lower.starts_with("http://"))
                && !clean.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return format!("{clean}{url}");
            }
        }
    }
    url.to_owned()
}

pub async fn request_json(url: &str, signal: Option<&AbortSignal>) -> Result<Value, String> {
    request(url, signal).await
}

async fn cinemana_request(path: &str, signal: Option<&AbortSignal>) -> Result<Value, String> {
    request(&format!("/api/cinemana?path={}", encoded(path)), signal).await
}

fn root_id(item: &Value) -> String {
    let root = text(item, "rootSeries");
    if !root.is_empty() && root != "0" {
        root
    } else {
        text(item, "nb")
    }
}

fn is_placeholder_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("loading.gif")
        || lower.contains("not_available.jpg")
        || lower.contains("defaultimages/")
}

fn clean_image_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if is_placeholder_image(trimmed) {
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if trimmed.starts_with('/') {
        format!("https://cnth2.shabakaty.com{trimmed}")
    } else {
        format!("https://cnth2.shabakaty.com/{trimmed}")
    }
}

fn artwork(item: &Value) -> String {
    for key in ["imgObjUrl", "imgMediumThumbObjUrl", "imgThumbObjUrl"] {
        let val = clean_image_url(&text(item, key));
        if !val.is_empty() {
            return val;
        }
    }
    String::new()
}

fn card_artwork(item: &Value) -> String {
    for key in ["imgMediumThumbObjUrl", "imgObjUrl", "imgThumbObjUrl"] {
        let val = clean_image_url(&text(item, key));
        if !val.is_empty() {
            return val;
        }
    }
    String::new()
}

fn normalize_sort_code(raw: &str, for_category: bool) -> &'static str {
    match raw.trim() {
        "desc" | "latest" | "default" => "desc",
        "asc" => "asc",
        "r_desc" | "year_desc" | "year" => "r_desc",
        "r_asc" => "r_asc",
        "views_desc" | "views" | "popular" => "views_desc",
        "stars_desc" | "rating" | "rating_desc" => "stars_desc",
        "title_asc" if for_category => "title_asc",
        "title_desc" if for_category => "title_desc",
        _ => "desc",
    }
}

fn parse_intro_ranges(raw: &Value) -> Vec<Value> {
    let Some(arr) = raw.as_array() else {
        return vec![];
    };
    let mut ranges = Vec::new();
    for entry in arr {
        let start = text(entry, "start").parse::<f64>().unwrap_or(-1.0);
        let end = text(entry, "end").parse::<f64>().unwrap_or(-1.0);
        if start.is_finite()
            && end.is_finite()
            && start >= 0.0
            && end > start + 1.0
            && end - start <= 600.0
        {
            ranges.push(json!({ "start": start, "end": end }));
        }
    }
    ranges.sort_by(|a, b| {
        a["start"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["start"].as_f64().unwrap_or(0.0))
    });
    ranges
}

fn quality_rank(raw: &str) -> u32 {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("4k") || lower.contains("uhd") || lower.contains("2160") {
        return 2160;
    }
    if lower.contains("2k") || lower.contains("qhd") || lower.contains("1440") {
        return 1440;
    }
    if lower.contains("fhd") || lower.contains("1080") {
        return 1080;
    }
    lower
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u32>()
        .unwrap_or(0)
}

fn format_quality_label(raw: &str) -> String {
    let h = quality_rank(raw);
    match h {
        2160 => "4K".to_owned(),
        0 => {
            if raw.trim().is_empty() {
                "تلقائي".to_owned()
            } else {
                raw.trim().to_owned()
            }
        }
        _ => format!("{h}p"),
    }
}

fn title(item: &Value) -> String {
    let name = first_text(item, &["ar_title", "en_title", "other_title"]);
    if name.is_empty() {
        "بدون عنوان".to_owned()
    } else {
        name
    }
}

fn extract_genres(item: &Value) -> Vec<String> {
    let mut genres = Vec::new();
    if let Some(cats) = item["categories"].as_array() {
        for cat in cats {
            let name = if let Some(s) = cat.as_str() {
                s.trim().to_owned()
            } else {
                first_text(cat, &["ar_title", "en_title", "name", "title"])
            };
            if !name.is_empty() && !genres.contains(&name) {
                genres.push(name);
            }
        }
    }
    genres
}

fn extract_actors(item: &Value) -> Vec<String> {
    let mut actors = Vec::new();
    if let Some(arr) = item["actors"].as_array() {
        for actor in arr.iter().take(10) {
            let name = if let Some(s) = actor.as_str() {
                s.trim().to_owned()
            } else {
                first_text(actor, &["name", "ar_name", "en_name", "title"])
            };
            if !name.is_empty() && !actors.contains(&name) {
                actors.push(name);
            }
        }
    }
    actors
}

fn extract_imdb_id(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if let Some(pos) = lower.find("tt") {
        let digits: String = lower[pos + 2..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if digits.len() >= 6 {
            return format!("tt{digits}");
        }
    }
    if lower.contains("myanimelist.net/anime/") {
        if let Some(pos) = lower.find("/anime/") {
            let digits: String = lower[pos + 7..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if !digits.is_empty() {
                return format!("mal:{digits}");
            }
        }
    }
    String::new()
}

fn extract_audio_lang(item: &Value) -> String {
    let langs = &item["videoLanguages"];
    if langs.is_object() {
        first_text(langs, &["en_title", "ar_title"])
    } else if let Some(s) = langs.as_str() {
        s.trim().to_owned()
    } else {
        String::new()
    }
}

fn card(item: &Value) -> Value {
    let movie = text(item, "kind") == "1"
        || text(item, "mediaType") == "movie"
        || text(item, "type") == "movie"
        || (text(item, "rootSeries") == "0" && text(item, "kind") != "2");
    let primary_title = title(item);
    let mut aliases: Vec<String> = Vec::new();
    for key in ["ar_title", "en_title", "other_title"] {
        let val = text(item, key);
        if !val.is_empty() && val != primary_title && !aliases.contains(&val) {
            aliases.push(val);
        }
    }
    let genres = extract_genres(item);
    let imdb_id = extract_imdb_id(&first_text(item, &["imdbUrlRef", "imdbUrl", "imdbId"]));
    let audio_lang = extract_audio_lang(item);
    let raw_year = text(item, "year");
    let year = raw_year
        .parse::<u32>()
        .ok()
        .filter(|&y| (1900..=2035).contains(&y))
        .map(|y| y.to_string())
        .unwrap_or_default();
    let thumb = card_artwork(item);
    let full_art = artwork(item);
    let mut obj = json!({
        "url": format!("cinemana:{}", text(item, "nb")),
        "title": primary_title,
        "ar_title": text(item, "ar_title"),
        "en_title": text(item, "en_title"),
        "other_title": text(item, "other_title"),
        "thumbnail": thumb,
        "artwork": full_art,
        "seriesTitle": primary_title,
        "source": "cinemana",
        "aliases": aliases,
        "edition": catalogue::edition(item),
        "mediaType": if movie { "movie" } else { "series" },
        "type": if movie { "movie" } else { "series" },
        "year": year,
        "rating": text(item, "stars"),
        "seriesUrl": if movie { String::new() } else { format!("cinemana:{}", root_id(item)) }
    });
    if !imdb_id.is_empty() {
        obj["imdbId"] = json!(imdb_id);
    }
    if !audio_lang.is_empty() {
        obj["audioLang"] = json!(audio_lang);
    }
    if !genres.is_empty() {
        obj["genres"] = json!(genres);
    }
    obj
}

fn paginated(items: Vec<Value>, page: u32, key: &str, size: usize) -> Value {
    let has_next = items.len() >= size;
    let mut result = json!({
        "page": page,
        "hasNext": has_next,
        "nextPage": if has_next { Some(page + 1) } else { None }
    });
    result[key] = Value::Array(items);
    result
}

pub async fn call(
    endpoint: &str,
    params: &[(&str, String)],
    _source: Option<&str>,
) -> Result<Value, String> {
    call_with_signal(endpoint, params, None, None).await
}

pub async fn call_with_signal(
    endpoint: &str,
    params: &[(&str, String)],
    _source: Option<&str>,
    signal: Option<&AbortSignal>,
) -> Result<Value, String> {
    let url = parameter(params, "url");
    let page = parameter(params, "page")
        .parse::<u32>()
        .unwrap_or(1)
        .clamp(1, 10_000);
    let provider_page = page - 1;
    match endpoint {
        "/api/home" => {
            let (series, movies) = futures_util::future::join(
                cinemana_request(
                    &format!("latestSeries/level/0/itemsPerPage/24/page/{provider_page}/"),
                    signal,
                ),
                cinemana_request(
                    &format!("latestMovies/level/0/itemsPerPage/24/page/{provider_page}/"),
                    signal,
                ),
            )
            .await;
            if signal.is_some_and(AbortSignal::aborted) {
                return Err("cancelled".to_owned());
            }
            if series.is_err() && movies.is_err() {
                return Err("سينمانا غير متاح على اتصالك الحالي".to_owned());
            }
            Ok(json!({
                "series": series
                    .map(|data| paginated(rows(&data).iter().map(card).collect(), page, "series", 24))
                    .unwrap_or(json!({"series": [], "page": page, "error": "cinemana_unavailable"})),
                "episodes": movies
                    .map(|data| paginated(rows(&data).iter().map(card).collect(), page, "episodes", 24))
                    .unwrap_or(json!({"episodes": [], "page": page, "error": "cinemana_unavailable"}))
            }))
        }
        "/api/series" | "/api/episodes" => {
            let movie = endpoint == "/api/episodes";
            let kind_code = if movie { 1 } else { 2 };
            let sort_param = parameter(params, "sort");
            let genre_param = parameter(params, "genre");
            let key = if movie { "episodes" } else { "series" };
            if !genre_param.is_empty() && genre_param != "all" {
                let orderby = normalize_sort_code(sort_param, true);
                let offset = (page - 1) * 30;
                let path = format!(
                    "videosByCategory?categoryID={}&orderby={orderby}&videoKind={kind_code}&offset={offset}&level=0",
                    encoded(genre_param)
                );
                let data = cinemana_request(&path, signal).await?;
                let items: Vec<Value> = data["info"]
                    .as_array()
                    .map(|arr| arr.iter().map(card).collect())
                    .unwrap_or_default();
                let has_next = items.len() >= 30;
                let mut result = json!({
                    "page": page,
                    "hasNext": has_next,
                    "nextPage": if has_next { Some(page + 1) } else { None }
                });
                result[key] = Value::Array(items);
                Ok(result)
            } else {
                let sort = normalize_sort_code(sort_param, false);
                let path = if sort == "desc" {
                    format!(
                        "{}/level/0/itemsPerPage/24/page/{provider_page}/",
                        if movie { "latestMovies" } else { "latestSeries" }
                    )
                } else {
                    format!(
                        "video/V/2/itemsPerPage/24/level/0/videoKind/{kind_code}/sortParam/{sort}/pageNumber/{provider_page}"
                    )
                };
                let data = cinemana_request(&path, signal).await?;
                Ok(paginated(
                    rows(&data).iter().map(card).collect(),
                    page,
                    key,
                    24,
                ))
            }
        }
        "/api/categories" => {
            let (main, sub) = futures_util::future::join(
                cinemana_request("mainCategories?lang=ar", signal),
                cinemana_request("subCategories?lang=ar", signal),
            )
            .await;
            let mut seen = std::collections::HashSet::new();
            let mut cats = Vec::new();
            for data in [main, sub].into_iter().flatten() {
                for row in rows(&data) {
                    let id = text(&row, "nb");
                    let name = first_text(&row, &["title", "ar_title", "en_title"]);
                    if !id.is_empty() && !name.is_empty() && seen.insert(id.clone()) {
                        cats.push(json!({ "id": id, "name": name }));
                    }
                }
            }
            Ok(json!({ "categories": cats }))
        }
        "/api/similar" => {
            let id = url
                .strip_prefix("cinemana:")
                .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| "مرجع سينمانا غير صالح".to_owned())?;
            let data = cinemana_request(&format!("relatedVideos/id/{id}"), signal).await?;
            let items: Vec<Value> = rows(&data).iter().map(card).take(14).collect();
            Ok(json!({ "items": items }))
        }
        "/api/thumbnails" => {
            let id = parameter(params, "id");
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(json!({ "sheets": [] }));
            }
            let data = cinemana_request(&format!("video_thumbnails/video_id/{id}"), signal).await?;
            let sheets: Vec<Value> = data["videoThumbnails"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let h = text(s, "height").parse::<u32>().unwrap_or(0);
                            if h < 68 {
                                return None;
                            }
                            let raw_url = first_text(s, &["sprite_url", "url"]);
                            let url = clean_image_url(&raw_url);
                            if url.is_empty() {
                                return None;
                            }
                            let rows_count = h / 68;
                            let order = text(s, "order").parse::<u32>().unwrap_or(0);
                            Some(json!({ "url": url, "rows": rows_count, "order": order }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "sheets": sheets }))
        }
        "/api/search/title" => {
            let query = parameter(params, "q")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            if query.is_empty() {
                return Ok(json!({"query": "", "page": page, "results": [], "hasNext": false, "nextPage": null}));
            }
            let path = format!(
                "video/V/2/itemsPerPage/20/video_title_search/{}/itemsPerPage/12/pageNumber/{provider_page}/level/0",
                search_keyword(&query)
            );
            let data = cinemana_request(&path, signal).await?;
            let items: Vec<Value> = rows(&data).iter().map(card).collect();
            let mut result = paginated(items, page, "results", 12);
            result["query"] = json!(query);
            Ok(result)
        }
        "/api/search" => {
            let query = parameter(params, "q")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            if query.is_empty() {
                return Ok(
                    json!({"query": "", "page": page, "results": [], "hasNext": false, "nextPage": null}),
                );
            }
            let parsed = search::parse_query(&query);
            let primary_q = if parsed.core.is_empty() {
                query.clone()
            } else {
                parsed.core.clone()
            };
            let path = format!(
                "video/V/2/itemsPerPage/20/video_title_search/{}/itemsPerPage/12/pageNumber/{provider_page}/level/0",
                search_keyword(&primary_q)
            );
            let enc_q = percent_encode_component(&query);
            let adv_movies = format!(
                "AdvancedSearch?level=0&type=movies&videoTitle={enc_q}&staffTitle={enc_q}&year=1900,2030&page={provider_page}"
            );
            let adv_series = format!(
                "AdvancedSearch?level=0&type=series&videoTitle={enc_q}&staffTitle={enc_q}&year=1900,2030&page={provider_page}"
            );
            let (primary_res, adv_movies_res, adv_series_res) = futures_util::future::join3(
                cinemana_request(&path, signal),
                cinemana_request(&adv_movies, signal),
                cinemana_request(&adv_series, signal),
            )
            .await;
            if signal.is_some_and(AbortSignal::aborted) {
                return Err("cancelled".to_owned());
            }
            let primary_err = primary_res.as_ref().err().cloned();
            let primary_rows = primary_res.map(|d| rows(&d)).unwrap_or_default();
            let any_adv_ok = adv_movies_res.is_ok() || adv_series_res.is_ok();
            if primary_err.is_some() && !any_adv_ok {
                return Err(primary_err.unwrap_or_else(|| "تعذر البحث في سينمانا".to_owned()));
            }
            let mut has_next = primary_rows.len() >= 12;
            let mut seen_adv = std::collections::HashSet::new();
            let mut items: Vec<Value> = Vec::new();
            for row in primary_rows {
                let c = card(&row);
                if let Some(u) = c["url"].as_str() {
                    if seen_adv.insert(u.to_owned()) {
                        items.push(c);
                    }
                }
            }
            for extra in [adv_movies_res, adv_series_res].into_iter().flatten() {
                let extra_rows = rows(&extra);
                has_next |= extra_rows.len() >= 12;
                for row in extra_rows {
                    let c = card(&row);
                    if let Some(u) = c["url"].as_str() {
                        if seen_adv.insert(u.to_owned()) {
                            items.push(c);
                        }
                    }
                }
            }
            let variants = search::fallback_variants(&query, &parsed);
            if page == 1 && !variants.is_empty() {
                let best_primary = items
                    .iter()
                    .map(|item| search::score_item(item, &parsed, &variants))
                    .max()
                    .unwrap_or(0);
                if items.len() < 4 || best_primary < search::STRONG_MATCH_THRESHOLD {
                    let mut seen_urls: std::collections::HashSet<String> = items
                        .iter()
                        .filter_map(|item| item["url"].as_str().map(str::to_owned))
                        .collect();
                    let extra_futures = variants.iter().take(2).map(|variant| {
                        let v_path = format!(
                            "video/V/2/itemsPerPage/20/video_title_search/{}/itemsPerPage/12/pageNumber/0/level/0",
                            search_keyword(variant)
                        );
                        async move { cinemana_request(&v_path, signal).await }
                    });
                    for extra in join_all(extra_futures).await.into_iter().flatten() {
                        let extra_rows = rows(&extra);
                        has_next |= extra_rows.len() >= 12;
                        for row in extra_rows {
                            let c = card(&row);
                            if let Some(u) = c["url"].as_str() {
                                if seen_urls.insert(u.to_owned()) {
                                    items.push(c);
                                }
                            }
                        }
                    }
                }
            }
            search::sort_by_relevance(&mut items, &parsed, &variants);
            let mut result = paginated(items, page, "results", 12);
            result["hasNext"] = json!(has_next);
            result["nextPage"] = json!(if has_next { Some(page + 1) } else { None });
            result["query"] = json!(query);
            result["cleanedQuery"] = json!(primary_q);
            Ok(result)
        }
        "/api/series/detail" | "/api/episode/detail" => {
            let id = url
                .strip_prefix("cinemana:")
                .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| "مرجع سينمانا غير صالح".to_owned())?;
            let series = endpoint == "/api/series/detail";
            let fresh = parameter(params, "fresh") == "1";
            let second_path = if series {
                format!("videoSeason/id/{id}")
            } else if fresh {
                format!("transcoddedFiles/id/{id}?_={}", js_sys::Date::now() as u64)
            } else {
                format!("transcoddedFiles/id/{id}")
            };
            let (info, data) = futures_util::future::try_join(
                cinemana_request(&format!("allVideoInfo/id/{id}"), signal),
                cinemana_request(&second_path, signal),
            )
            .await?;
            let mut result = card(&info);
            result["poster"] = json!(artwork(&info));
            result["story"] = json!(first_text(&info, &["ar_content", "en_content"]));
            result["duration"] = json!(first_text(&info, &["duration", "time"]));
            let intros = parse_intro_ranges(&info["introSkipping"]);
            if !intros.is_empty() {
                result["introRanges"] = json!(intros);
            }
            let actors = extract_actors(&info);
            if !actors.is_empty() {
                result["actors"] = json!(actors);
            }
            if series {
                let mut episodes: Vec<Value> = rows(&data)
                    .iter()
                    .map(|item| {
                        let mut episode = card(item);
                        let num = text(item, "episodeNummer");
                        let flag = text(item, "episode_flag");
                        let season = first_text(item, &["season"]);
                        let label = catalogue::episode_flag_label(&num, &flag);
                        episode["episodeNum"] = json!(if num == "0" { String::new() } else { num.clone() });
                        episode["episodeFlag"] = json!(flag);
                        episode["type"] = json!("episode");
                        episode["mediaType"] = json!("series");
                        episode["edition"] = json!(catalogue::edition(&info));
                        episode["season"] = json!(if season.is_empty() || season == "0" { "1" } else { &season });
                        episode["seriesUrl"] = json!(format!("cinemana:{}", root_id(&info)));
                        episode["title"] = json!(if label.is_empty() {
                            format!("الحلقة {num}")
                        } else {
                            label
                        });
                        episode
                    })
                    .collect();
                episodes.sort_by(|a, b| {
                    let number =
                        |value: &Value, key: &str| text(value, key).parse::<f64>().unwrap_or(0.0);
                    number(a, "season")
                        .total_cmp(&number(b, "season"))
                        .then(number(a, "episodeNum").total_cmp(&number(b, "episodeNum")))
                });
                result["episodes"] = json!(episodes);
            } else {
                let is_movie = text(&info, "kind") == "1"
                    || text(&info, "mediaType") == "movie"
                    || text(&info, "type") == "movie"
                    || (text(&info, "rootSeries") == "0" && text(&info, "kind") != "2");
                result["type"] = json!(if is_movie { "movie" } else { "episode" });
                result["mediaType"] = json!(if is_movie { "movie" } else { "series" });
                if is_movie {
                    result["seriesUrl"] = json!("");
                }
                let mut seen_urls = std::collections::HashSet::new();
                let mut streams: Vec<Value> = rows(&data)
                    .iter()
                    .filter_map(|file| {
                        let container = text(file, "container").to_lowercase();
                        let url = text(file, "videoUrl");
                        if !url.starts_with("https://")
                            || !["mp4", "m3u8", "hls"].contains(&container.as_str())
                            || !seen_urls.insert(url.clone())
                        {
                            return None;
                        }
                        let raw_q = first_text(file, &["resolution"]);
                        let label = format_quality_label(&raw_q);
                        let height = quality_rank(&raw_q);
                        let mut stream = json!({
                            "quality": label,
                            "height": height,
                            "url": url,
                            "provider": "cinemana"
                        });
                        if container == "m3u8" || container == "hls" {
                            stream["type"] = json!("hls");
                        }
                        Some(stream)
                    })
                    .collect();
                streams.sort_by(|a, b| {
                    let ha = a["height"].as_u64().unwrap_or(0);
                    let hb = b["height"].as_u64().unwrap_or(0);
                    hb.cmp(&ha)
                });
                if streams.is_empty() {
                    return Err("روابط سينمانا غير متاحة على شبكتك".to_owned());
                }
                let mut subtitles: Vec<Value> = rows(&info["translations"])
                    .iter()
                    .filter_map(|track| {
                        let url = text(track, "file");
                        let ext = text(track, "extention").to_lowercase();
                        if !matches!(ext.as_str(), "vtt" | "srt") || !url.starts_with("https://") {
                            return None;
                        }
                        let lang = text(track, "type");
                        let label = match lang.as_str() {
                            "ar" => "العربية".to_owned(),
                            "en" => "English".to_owned(),
                            _ => text(track, "name"),
                        };
                        Some(json!({ "url": url, "lang": lang, "label": label }))
                    })
                    .collect();
                subtitles.sort_by_key(|s| match text(s, "lang").as_str() {
                    "ar" => 0,
                    "en" => 1,
                    _ => 2,
                });
                result["directStreams"] = json!(streams);
                result["servers"] = json!([]);
                result["subtitles"] = json!(subtitles);
                if is_movie {
                    result["episodeNum"] = json!("");
                    result["season"] = json!("");
                    result["title"] = json!(title(&info));
                } else {
                    let num = text(&info, "episodeNummer");
                    let flag = text(&info, "episode_flag");
                    let ep_label = catalogue::episode_flag_label(&num, &flag);
                    result["episodeNum"] = json!(if num == "0" { String::new() } else { num });
                    result["episodeFlag"] = json!(flag);
                    result["season"] = json!(first_text(&info, &["season"]));
                    result["title"] = json!(if ep_label.is_empty() {
                        title(&info)
                    } else {
                        format!("{} · {ep_label}", title(&info))
                    });
                }
                result["isSuccess"] = json!(true);
            }
            Ok(result)
        }
        _ => Err("طلب سينمانا غير مدعوم".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinemana_search_preserves_special_chars_and_utf8() {
        for query in ["الخليفة", "Test / title + 2", "c++", "100%", "أنت من أحب"] {
            let encoded = search_keyword(query);
            assert!(!encoded.contains(['+', '/', '=']));
            let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).unwrap()).unwrap();
            assert_eq!(decoded, percent_encode_component(query.trim()));
        }
    }

    #[test]
    fn quality_labels_map_4k_and_standard_heights() {
        assert_eq!(format_quality_label("2160p"), "4K");
        assert_eq!(format_quality_label("mp4-4k"), "4K");
        assert_eq!(format_quality_label("1080p"), "1080p");
        assert_eq!(format_quality_label("720"), "720p");
        assert_eq!(format_quality_label("m480"), "480p");
        assert_eq!(format_quality_label(""), "تلقائي");
    }
}
