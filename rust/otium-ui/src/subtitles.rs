//! Subtitle engine: UTF-8/Windows-1256 SRT->VTT conversion, cue sanitization,
//! persistent sync offset, and leak-free Blob URL management.

use std::cell::RefCell;
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{Event, FileReader, HtmlVideoElement, TextTrack, TextTrackCue, TextTrackKind, TextTrackMode};

thread_local! {
    static BLOB_URLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn register_blob_url(url: String) {
    BLOB_URLS.with(|list| list.borrow_mut().push(url));
}

pub fn revoke_all_blob_urls() {
    BLOB_URLS.with(|list| {
        for url in list.borrow_mut().drain(..) {
            let _ = web_sys::Url::revoke_object_url(&url);
        }
    });
}

/// Decodes raw bytes as UTF-8, UTF-16LE/BE (BOM), or Arabic Windows-1256 fallback.
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_owned();
    }
    decode_windows_1256(bytes)
}

fn decode_windows_1256(bytes: &[u8]) -> String {
    // Full Windows-1256 upper half (0x80..=0xFF) for Arabic SRT files.
    const TABLE: [char; 128] = [
        '\u{20AC}', '\u{067E}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
        '\u{02C6}', '\u{2030}', '\u{0679}', '\u{2039}', '\u{0152}', '\u{0686}', '\u{0698}', '\u{0688}',
        '\u{06AF}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
        '\u{06A9}', '\u{2122}', '\u{0691}', '\u{203A}', '\u{0153}', '\u{200C}', '\u{200D}', '\u{06BA}',
        '\u{00A0}', '\u{060C}', '\u{00A2}', '\u{00A3}', '\u{00A4}', '\u{00A5}', '\u{00A6}', '\u{00A7}',
        '\u{00A8}', '\u{00A9}', '\u{06BE}', '\u{00AB}', '\u{00AC}', '\u{00AD}', '\u{00AE}', '\u{00AF}',
        '\u{00B0}', '\u{00B1}', '\u{00B2}', '\u{00B3}', '\u{00B4}', '\u{00B5}', '\u{00B6}', '\u{00B7}',
        '\u{00B8}', '\u{00B9}', '\u{061B}', '\u{00BB}', '\u{00BC}', '\u{00BD}', '\u{00BE}', '\u{061F}',
        '\u{06C1}', '\u{0621}', '\u{0622}', '\u{0623}', '\u{0624}', '\u{0625}', '\u{0626}', '\u{0627}',
        '\u{0628}', '\u{0629}', '\u{062A}', '\u{062B}', '\u{062C}', '\u{062D}', '\u{062E}', '\u{062F}',
        '\u{0630}', '\u{0631}', '\u{0632}', '\u{0633}', '\u{0634}', '\u{0635}', '\u{0636}', '\u{00D7}',
        '\u{0637}', '\u{0638}', '\u{0639}', '\u{063A}', '\u{0640}', '\u{0641}', '\u{0642}', '\u{0643}',
        '\u{00E0}', '\u{0644}', '\u{00E2}', '\u{0645}', '\u{0646}', '\u{0647}', '\u{0648}', '\u{00E7}',
        '\u{00E8}', '\u{00E9}', '\u{00EA}', '\u{00EB}', '\u{0649}', '\u{064A}', '\u{00EE}', '\u{00EF}',
        '\u{064B}', '\u{064C}', '\u{064D}', '\u{064E}', '\u{00F4}', '\u{064F}', '\u{0650}', '\u{00F7}',
        '\u{0651}', '\u{00F9}', '\u{0652}', '\u{00FB}', '\u{00FC}', '\u{200E}', '\u{200F}', '\u{06D2}',
    ];
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        if b < 0x80 {
            out.push(b as char);
        } else {
            out.push(TABLE[(b - 0x80) as usize]);
        }
    }
    out
}

fn strip_ass_and_font_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '{' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '}') {
                i += rel_end + 2;
                continue;
            }
        } else if ch == '<' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '>') {
                i += rel_end + 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn wrap_arabic_bidi(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_arabic = trimmed.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    let has_bidi_mark = trimmed
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '\u{202B}' | '\u{2067}' | '\u{200F}'));
    if has_arabic && !has_bidi_mark {
        format!("\u{2067}{trimmed}\u{2069}")
    } else {
        trimmed.to_owned()
    }
}

fn is_srt_timing_line(line: &str) -> bool {
    line.contains("-->") && line.contains(':')
}

fn pad_vtt_timestamp(raw: &str) -> String {
    let ts = raw.trim().replace(',', ".");
    if let Some((h, rest)) = ts.split_once(':') {
        if h.len() == 1 && h.chars().all(|c| c.is_ascii_digit()) {
            return format!("0{h}:{rest}");
        }
    }
    ts
}

fn format_vtt_timing(line: &str) -> String {
    let mut parts = line.split("-->");
    let start = pad_vtt_timestamp(parts.next().unwrap_or(""));
    let end = pad_vtt_timestamp(parts.next().unwrap_or(""));
    format!("{start} --> {end}")
}

/// Converts SRT or VTT input into clean WebVTT, stripping sequence numbers and ASS tags.
pub fn srt_to_vtt(raw: &str) -> String {
    let normalized = raw.trim_start_matches('\u{FEFF}').replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim_start().starts_with("WEBVTT") {
        return normalized
            .lines()
            .map(|line| {
                let t = line.trim();
                if t.is_empty() || t.starts_with("WEBVTT") || is_srt_timing_line(t) || t.starts_with("NOTE") {
                    line.to_owned()
                } else {
                    wrap_arabic_bidi(&strip_ass_and_font_tags(line))
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut out = String::from("WEBVTT\n\n");
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                blocks.push(std::mem::take(&mut current));
            }
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    for lines in blocks {
        let timing_idx = lines.iter().position(|l| is_srt_timing_line(l));
        let Some(idx) = timing_idx else {
            continue;
        };
        out.push_str(&format_vtt_timing(lines[idx]));
        out.push('\n');
        for text_line in &lines[idx + 1..] {
            let cleaned = wrap_arabic_bidi(&strip_ass_and_font_tags(text_line));
            if !cleaned.is_empty() {
                out.push_str(&cleaned);
                out.push('\n');
            }
        }
        out.push('\n');
    }
    out
}

pub fn is_caption_track(track: &TextTrack) -> bool {
    matches!(track.kind(), TextTrackKind::Subtitles | TextTrackKind::Captions)
}

pub fn shift_track(track: &TextTrack, delta_seconds: f64) {
    if !is_caption_track(track) {
        return;
    }
    let prev_mode = track.mode();
    if prev_mode == TextTrackMode::Disabled {
        track.set_mode(TextTrackMode::Hidden);
    }
    if let Some(cues) = track.cues() {
        for j in 0..cues.length() {
            if let Ok(cue_val) = js_sys::Reflect::get_u32(&cues, j) {
                if let Ok(cue) = cue_val.dyn_into::<TextTrackCue>() {
                    let new_start = (cue.start_time() + delta_seconds).max(0.0);
                    let new_end = (cue.end_time() + delta_seconds).max(new_start + 0.1);
                    cue.set_start_time(new_start);
                    cue.set_end_time(new_end);
                }
            }
        }
    }
    if prev_mode == TextTrackMode::Disabled {
        track.set_mode(TextTrackMode::Disabled);
    }
}

/// Applies a relative time shift to all caption tracks (showing or hidden),
/// ensuring newly enabled tracks remain synchronized.
pub fn shift_all_caption_tracks(v: &HtmlVideoElement, delta_seconds: f64) {
    let Some(tracks) = v.text_tracks() else {
        return;
    };
    for i in 0..tracks.length() {
        if let Some(track) = tracks.get(i) {
            shift_track(&track, delta_seconds);
        }
    }
}

pub fn read_file_and_attach(
    file: web_sys::File,
    on_ready: impl FnOnce(String, String) + 'static,
) {
    let name = file.name();
    let lower = name.to_lowercase();
    if !lower.ends_with(".srt") && !lower.ends_with(".vtt") {
        crate::player::pill("يرجى اختيار ملف ترجمة بصيغة .srt أو .vtt");
        return;
    }
    if file.size() > 5.0 * 1024.0 * 1024.0 {
        crate::player::pill("ملف الترجمة كبير جداً (الحد 5 ميجابايت)");
        return;
    }
    let Ok(reader) = FileReader::new() else {
        return;
    };
    let reader_clone = reader.clone();
    let mut cb = Some(on_ready);
    let onload = Closure::wrap(Box::new(move |_: Event| {
        if let Ok(result) = reader_clone.result() {
            let bytes = js_sys::Uint8Array::new(&result).to_vec();
            let decoded = decode_subtitle_bytes(&bytes);
            let vtt = srt_to_vtt(&decoded);
            if let Some(f) = cb.take() {
                f(name.clone(), vtt);
            }
        }
    }) as Box<dyn FnMut(Event)>);
    reader.set_onload(Some(onload.as_ref().unchecked_ref()));
    onload.forget();
    let _ = reader.read_as_array_buffer(&file);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_srt_and_strips_ass_tags_and_numbers() {
        let srt = "\u{FEFF}1\r\n00:00:01,500 --> 00:00:04,250\r\n{\\an8}<font color=\"#fff\">مرحباً بكم</font>\r\n\r\n2\r\n00:00:05,000 --> 00:00:07,000\r\nالسطر الثاني\r\n";
        let vtt = srt_to_vtt(srt);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.500 --> 00:00:04.250"));
        assert!(vtt.contains("مرحباً بكم"));
        assert!(!vtt.contains("{\\an8}"));
        assert!(!vtt.contains("<font"));
        assert!(!vtt.contains("\n1\n"));
    }

    #[test]
    fn isolates_arabic_cue_lines_for_bidi_safety() {
        let srt = "1\n00:00:01,000 --> 00:00:03,000\nمرحباً يا Hello!\n\n2\n00:00:04,000 --> 00:00:06,000\nPure English line.\n";
        let vtt = srt_to_vtt(srt);
        assert!(vtt.contains("\u{2067}مرحباً يا Hello!\u{2069}"));
        assert!(vtt.contains("\nPure English line.\n"));
        assert!(!vtt.contains("\u{2067}Pure English line."));
    }

    #[test]
    fn decodes_windows_1256_arabic_bytes() {
        // "مرحبا" in Windows-1256: م(0xE3) ر(0xD1) ح(0xCD) ب(0xC8) ا(0xC7)
        let bytes = [0xE3, 0xD1, 0xCD, 0xC8, 0xC7];
        assert_eq!(decode_subtitle_bytes(&bytes), "مرحبا");
    }
}
