//! Read API for the viewers. Every query is paged — the UI never receives
//! more than a screenful of rows.

use crate::parsers::mail::read_message_bytes;
use crate::source::SourcePool;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub id: i64,
    pub kind: String,
    pub display_name: String,
    pub root_path: String,
    pub item_count: i64,
    pub total_size: i64,
    pub date_min: Option<i64>,
    pub date_max: Option<i64>,
    pub health: Value,
}

pub fn services(conn: &Connection) -> Result<Vec<ServiceInfo>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, display_name, root_path, item_count, total_size, date_min, date_max, health_json
         FROM services ORDER BY total_size DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(ServiceInfo {
            id: r.get(0)?,
            kind: r.get(1)?,
            display_name: r.get(2)?,
            root_path: r.get(3)?,
            item_count: r.get(4)?,
            total_size: r.get(5)?,
            date_min: r.get(6)?,
            date_max: r.get(7)?,
            health: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or(Value::Array(vec![])),
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

// ============================== Photos ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineMonth {
    pub ym: String,
    pub count: i64,
    pub start_index: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotosSummary {
    pub total: i64,
    pub months: Vec<TimelineMonth>,
}

/// Grid order: taken_at DESC (NULLs last), id as tiebreaker.
const PHOTO_ORDER: &str =
    "ORDER BY (taken_at IS NULL) ASC, taken_at DESC, id ASC";

pub fn photos_summary(conn: &Connection) -> Result<PhotosSummary> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))?;
    let mut stmt = conn.prepare(&format!(
        "SELECT strftime('%Y-%m', taken_at, 'unixepoch') AS ym, COUNT(*)
         FROM media WHERE taken_at IS NOT NULL
         GROUP BY ym ORDER BY ym DESC"
    ))?;
    let counts: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut months = Vec::with_capacity(counts.len());
    let mut acc = 0i64;
    for (ym, c) in counts {
        months.push(TimelineMonth {
            ym,
            count: c,
            start_index: acc,
        });
        acc += c;
    }
    Ok(PhotosSummary { total, months })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: i64,
    pub file_name: String,
    pub taken_at: Option<i64>,
    pub is_video: bool,
    pub is_edited: bool,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

pub fn photos_page(conn: &Connection, offset: i64, limit: i64) -> Result<Vec<MediaItem>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, file_name, taken_at, is_video, is_edited, width, height
         FROM media {PHOTO_ORDER} LIMIT ?1 OFFSET ?2"
    ))?;
    let rows = stmt.query_map(params![limit, offset], |r| {
        Ok(MediaItem {
            id: r.get(0)?,
            file_name: r.get(1)?,
            taken_at: r.get(2)?,
            is_video: r.get::<_, i64>(3)? != 0,
            is_edited: r.get::<_, i64>(4)? != 0,
            width: r.get(5)?,
            height: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDetail {
    pub id: i64,
    pub file_name: String,
    pub taken_at: Option<i64>,
    pub is_video: bool,
    pub is_edited: bool,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub entry_path: String,
    pub archive_path: String,
    pub taken_src: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub description: Option<String>,
    pub favorited: bool,
    pub albums: Vec<String>,
    pub sidecar_path: Option<String>,
    pub original_id: Option<i64>,
    pub edited_id: Option<i64>,
    pub motion_partner_id: Option<i64>,
    pub size_bytes: i64,
    pub mime: String,
}

pub fn photo_detail(conn: &Connection, id: i64) -> Result<MediaDetail> {
    let mut detail = conn.query_row(
        "SELECT m.id, m.file_name, m.taken_at, m.is_video, m.is_edited, m.width, m.height,
                f.entry_path, a.path, m.taken_src, m.lat, m.lon, m.description, m.favorited,
                m.original_media_id, m.edited_media_id, m.motion_partner_file_id, f.size, m.mime,
                m.sidecar_file_id
         FROM media m JOIN files f ON f.id = m.file_id JOIN archives a ON a.id = f.archive_id
         WHERE m.id = ?1",
        [id],
        |r| {
            Ok(MediaDetail {
                id: r.get(0)?,
                file_name: r.get(1)?,
                taken_at: r.get(2)?,
                is_video: r.get::<_, i64>(3)? != 0,
                is_edited: r.get::<_, i64>(4)? != 0,
                width: r.get(5)?,
                height: r.get(6)?,
                entry_path: r.get(7)?,
                archive_path: r.get(8)?,
                taken_src: r.get(9)?,
                lat: r.get(10)?,
                lon: r.get(11)?,
                description: r.get(12)?,
                favorited: r.get::<_, i64>(13)? != 0,
                albums: Vec::new(),
                sidecar_path: None,
                original_id: r.get(14)?,
                edited_id: r.get(15)?,
                motion_partner_id: r.get(16)?,
                size_bytes: r.get(17)?,
                mime: r.get(18)?,
            })
        },
    )?;
    let sidecar_fid: Option<i64> = conn.query_row(
        "SELECT sidecar_file_id FROM media WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    if let Some(fid) = sidecar_fid {
        detail.sidecar_path = conn
            .query_row("SELECT entry_path FROM files WHERE id = ?1", [fid], |r| {
                r.get(0)
            })
            .optional()?;
    }
    let mut stmt = conn.prepare(
        "SELECT al.title FROM album_media am JOIN albums al ON al.id = am.album_id WHERE am.media_id = ?1",
    )?;
    detail.albums = stmt
        .query_map([id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(detail)
}

/// (archive_id, entry_path, mime, size) for streaming a media row's bytes.
pub fn media_source(conn: &Connection, media_id: i64) -> Result<(i64, String, String, i64)> {
    Ok(conn.query_row(
        "SELECT f.archive_id, f.entry_path, m.mime, f.size
         FROM media m JOIN files f ON f.id = m.file_id WHERE m.id = ?1",
        [media_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?)
}

/// Same for a raw file row (keep attachments, voice audio, contact photos).
pub fn file_source(conn: &Connection, file_id: i64) -> Result<(i64, String, String, i64)> {
    Ok(conn.query_row(
        "SELECT archive_id, entry_path, entry_path, size FROM files WHERE id = ?1",
        [file_id],
        |r| {
            let path: String = r.get(1)?;
            Ok((
                r.get(0)?,
                path.clone(),
                crate::source::mime_for(&path).to_string(),
                r.get(3)?,
            ))
        },
    )?)
}

// ============================== Mail ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelInfo {
    pub id: i64,
    pub name: String,
    pub count: i64,
}

pub fn mail_labels(conn: &Connection) -> Result<Vec<LabelInfo>> {
    let mut stmt = conn.prepare(
        "SELECT l.id, l.name, COUNT(ml.message_id)
         FROM mail_labels l LEFT JOIN mail_message_labels ml ON ml.label_id = l.id
         GROUP BY l.id ORDER BY l.name",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(LabelInfo {
            id: r.get(0)?,
            name: r.get(1)?,
            count: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailRow {
    pub id: i64,
    pub date: Option<i64>,
    pub from_addr: String,
    pub subject: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailPage {
    pub rows: Vec<MailRow>,
    pub total: i64,
}

pub fn mail_list(
    conn: &Connection,
    label_id: Option<i64>,
    offset: i64,
    limit: i64,
) -> Result<MailPage> {
    let (total, rows) = match label_id {
        Some(lid) => {
            let total: i64 = conn.query_row(
                "SELECT COUNT(*) FROM mail_message_labels WHERE label_id = ?1",
                [lid],
                |r| r.get(0),
            )?;
            let mut stmt = conn.prepare(
                "SELECT m.id, m.date, m.from_addr, m.subject
                 FROM mail_messages m JOIN mail_message_labels ml ON ml.message_id = m.id
                 WHERE ml.label_id = ?1
                 ORDER BY (m.date IS NULL) ASC, m.date DESC, m.id ASC LIMIT ?2 OFFSET ?3",
            )?;
            let rows: Vec<MailRow> = stmt
                .query_map(params![lid, limit, offset], map_mail_row)?
                .collect::<std::result::Result<_, _>>()?;
            (total, rows)
        }
        None => {
            let total: i64 =
                conn.query_row("SELECT COUNT(*) FROM mail_messages", [], |r| r.get(0))?;
            let mut stmt = conn.prepare(
                "SELECT id, date, from_addr, subject FROM mail_messages
                 ORDER BY (date IS NULL) ASC, date DESC, id ASC LIMIT ?1 OFFSET ?2",
            )?;
            let rows: Vec<MailRow> = stmt
                .query_map(params![limit, offset], map_mail_row)?
                .collect::<std::result::Result<_, _>>()?;
            (total, rows)
        }
    };
    Ok(MailPage { rows, total })
}

fn map_mail_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MailRow> {
    Ok(MailRow {
        id: r.get(0)?,
        date: r.get(1)?,
        from_addr: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
        subject: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub size_bytes: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailFull {
    pub id: i64,
    pub date: Option<i64>,
    pub from_addr: String,
    pub to_addr: String,
    pub subject: String,
    pub labels: Vec<String>,
    pub body_html: Option<String>,
    pub body_text: Option<String>,
    pub attachments: Vec<Attachment>,
}

pub fn mail_message(conn: &Connection, pool: &SourcePool, id: i64) -> Result<MailFull> {
    let (date, from_addr, to_addr, subject): (
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = conn.query_row(
        "SELECT date, from_addr, to_addr, subject FROM mail_messages WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT l.name FROM mail_message_labels ml JOIN mail_labels l ON l.id = ml.label_id
         WHERE ml.message_id = ?1 ORDER BY l.name",
    )?;
    let labels: Vec<String> = stmt
        .query_map([id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;

    let raw = read_message_bytes(conn, pool, id)?;
    use mail_parser::MimeHeaders as _;
    let parsed = mail_parser::MessageParser::default().parse(&raw);
    let (body_html, body_text, attachments) = match &parsed {
        Some(msg) => {
            let html = msg.body_html(0).map(|c| sanitize_html(&c));
            let text = msg.body_text(0).map(|c| c.to_string());
            let atts = msg
                .attachments()
                .map(|a| Attachment {
                    name: a
                        .attachment_name()
                        .unwrap_or("attachment")
                        .to_string(),
                    mime: a
                        .content_type()
                        .map(|ct| {
                            format!(
                                "{}/{}",
                                ct.ctype(),
                                ct.subtype().unwrap_or("octet-stream")
                            )
                        })
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    size_bytes: a.contents().len() as i64,
                })
                .collect();
            (html, text, atts)
        }
        None => (
            None,
            Some(String::from_utf8_lossy(&raw).to_string()),
            Vec::new(),
        ),
    };
    Ok(MailFull {
        id,
        date,
        from_addr: from_addr.unwrap_or_default(),
        to_addr: to_addr.unwrap_or_default(),
        subject: subject.unwrap_or_default(),
        labels,
        body_html,
        body_text,
        attachments,
    })
}

/// Extract one attachment's (name, mime, bytes) from a message, using the
/// same enumeration order as `mail_message`'s attachment list.
pub fn mail_attachment(
    conn: &Connection,
    pool: &SourcePool,
    message_id: i64,
    index: usize,
) -> Result<(String, String, Vec<u8>)> {
    use mail_parser::MimeHeaders as _;
    let raw = read_message_bytes(conn, pool, message_id)?;
    let parsed = mail_parser::MessageParser::default()
        .parse(&raw)
        .ok_or_else(|| anyhow::anyhow!("message {message_id} failed to parse"))?;
    let att = parsed
        .attachments()
        .nth(index)
        .ok_or_else(|| anyhow::anyhow!("message {message_id} has no attachment #{index}"))?;
    let name = att.attachment_name().unwrap_or("attachment").to_string();
    let mime = att
        .content_type()
        .map(|ct| {
            format!(
                "{}/{}",
                ct.ctype(),
                ct.subtype().unwrap_or("octet-stream")
            )
        })
        .unwrap_or_else(|| crate::source::mime_for(&name).to_string());
    Ok((name, mime, att.contents().to_vec()))
}

/// Strip scripts and remote-loading vectors; the reader iframe is also fully
/// sandboxed, this is defense in depth.
fn sanitize_html(html: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static EVENT: OnceLock<Regex> = OnceLock::new();
    static REMOTE_IMG: OnceLock<Regex> = OnceLock::new();
    let script = SCRIPT.get_or_init(|| Regex::new(r"(?is)<script.*?</script>").unwrap());
    let event = EVENT.get_or_init(|| Regex::new(r#"(?i)\son\w+\s*=\s*("[^"]*"|'[^']*')"#).unwrap());
    let remote =
        REMOTE_IMG.get_or_init(|| Regex::new(r#"(?i)(src|background)\s*=\s*["']https?://"#).unwrap());
    let out = script.replace_all(html, "");
    let out = event.replace_all(&out, "");
    let out = remote.replace_all(&out, "data-blocked-$1=\"https://");
    out.to_string()
}

// ============================== Contacts ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactRow {
    pub id: i64,
    pub display_name: String,
    pub group_name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub orgs: Vec<String>,
    pub has_photo: bool,
}

pub fn contacts_list(conn: &Connection, search: &str) -> Result<Vec<ContactRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, display_name, group_name, emails_json, phones_json, orgs_json,
                (photo_b64 IS NOT NULL) FROM contacts ORDER BY display_name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(ContactRow {
            id: r.get(0)?,
            display_name: r.get(1)?,
            group_name: r.get(2)?,
            emails: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
            phones: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            orgs: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            has_photo: r.get::<_, i64>(6)? != 0,
        })
    })?;
    let all: Vec<ContactRow> = rows.collect::<std::result::Result<_, _>>()?;
    if search.is_empty() {
        return Ok(all);
    }
    let q = search.to_lowercase();
    Ok(all
        .into_iter()
        .filter(|c| {
            c.display_name.to_lowercase().contains(&q)
                || c.emails.iter().any(|e| e.to_lowercase().contains(&q))
                || c.phones.iter().any(|p| p.contains(&q))
        })
        .collect())
}

pub fn contact_photo(conn: &Connection, id: i64) -> Result<Option<Vec<u8>>> {
    use base64::Engine as _;
    let b64: Option<String> = conn.query_row(
        "SELECT photo_b64 FROM contacts WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    Ok(b64.and_then(|b| {
        base64::engine::general_purpose::STANDARD
            .decode(b.replace(['\n', '\r', ' '], ""))
            .ok()
    }))
}

// ============================== Calendar ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarInfo {
    pub name: String,
    pub count: i64,
}

pub fn calendars_list(conn: &Connection) -> Result<Vec<CalendarInfo>> {
    let mut stmt = conn.prepare(
        "SELECT calendar_name, COUNT(*) FROM events GROUP BY calendar_name ORDER BY COUNT(*) DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(CalendarInfo {
            name: r.get(0)?,
            count: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventRow {
    pub id: i64,
    pub calendar_name: String,
    pub start: i64,
    pub end: Option<i64>,
    pub all_day: bool,
    pub summary: String,
    pub location: Option<String>,
    pub is_recurring_instance: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsPage {
    pub rows: Vec<EventRow>,
    pub total: i64,
    /// Rows with start > now (they sort first in the DESC agenda); the UI
    /// lands the scroll just past them, on "today".
    pub future_count: i64,
}

pub fn events_page(
    conn: &Connection,
    calendar_name: Option<&str>,
    offset: i64,
    limit: i64,
) -> Result<EventsPage> {
    let now = chrono::Utc::now().timestamp();
    let future_count: i64 = match calendar_name {
        Some(cal) => conn.query_row(
            "SELECT COUNT(*) FROM events WHERE calendar_name = ?1 AND start > ?2",
            rusqlite::params![cal, now],
            |r| r.get(0),
        )?,
        None => conn.query_row(
            "SELECT COUNT(*) FROM events WHERE start > ?1",
            [now],
            |r| r.get(0),
        )?,
    };
    let (total, rows) = match calendar_name {
        Some(cal) => {
            let total: i64 = conn.query_row(
                "SELECT COUNT(*) FROM events WHERE calendar_name = ?1",
                [cal],
                |r| r.get(0),
            )?;
            let mut stmt = conn.prepare(
                "SELECT id, calendar_name, start, end, all_day, summary, location, is_recurring_instance
                 FROM events WHERE calendar_name = ?1 ORDER BY start DESC LIMIT ?2 OFFSET ?3",
            )?;
            let rows: Vec<EventRow> = stmt
                .query_map(params![cal, limit, offset], map_event)?
                .collect::<std::result::Result<_, _>>()?;
            (total, rows)
        }
        None => {
            let total: i64 = conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
            let mut stmt = conn.prepare(
                "SELECT id, calendar_name, start, end, all_day, summary, location, is_recurring_instance
                 FROM events ORDER BY start DESC LIMIT ?1 OFFSET ?2",
            )?;
            let rows: Vec<EventRow> = stmt
                .query_map(params![limit, offset], map_event)?
                .collect::<std::result::Result<_, _>>()?;
            (total, rows)
        }
    };
    Ok(EventsPage {
        rows,
        total,
        future_count,
    })
}

fn map_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<EventRow> {
    Ok(EventRow {
        id: r.get(0)?,
        calendar_name: r.get(1)?,
        start: r.get(2)?,
        end: r.get(3)?,
        all_day: r.get::<_, i64>(4)? != 0,
        summary: r.get(5)?,
        location: r.get(6)?,
        is_recurring_instance: r.get::<_, i64>(7)? != 0,
    })
}

// ============================== Keep ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepNote {
    pub id: i64,
    pub title: String,
    pub text_content: Option<String>,
    pub list_items: Option<Value>,
    pub color: String,
    pub pinned: bool,
    pub archived: bool,
    pub trashed: bool,
    pub labels: Vec<String>,
    pub edited_at: Option<i64>,
    pub attachments: Value,
}

pub fn keep_notes(
    conn: &Connection,
    label: Option<&str>,
    include_archived: bool,
) -> Result<Vec<KeepNote>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, text_content, list_json, color, pinned, archived, trashed,
                labels_json, edited_at, attachments_json
         FROM keep_notes WHERE trashed = 0
         ORDER BY pinned DESC, (edited_at IS NULL) ASC, edited_at DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(KeepNote {
            id: r.get(0)?,
            title: r.get(1)?,
            text_content: r.get(2)?,
            list_items: r
                .get::<_, Option<String>>(3)?
                .and_then(|s| serde_json::from_str(&s).ok()),
            color: r.get(4)?,
            pinned: r.get::<_, i64>(5)? != 0,
            archived: r.get::<_, i64>(6)? != 0,
            trashed: r.get::<_, i64>(7)? != 0,
            labels: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
            edited_at: r.get(9)?,
            attachments: serde_json::from_str(&r.get::<_, String>(10)?)
                .unwrap_or(Value::Array(vec![])),
        })
    })?;
    let all: Vec<KeepNote> = rows.collect::<std::result::Result<_, _>>()?;
    Ok(all
        .into_iter()
        .filter(|n| include_archived || !n.archived)
        .filter(|n| match label {
            Some(l) => n.labels.iter().any(|x| x == l),
            None => true,
        })
        .collect())
}

// ============================== Histories ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCategory {
    pub category: String,
    pub count: i64,
    pub date_min: Option<i64>,
    pub date_max: Option<i64>,
}

pub fn history_categories(conn: &Connection) -> Result<Vec<HistoryCategory>> {
    let mut stmt = conn.prepare(
        "SELECT category, COUNT(*), MIN(ts), MAX(ts) FROM history_items
         GROUP BY category ORDER BY COUNT(*) DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(HistoryCategory {
            category: r.get(0)?,
            count: r.get(1)?,
            date_min: r.get(2)?,
            date_max: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: i64,
    pub category: String,
    pub ts: Option<i64>,
    pub title: String,
    pub url: Option<String>,
    pub subtitle: Option<String>,
    pub detail: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub rows: Vec<HistoryItem>,
    pub total: i64,
}

pub fn history_page(
    conn: &Connection,
    category: &str,
    offset: i64,
    limit: i64,
    search: &str,
) -> Result<HistoryPage> {
    let like = format!("%{}%", search.replace('%', "\\%").replace('_', "\\_"));
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM history_items WHERE category = ?1 AND (?2 = '%%' OR title LIKE ?2 ESCAPE '\\' OR subtitle LIKE ?2 ESCAPE '\\')",
        params![category, like],
        |r| r.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT id, category, ts, title, url, subtitle, detail_json FROM history_items
         WHERE category = ?1 AND (?2 = '%%' OR title LIKE ?2 ESCAPE '\\' OR subtitle LIKE ?2 ESCAPE '\\')
         ORDER BY (ts IS NULL) ASC, ts DESC, id ASC LIMIT ?3 OFFSET ?4",
    )?;
    let rows = stmt.query_map(params![category, like, limit, offset], |r| {
        Ok(HistoryItem {
            id: r.get(0)?,
            category: r.get(1)?,
            ts: r.get(2)?,
            title: r.get(3)?,
            url: r.get(4)?,
            subtitle: r.get(5)?,
            detail: r
                .get::<_, Option<String>>(6)?
                .and_then(|s| serde_json::from_str(&s).ok()),
        })
    })?;
    Ok(HistoryPage {
        rows: rows.collect::<std::result::Result<_, _>>()?,
        total,
    })
}

// ============================== Location / Places ==============================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocMonth {
    pub ym: String,
    pub day_count: i64,
    pub distance_m: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocSummary {
    pub point_count: i64,
    pub visit_count: i64,
    pub trip_count: i64,
    pub date_min: Option<i64>,
    pub date_max: Option<i64>,
    pub months: Vec<LocMonth>,
    /// Center of gravity of the heat grid — a sane initial map view.
    pub center_lat: f64,
    pub center_lon: f64,
}

pub fn loc_summary(conn: &Connection) -> Result<LocSummary> {
    let point_count: i64 = conn.query_row("SELECT COUNT(*) FROM loc_points", [], |r| r.get(0))?;
    let visit_count: i64 = conn.query_row("SELECT COUNT(*) FROM loc_visits", [], |r| r.get(0))?;
    let trip_count: i64 = conn.query_row("SELECT COUNT(*) FROM loc_trips", [], |r| r.get(0))?;
    let (date_min, date_max): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT MIN(t), MAX(t) FROM (
            SELECT MIN(ts) t FROM loc_points UNION ALL SELECT MAX(ts) FROM loc_points
            UNION ALL SELECT MIN(ts_start) FROM loc_visits UNION ALL SELECT MAX(ts_start) FROM loc_visits
            UNION ALL SELECT MIN(ts_start) FROM loc_trips UNION ALL SELECT MAX(ts_start) FROM loc_trips
        )",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT substr(day, 1, 7) ym, COUNT(*), SUM(distance_m) FROM loc_days
         GROUP BY ym ORDER BY ym",
    )?;
    let months: Vec<LocMonth> = stmt
        .query_map([], |r| {
            Ok(LocMonth {
                ym: r.get(0)?,
                day_count: r.get(1)?,
                distance_m: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    // Weighted center from the coarsest heat tier (a handful of rows).
    let (center_lat, center_lon): (f64, f64) = conn
        .query_row(
            "SELECT COALESCE(SUM(lat * cnt) / NULLIF(SUM(cnt), 0), 0),
                    COALESCE(SUM(lon * cnt) / NULLIF(SUM(cnt), 0), 0)
             FROM loc_heat WHERE z = (SELECT MIN(z) FROM loc_heat)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0.0, 0.0));
    Ok(LocSummary {
        point_count,
        visit_count,
        trip_count,
        date_min,
        date_max,
        months,
        center_lat,
        center_lon,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocDay {
    pub day: String,
    pub point_count: i64,
    pub visit_count: i64,
    pub trip_count: i64,
    pub distance_m: i64,
}

/// Days of one month ("2024-07") that have any location data.
pub fn loc_days(conn: &Connection, ym: &str) -> Result<Vec<LocDay>> {
    let mut stmt = conn.prepare(
        "SELECT day, point_count, visit_count, trip_count, distance_m FROM loc_days
         WHERE day LIKE ?1 ORDER BY day",
    )?;
    let rows = stmt.query_map([format!("{ym}-%")], |r| {
        Ok(LocDay {
            day: r.get(0)?,
            point_count: r.get(1)?,
            visit_count: r.get(2)?,
            trip_count: r.get(3)?,
            distance_m: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocVisit {
    pub id: i64,
    pub ts_start: i64,
    pub ts_end: i64,
    pub lat: f64,
    pub lon: f64,
    pub name: Option<String>,
    pub address: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocTrip {
    pub id: i64,
    pub ts_start: i64,
    pub ts_end: i64,
    pub activity: String,
    pub distance_m: Option<i64>,
    /// [[lat, lon], …]
    pub path: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocDayDetail {
    pub day: String,
    pub visits: Vec<LocVisit>,
    pub trips: Vec<LocTrip>,
    /// Raw GPS track for the day, [[ts, lat, lon], …], downsampled.
    pub track: Vec<[f64; 3]>,
}

/// Local-time [start, end) of a YYYY-MM-DD day, matching loc_days grouping.
fn day_bounds(day: &str) -> Result<(i64, i64)> {
    use chrono::{Local, NaiveDate, TimeZone};
    let d = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|e| anyhow::anyhow!("bad day {day}: {e}"))?;
    let start = Local
        .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .ok_or_else(|| anyhow::anyhow!("bad local time for {day}"))?;
    let end = Local
        .from_local_datetime(&(d + chrono::Days::new(1)).and_hms_opt(0, 0, 0).unwrap())
        .latest()
        .ok_or_else(|| anyhow::anyhow!("bad local time for {day}"))?;
    Ok((start.timestamp(), end.timestamp()))
}

const MAX_TRACK_POINTS: usize = 2000;

pub fn loc_day(conn: &Connection, day: &str) -> Result<LocDayDetail> {
    let (t0, t1) = day_bounds(day)?;

    let mut stmt = conn.prepare(
        "SELECT id, ts_start, ts_end, lat, lon, name, address, confidence FROM loc_visits
         WHERE ts_start >= ?1 AND ts_start < ?2 ORDER BY ts_start",
    )?;
    let visits: Vec<LocVisit> = stmt
        .query_map(params![t0, t1], |r| {
            Ok(LocVisit {
                id: r.get(0)?,
                ts_start: r.get(1)?,
                ts_end: r.get(2)?,
                lat: r.get(3)?,
                lon: r.get(4)?,
                name: r.get(5)?,
                address: r.get(6)?,
                confidence: r.get(7)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT id, ts_start, ts_end, activity, distance_m, path_json FROM loc_trips
         WHERE ts_start >= ?1 AND ts_start < ?2 ORDER BY ts_start",
    )?;
    let trips: Vec<LocTrip> = stmt
        .query_map(params![t0, t1], |r| {
            Ok(LocTrip {
                id: r.get(0)?,
                ts_start: r.get(1)?,
                ts_end: r.get(2)?,
                activity: r.get(3)?,
                distance_m: r.get(4)?,
                path: serde_json::from_str(&r.get::<_, String>(5)?)
                    .unwrap_or(Value::Array(vec![])),
            })
        })?
        .collect::<std::result::Result<_, _>>()?;

    // Downsample the raw track with a fixed stride so a dense day still
    // renders instantly. The unique index (ts, lat, lon) drives the range scan.
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM loc_points WHERE ts >= ?1 AND ts < ?2",
        params![t0, t1],
        |r| r.get(0),
    )?;
    let stride = ((n as usize).div_ceil(MAX_TRACK_POINTS)).max(1) as i64;
    let mut stmt = conn.prepare(
        "SELECT ts, lat, lon FROM (
            SELECT ts, lat, lon, ROW_NUMBER() OVER (ORDER BY ts) rn
            FROM loc_points WHERE ts >= ?1 AND ts < ?2
         ) WHERE (rn - 1) % ?3 = 0 ORDER BY ts",
    )?;
    let track: Vec<[f64; 3]> = stmt
        .query_map(params![t0, t1, stride], |r| {
            Ok([
                r.get::<_, i64>(0)? as f64,
                r.get::<_, f64>(1)?,
                r.get::<_, f64>(2)?,
            ])
        })?
        .collect::<std::result::Result<_, _>>()?;

    Ok(LocDayDetail {
        day: day.to_string(),
        visits,
        trips,
        track,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatCell {
    pub lat: f64,
    pub lon: f64,
    pub cnt: i64,
}

const MAX_HEAT_CELLS: i64 = 20_000;

/// Heat cells inside a bbox, at the grid tier that fits the display zoom.
/// `zoom` is the MapLibre zoom level; cells come from the tier giving roughly
/// 8×8 cells per on-screen tile.
pub fn loc_heat(
    conn: &Connection,
    zoom: f64,
    min_lat: f64,
    min_lon: f64,
    max_lat: f64,
    max_lon: f64,
) -> Result<Vec<HeatCell>> {
    let tiers = crate::parsers::location::HEAT_TIERS;
    let want = (zoom.max(0.0) as u32 + 3) as u8;
    let z = tiers
        .iter()
        .copied()
        .find(|&t| t >= want)
        .unwrap_or(*tiers.last().unwrap());

    // bbox → mercator cell range (clamped; no antimeridian wrap in v1).
    let side = (1u64 << z) as f64;
    let merc = |lat: f64, lon: f64| -> (f64, f64) {
        let x = (lon + 180.0) / 360.0;
        let lat = lat.clamp(-85.05112878, 85.05112878);
        let s = lat.to_radians().sin();
        let y = 0.5 - ((1.0 + s) / (1.0 - s)).ln() / (4.0 * std::f64::consts::PI);
        (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
    };
    let (x0, y1) = merc(min_lat, min_lon); // min lat → max merc y
    let (x1, y0) = merc(max_lat, max_lon);
    let cx0 = (x0 * side).floor() as i64;
    let cx1 = (x1 * side).ceil() as i64;
    let cy0 = (y0 * side).floor() as i64;
    let cy1 = (y1 * side).ceil() as i64;

    let mut stmt = conn.prepare_cached(
        "SELECT lat, lon, cnt FROM loc_heat
         WHERE z = ?1 AND cx BETWEEN ?2 AND ?3 AND cy BETWEEN ?4 AND ?5
         ORDER BY cnt DESC LIMIT ?6",
    )?;
    let rows = stmt.query_map(params![z, cx0, cx1, cy0, cy1, MAX_HEAT_CELLS], |r| {
        Ok(HeatCell {
            lat: r.get(0)?,
            lon: r.get(1)?,
            cnt: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocPlace {
    pub name: String,
    pub address: Option<String>,
    pub lat: f64,
    pub lon: f64,
    pub visit_count: i64,
    pub total_secs: i64,
    pub last_visit: i64,
}

/// Most-visited places, aggregated over all visits. `search` filters by
/// name/address substring.
pub fn loc_places(conn: &Connection, search: &str, limit: i64) -> Result<Vec<LocPlace>> {
    let like = format!("%{}%", search.replace('%', "\\%").replace('_', "\\_"));
    let mut stmt = conn.prepare_cached(
        "SELECT COALESCE(name, address, 'Unnamed place') n,
                MAX(address),
                AVG(lat), AVG(lon),
                COUNT(*),
                CAST(SUM(ts_end - ts_start) AS INTEGER),
                MAX(ts_start)
         FROM loc_visits
         WHERE (?1 = '%%' OR name LIKE ?1 ESCAPE '\\' OR address LIKE ?1 ESCAPE '\\')
         GROUP BY COALESCE(place_id, n)
         ORDER BY COUNT(*) DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![like, limit], |r| {
        Ok(LocPlace {
            name: r.get(0)?,
            address: r.get(1)?,
            lat: r.get(2)?,
            lon: r.get(3)?,
            visit_count: r.get(4)?,
            total_secs: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
            last_visit: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}
