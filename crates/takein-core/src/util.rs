//! Shared parsing helpers: dates in every format Google ever emitted,
//! RFC-2047 header decoding, filename-derived timestamps.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use std::sync::OnceLock;

/// Strip a UTF-8 BOM if present — defensive, some tooling writes them.
pub fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

/// Parse an ISO-8601 / RFC-3339 timestamp to Unix seconds.
pub fn parse_iso(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
        .or_else(|| {
            // Some Google files use "2022-10-06T23:34:57.779335Z" (fine for rfc3339)
            // or naive "2022-10-06T23:34:57"
            NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|n| n.and_utc().timestamp())
        })
}

/// Parse an RFC-2822 date (mail headers).
pub fn parse_rfc2822(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc2822(s.trim()).ok().map(|d| d.timestamp())
}

/// US timezone abbreviations that appear in My Activity HTML exports.
fn tz_offset_secs(abbr: &str) -> Option<i32> {
    Some(match abbr {
        "UTC" | "GMT" | "UT" | "Z" => 0,
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        "AKST" => -9 * 3600,
        "AKDT" => -8 * 3600,
        "HST" => -10 * 3600,
        "CET" => 3600,
        "CEST" => 2 * 3600,
        "BST" => 3600,
        _ => return None,
    })
}

/// "Dec 15, 2024, 4:03:00 PM MST" — the My Activity HTML date format.
/// Older exports use a non-breaking space before AM/PM; normalize first.
pub fn parse_activity_html_date(s: &str) -> Option<i64> {
    let cleaned = s.replace('\u{202f}', " ").replace('\u{a0}', " ");
    let cleaned = cleaned.trim();
    let (dt_part, tz_part) = cleaned.rsplit_once(' ')?;
    let offset = tz_offset_secs(tz_part)?;
    let naive = NaiveDateTime::parse_from_str(dt_part.trim(), "%b %d, %Y, %I:%M:%S %p").ok()?;
    Some(naive.and_utc().timestamp() - offset as i64)
}

/// "Monday, December 19, 2022 at 10:46:31 PM UTC" — Google Chat export format.
pub fn parse_chat_date(s: &str) -> Option<i64> {
    let cleaned = s.replace('\u{202f}', " ").replace('\u{a0}', " ");
    let cleaned = cleaned.trim();
    // Strip weekday: "Monday, December 19, 2022 at 10:46:31 PM UTC"
    let after_weekday = cleaned.split_once(", ")?.1; // "December 19, 2022 at 10:46:31 PM UTC"
    let (dt_part, tz_part) = after_weekday.rsplit_once(' ')?;
    let offset = tz_offset_secs(tz_part).unwrap_or(0);
    let naive =
        NaiveDateTime::parse_from_str(dt_part.trim(), "%B %d, %Y at %I:%M:%S %p").ok()?;
    Some(naive.and_utc().timestamp() - offset as i64)
}

/// Decode an RFC-2047 encoded-word header value ("=?UTF-8?B?...?=" etc.).
/// Plain text passes through untouched.
pub fn decode_rfc2047(input: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"=\?([^?]+)\?([bBqQ])\?([^?]*)\?=").expect("rfc2047 regex")
    });
    if !input.contains("=?") {
        return input.to_string();
    }
    // Adjacent same-charset encoded-words must be byte-concatenated BEFORE
    // charset decoding — producers split multibyte characters across the
    // 75-char encoded-word boundary.
    let mut out = String::new();
    let mut last = 0usize;
    let mut prev_was_encoded_end: Option<usize> = None;
    let mut pending: Vec<u8> = Vec::new();
    let mut pending_charset = String::new();
    let flush = |pending: &mut Vec<u8>, charset: &str, out: &mut String| {
        if pending.is_empty() {
            return;
        }
        let enc = encoding_rs::Encoding::for_label(charset.as_bytes())
            .unwrap_or(encoding_rs::UTF_8);
        let (text, _, _) = enc.decode(pending);
        out.push_str(&text);
        pending.clear();
    };
    for cap in re.captures_iter(input) {
        let m = cap.get(0).unwrap();
        let between = &input[last..m.start()];
        // Whitespace between two encoded words is dropped per RFC 2047;
        // anything else is literal text and breaks the accumulation run.
        let dropped = prev_was_encoded_end.is_some()
            && !between.is_empty()
            && between.chars().all(char::is_whitespace);
        if !between.is_empty() && !dropped {
            flush(&mut pending, &pending_charset, &mut out);
            out.push_str(between);
        }
        let charset = cap[1].to_ascii_lowercase();
        let charset = charset.split('*').next().unwrap_or("utf-8").to_string();
        let kind = cap[2].to_ascii_lowercase();
        let payload = &cap[3];
        let bytes: Vec<u8> = if kind == "b" {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(payload.trim())
                .unwrap_or_else(|_| payload.as_bytes().to_vec())
        } else {
            // Q-encoding: underscore = space
            let replaced = payload.replace('_', " ");
            quoted_printable::decode(replaced.as_bytes(), quoted_printable::ParseMode::Robust)
                .unwrap_or_else(|_| payload.as_bytes().to_vec())
        };
        if charset != pending_charset {
            flush(&mut pending, &pending_charset, &mut out);
            pending_charset = charset;
        }
        pending.extend_from_slice(&bytes);
        last = m.end();
        prev_was_encoded_end = Some(m.end());
    }
    flush(&mut pending, &pending_charset, &mut out);
    out.push_str(&input[last..]);
    out
}

/// Derive a timestamp from common camera/phone filename patterns:
/// IMG_20190704_120000, PXL_20230809_..., 20230809_222233, VID_...,
/// Screenshot_20221022-183751, IMG-20190704-WA0001, signal-2021-08-01-...
pub fn date_from_filename(name: &str) -> Option<i64> {
    static RE_LIST: OnceLock<Vec<Regex>> = OnceLock::new();
    let res = RE_LIST.get_or_init(|| {
        vec![
            // yyyymmdd[_-]hhmmss anywhere
            Regex::new(r"(20\d{2})(\d{2})(\d{2})[_-](\d{2})(\d{2})(\d{2})").unwrap(),
            // yyyy-mm-dd[- _]hh-mm-ss
            Regex::new(r"(20\d{2})-(\d{2})-(\d{2})[-_ ](\d{2})[-.](\d{2})[-.](\d{2})").unwrap(),
            // bare yyyymmdd with word boundary-ish context
            Regex::new(r"(?:^|[_-])(20\d{2})(\d{2})(\d{2})(?:[_-]|$|\.)").unwrap(),
            // yyyy-mm-dd
            Regex::new(r"(?:^|[_-])(20\d{2})-(\d{2})-(\d{2})(?:[_-]|$|\.)").unwrap(),
        ]
    });
    for (i, re) in res.iter().enumerate() {
        if let Some(c) = re.captures(name) {
            let y: i32 = c[1].parse().ok()?;
            let mo: u32 = c[2].parse().ok()?;
            let d: u32 = c[3].parse().ok()?;
            let (h, mi, s) = if i < 2 && c.len() > 6 {
                (
                    c[4].parse().unwrap_or(12),
                    c[5].parse().unwrap_or(0),
                    c[6].parse().unwrap_or(0),
                )
            } else {
                (12, 0, 0)
            };
            let date = NaiveDate::from_ymd_opt(y, mo, d)?;
            let time = chrono::NaiveTime::from_hms_opt(h, mi, s)?;
            let ts = NaiveDateTime::new(date, time).and_utc().timestamp();
            // Sanity: 2000..2100
            if (946684800..4102444800).contains(&ts) {
                return Some(ts);
            }
        }
    }
    None
}

/// Format Unix seconds as UTC "YYYY-MM" (photo timeline buckets).
pub fn ym_of(ts: i64) -> String {
    let dt = Utc.timestamp_opt(ts, 0).single().unwrap_or_else(Utc::now);
    dt.format("%Y-%m").to_string()
}

/// EXIF datetimes: raw tags use "YYYY:MM:DD HH:MM:SS" but kamadak-exif's
/// display form uses dashes — accept both. Treated as naive → UTC.
pub fn parse_exif_datetime(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .ok()
        .map(|n| n.and_utc().timestamp())
}

/// Sanitize a string into a safe Windows file/folder name.
pub fn safe_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_end_matches('.').to_string();
    if out.is_empty() {
        out = "untitled".to_string();
    }
    // Reserved device names
    let upper = out.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    if matches!(
        base,
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    ) {
        out = format!("_{out}");
    }
    if out.len() > 150 {
        let mut cut = 150;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_dates() {
        let ts = parse_activity_html_date("Dec 15, 2024, 4:03:00 PM MST").unwrap();
        // 4:03 PM MST == 23:03 UTC
        assert_eq!(ts, 1734303780);
        assert!(parse_activity_html_date("Jul 4, 2019, 9:01:22 AM UTC").is_some());
    }

    #[test]
    fn chat_dates() {
        let ts = parse_chat_date("Monday, December 19, 2022 at 10:46:31 PM UTC").unwrap();
        assert_eq!(ts, 1671489991);
    }

    #[test]
    fn filename_dates() {
        assert!(date_from_filename("20230809_222233.jpg").is_some());
        assert!(date_from_filename("IMG_20190704_120000.jpg").is_some());
        assert!(date_from_filename("PXL_20230809_123456789.jpg").is_some());
        assert!(date_from_filename("Screenshot_20221022-183751_Facebook.jpg").is_some());
        assert!(date_from_filename("IMG-20190704-WA0001.jpg").is_some());
        assert!(date_from_filename("random.jpg").is_none());
    }

    #[test]
    fn rfc2047() {
        assert_eq!(decode_rfc2047("=?UTF-8?B?SGVsbG8=?="), "Hello");
        assert_eq!(decode_rfc2047("=?utf-8?Q?caf=C3=A9?="), "café");
        assert_eq!(decode_rfc2047("plain"), "plain");
    }

    #[test]
    fn windows_names() {
        assert_eq!(safe_filename("a/b:c"), "a_b_c");
        assert_eq!(safe_filename("CON"), "_CON");
    }
}
