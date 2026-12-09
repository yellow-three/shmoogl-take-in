//! Histories parsers — the "data with no other home" tab. Ports format
//! knowledge from google_takeout_parser (MIT, github.com/purarue/
//! google_takeout_parser) for both the legacy-HTML and new-JSON eras of
//! My Activity and YouTube.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use crate::util;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;

fn leaf_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn files_under(
    conn: &Connection,
    root: &str,
    suffix: &str,
) -> Result<Vec<(i64, i64, String, i64)>> {
    let like = format!("{}/%", root.replace('%', "\\%").replace('_', "\\_"));
    let mut stmt = conn.prepare(
        "SELECT id, archive_id, entry_path, size FROM files
         WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\' AND LOWER(entry_path) LIKE ?2",
    )?;
    let suffix_like = format!("%{}", suffix.to_ascii_lowercase());
    let rows = stmt.query_map(params![like, suffix_like], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn read_file(pool: &SourcePool, archive_id: i64, path: &str) -> Option<Vec<u8>> {
    let src = pool.get(archive_id).ok()?;
    let mut guard = src.lock().unwrap();
    let bytes = guard.read_all(path).ok()?;
    // Text formats throughout — a stray BOM must not break serde/scraper.
    Some(util::strip_bom(&bytes).to_vec())
}

fn read_head(pool: &SourcePool, archive_id: i64, path: &str, limit: usize) -> Option<Vec<u8>> {
    let src = pool.get(archive_id).ok()?;
    let mut guard = src.lock().unwrap();
    let bytes = guard.read_head(path, limit).ok()?;
    Some(util::strip_bom(&bytes).to_vec())
}

/// How much of an activity file to read for service/file detection. Real
/// HTML exports can prepend a large inline <style>/script block before the
/// first item (the outer-cell marker may land well past 16 KiB), so sniff far
/// enough to reach actual items while keeping Drive-like roots cheap. JSON
/// keeps the small sniff (its markers are near the start).
const ACTIVITY_HTML_SNIFF_LIMIT: usize = 512 * 1024;
const ACTIVITY_JSON_SNIFF_LIMIT: usize = 16 * 1024;

/// Every activity item (My Activity and YouTube history, any language) is a
/// `div.outer-cell` whose header carries the `mdl-typography--title` class.
fn is_activity_html(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(bytes);
    head.contains("outer-cell") && head.contains("mdl-typography--title")
}

/// JSON era: an array of `{header, title, time, …}` objects.
fn is_activity_json(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(bytes);
    head.contains("\"header\"") && head.contains("\"time\"") && head.contains("\"title\"")
}

struct HistWriter<'a> {
    tx: &'a rusqlite::Transaction<'a>,
    count: i64,
    dmin: Option<i64>,
    dmax: Option<i64>,
}

impl<'a> HistWriter<'a> {
    fn new(tx: &'a rusqlite::Transaction<'a>) -> Self {
        Self {
            tx,
            count: 0,
            dmin: None,
            dmax: None,
        }
    }

    fn write(
        &mut self,
        category: &str,
        ts: Option<i64>,
        title: &str,
        url: Option<&str>,
        subtitle: Option<&str>,
        detail: Option<&Value>,
        file_id: Option<i64>,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO history_items(category, ts, title, url, subtitle, detail_json, file_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                category,
                ts,
                title,
                url,
                subtitle,
                detail.map(|d| d.to_string()),
                file_id
            ],
        )?;
        self.count += 1;
        if let Some(t) = ts {
            self.dmin = Some(self.dmin.map_or(t, |m| m.min(t)));
            self.dmax = Some(self.dmax.map_or(t, |m| m.max(t)));
        }
        Ok(())
    }
}

// ============================== My Activity ==============================

/// Parse one product's MyActivity.html (legacy MDL format): each item is a
/// div.outer-cell; the first .content-cell holds "<action> <a>…</a><br>date".
fn parse_activity_html(html: &str, category: &str, w: &mut HistWriter) -> Result<usize> {
    let doc = scraper::Html::parse_document(html);
    let outer = scraper::Selector::parse("div.outer-cell").unwrap();
    let content = scraper::Selector::parse("div.content-cell").unwrap();
    let a_sel = scraper::Selector::parse("a").unwrap();
    let mut n = 0;

    for item in doc.select(&outer) {
        // First content-cell that is not right-aligned = the body.
        let body = item.select(&content).find(|c| {
            let classes = c.value().attr("class").unwrap_or("");
            !classes.contains("text-right") && !classes.contains("caption")
        });
        let Some(body) = body else { continue };

        // Text nodes split into lines on <br>. Some languages put the link
        // first and the verb after it ("<a>Video</a> izlendi"), so joining the
        // lines (minus the date, which is the last line that parses as one)
        // avoids the old rule's duplicated/garbled "Video Video" titles.
        let mut lines: Vec<String> = Vec::new();
        let mut current = String::new();
        for node in body.descendants() {
            match node.value() {
                scraper::node::Node::Text(t) => current.push_str(t),
                scraper::node::Node::Element(e) if e.name() == "br" => {
                    lines.push(std::mem::take(&mut current));
                }
                _ => {}
            }
        }
        lines.push(current);
        let lines: Vec<String> = lines
            .into_iter()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect();
        let date_idx = lines
            .iter()
            .rposition(|l| util::parse_activity_html_date(l).is_some());
        let ts = date_idx.and_then(|i| util::parse_activity_html_date(&lines[i]));
        let title = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != date_idx)
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let title = title.trim();
        if title.is_empty() {
            continue;
        }
        // Google redirect wrapper: unwrap https://www.google.com/url?q=…
        let url = body
            .select(&a_sel)
            .next()
            .and_then(|a| a.value().attr("href"))
            .map(unwrap_google_redirect);
        w.write(category, ts, title, url.as_deref(), None, None, None)?;
        n += 1;
    }
    Ok(n)
}

fn unwrap_google_redirect(u: &str) -> String {
    if let Some(rest) = u.strip_prefix("https://www.google.com/url?q=") {
        let raw = rest.split('&').next().unwrap_or(rest);
        percent_encoding::percent_decode_str(raw)
            .decode_utf8()
            .map(|c| c.to_string())
            .unwrap_or_else(|_| raw.to_string())
    } else {
        u.to_string()
    }
}

/// New-JSON era MyActivity.json: [{header,title,titleUrl,time,subtitles?}]
fn parse_activity_json(bytes: &[u8], category: &str, w: &mut HistWriter) -> Result<usize> {
    let v: Value = serde_json::from_slice(bytes)?;
    let Some(arr) = v.as_array() else { return Ok(0) };
    let mut n = 0;
    for item in arr {
        let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("");
        if title.is_empty() {
            continue;
        }
        let url = item
            .get("titleUrl")
            .and_then(|u| u.as_str())
            .map(unwrap_google_redirect);
        let ts = item
            .get("time")
            .and_then(|t| t.as_str())
            .and_then(util::parse_iso);
        let subtitle = item
            .get("subtitles")
            .and_then(|s| s.as_array())
            .and_then(|a| a.first())
            .and_then(|s| s.get("name"))
            .and_then(|n| n.as_str());
        w.write(category, ts, title, url.as_deref(), subtitle, None, None)?;
        n += 1;
    }
    Ok(n)
}

pub fn parse_my_activity(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    // Product files are named per language ("MyActivity.html" / "Etkinliğim.html"),
    // so pick them by the shared item markup instead of by leaf name.
    let mut html_files: Vec<(i64, i64, String, i64)> = Vec::new();
    for row in files_under(conn, &svc.root_path, ".html")? {
        if read_head(pool, row.1, &row.2, ACTIVITY_HTML_SNIFF_LIMIT)
            .is_some_and(|h| is_activity_html(&h))
        {
            html_files.push(row);
        }
    }
    let mut json_files: Vec<(i64, i64, String, i64)> = Vec::new();
    for row in files_under(conn, &svc.root_path, ".json")? {
        if read_head(pool, row.1, &row.2, ACTIVITY_JSON_SNIFF_LIMIT)
            .is_some_and(|h| is_activity_json(&h))
        {
            json_files.push(row);
        }
    }
    let total = (html_files.len() + json_files.len()) as u64;
    let mut done = 0u64;
    let mut total_size = 0i64;

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (_fid, archive_id, path, size) in &json_files {
            total_size += size;
            done += 1;
            let product = product_of(path);
            rep.send("histories", &product, done, total, &format!("Reading {product} activity…"));
            if let Some(bytes) = read_file(pool, *archive_id, path) {
                let cat = format!("activity:{product}");
                parse_activity_json(&bytes, &cat, &mut w)?;
            }
        }
        for (_fid, archive_id, path, size) in &html_files {
            total_size += size;
            done += 1;
            let product = product_of(path);
            // JSON era wins when both exist for a product.
            if json_files.iter().any(|(_, _, p, _)| product_of(p) == product) {
                continue;
            }
            rep.send("histories", &product, done, total, &format!("Reading {product} activity…"));
            if let Some(bytes) = read_file(pool, *archive_id, path) {
                let html = String::from_utf8_lossy(&bytes);
                let cat = format!("activity:{product}");
                parse_activity_html(&html, &cat, &mut w)?;
            }
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(
        conn,
        svc.service_id,
        note("good", format!("{count} activity items across {total} products")),
    )?;
    Ok(())
}

/// ".../My Activity/Search/MyActivity.html" → "Search"
fn product_of(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2].to_string()
    } else {
        "Activity".to_string()
    }
}

// ============================== Chrome ==============================

pub fn parse_chrome(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Chrome", 0, 0, "Reading Chrome data…");
    let json_files = files_under(conn, &svc.root_path, ".json")?;
    let html_files = files_under(conn, &svc.root_path, ".html")?;
    let mut total_size = 0i64;

    let tx = conn.transaction()?;
    let (count, dmin, dmax, notes) = {
        let mut w = HistWriter::new(&tx);
        let mut notes: Vec<String> = Vec::new();

        for (_fid, archive_id, path, size) in &json_files {
            total_size += size;
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            // History.json: {"Browser History": [{title,url,time_usec,...}]}
            if let Some(arr) = v.get("Browser History").and_then(|b| b.as_array()) {
                for it in arr {
                    let title = it.get("title").and_then(|t| t.as_str()).unwrap_or("");
                    let url = it.get("url").and_then(|u| u.as_str());
                    let ts = it
                        .get("time_usec")
                        .and_then(|t| t.as_i64())
                        .map(|us| us / 1_000_000);
                    let show = if title.is_empty() {
                        url.unwrap_or("(untitled)")
                    } else {
                        title
                    };
                    w.write("chrome", ts, show, url, None, None, None)?;
                }
                if arr.is_empty() {
                    notes.push("Browser history file present but empty — Chrome sync may be off".into());
                }
            }
        }
        // Bookmarks.html / Reading List.html: Netscape format <DT><A HREF ADD_DATE>
        for (_fid, archive_id, path, size) in &html_files {
            total_size += size;
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            let html = String::from_utf8_lossy(&bytes);
            if !html.contains("NETSCAPE-Bookmark-file") {
                continue;
            }
            let is_reading_list = leaf_of(path).to_ascii_lowercase().contains("reading");
            let cat = if is_reading_list {
                "chrome_reading_list"
            } else {
                "chrome_bookmarks"
            };
            let doc = scraper::Html::parse_document(&html);
            let a_sel = scraper::Selector::parse("a[href]").unwrap();
            let mut n = 0;
            for a in doc.select(&a_sel) {
                let url = a.value().attr("href").unwrap_or("");
                let title: String = a.text().collect();
                let ts = a
                    .value()
                    .attr("add_date")
                    .and_then(|d| d.parse::<i64>().ok())
                    .map(|t| if t > 10_000_000_000 { t / 1_000_000 } else { t });
                let show = if title.trim().is_empty() { url } else { title.trim() };
                w.write(cat, ts, show, Some(url), None, None, None)?;
                n += 1;
            }
            if n == 0 && !is_reading_list {
                notes.push("Bookmarks file present but empty".into());
            }
        }
        (w.count, w.dmin, w.dmax, notes)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    if count > 0 {
        add_health(conn, svc.service_id, note("good", format!("{count} Chrome items")))?;
    }
    for n in notes {
        add_health(conn, svc.service_id, note("info", n))?;
    }
    Ok(())
}

// ============================== YouTube ==============================

/// Watch vs search is decided by the item links themselves; the majority wins
/// (search history links to `/results?search_query=`, watch history to
/// `/watch?v=`).
fn youtube_category(text: &str) -> Option<&'static str> {
    let watch = text.matches("/watch?v=").count();
    let search = text.matches("results?search_query=").count();
    if watch == 0 && search == 0 {
        return None;
    }
    Some(if search > watch {
        "youtube_search"
    } else {
        "youtube_watch"
    })
}

/// Column layout of a subscriptions CSV. Headers are localized too, so when
/// they are unrecognised fall back to the English export's positions
/// (id, url, title) — only for the small, unambiguous 3-column shape and only
/// when a YouTube channel URL corroborates it (comment exports are wide).
fn subscriptions_layout(bytes: &[u8]) -> Option<(usize, usize, usize)> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(bytes);
    let headers = rdr.headers().ok()?.clone();
    if headers.len() < 2 || headers.len() > 4 {
        return None;
    }
    let lower: Vec<String> = headers.iter().map(|h| h.trim().to_lowercase()).collect();
    let english = lower.iter().any(|h| h.contains("channel") || h.contains("kanal"))
        && lower.iter().any(|h| h.contains("url"));
    let has_channel_url = rdr.records().flatten().take(3).any(|rec| {
        rec.iter().any(|c| {
            c.contains("youtube.com/channel")
                || c.contains("youtube.com/@")
                || c.contains("youtube.com/user")
        })
    });
    if !english && !has_channel_url {
        return None;
    }
    let last = headers.len() - 1;
    let url_idx = lower
        .iter()
        .position(|h| h.contains("url"))
        .unwrap_or(1)
        .min(last);
    let id_idx = lower
        .iter()
        .position(|h| h.contains("id"))
        .unwrap_or(0)
        .min(last);
    let title_idx = lower
        .iter()
        .position(|h| h.contains("title"))
        .unwrap_or(2)
        .min(last);
    Some((id_idx, url_idx, title_idx))
}

pub fn parse_youtube(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "YouTube", 0, 0, "Reading YouTube history…");
    let all = files_under(conn, &svc.root_path, "")?;
    let mut total_size = 0i64;

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (_fid, archive_id, path, size) in &all {
            total_size += size;
            let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            match ext.as_str() {
                "json" => {
                    if !is_activity_json(&bytes) {
                        continue;
                    }
                    let text = String::from_utf8_lossy(&bytes);
                    let Some(cat) = youtube_category(&text) else {
                        continue;
                    };
                    parse_activity_json(&bytes, cat, &mut w)?;
                }
                "html" | "htm" => {
                    if !is_activity_html(&bytes) {
                        continue;
                    }
                    let html = String::from_utf8_lossy(&bytes);
                    let Some(cat) = youtube_category(&html) else {
                        continue;
                    };
                    parse_activity_html(&html, cat, &mut w)?;
                }
                "csv" => {
                    let Some((_id_idx, url_idx, title_idx)) = subscriptions_layout(&bytes) else {
                        continue;
                    };
                    let mut rdr = csv::ReaderBuilder::new()
                        .flexible(true)
                        .from_reader(bytes.as_slice());
                    let _ = rdr.headers();
                    for rec in rdr.records().flatten() {
                        let title = rec.get(title_idx).unwrap_or("");
                        let url = rec.get(url_idx);
                        if !title.is_empty() {
                            w.write("youtube_subscriptions", None, title, url, None, None, None)?;
                        }
                    }
                }
                _ => {}
            }
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(conn, svc.service_id, note("good", format!("{count} YouTube items")))?;
    Ok(())
}

// ============================== Google Chat ==============================

pub fn parse_chat(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Chat", 0, 0, "Reading chats…");
    let msg_files = files_under(conn, &svc.root_path, "messages.json")?;
    let info_files = files_under(conn, &svc.root_path, "group_info.json")?;
    let mut total_size = 0i64;

    // Group names: from group_info.json members.
    let mut group_names: std::collections::HashMap<String, String> = Default::default();
    for (_fid, archive_id, path, _) in &info_files {
        let group_dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
        let name = v
            .get("name")
            .and_then(|n| n.as_str())
            .map(String::from)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                v.get("members").and_then(|m| m.as_array()).map(|arr| {
                    arr.iter()
                        .filter_map(|mm| mm.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
            })
            .unwrap_or_else(|| "Chat".to_string());
        group_names.insert(group_dir.to_string(), name);
    }

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (i, (_fid, archive_id, path, size)) in msg_files.iter().enumerate() {
            total_size += size;
            rep.send(
                "histories",
                "Chat",
                i as u64,
                msg_files.len() as u64,
                &format!("Chat {}/{}", i + 1, msg_files.len()),
            );
            let group_dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            let group = group_names
                .get(group_dir)
                .cloned()
                .unwrap_or_else(|| "Chat".into());
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            let Some(msgs) = v.get("messages").and_then(|m| m.as_array()) else { continue };
            for m in msgs {
                let text = m.get("text").and_then(|t| t.as_str()).unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                let who = m
                    .get("creator")
                    .and_then(|c| c.get("name"))
                    .and_then(|n| n.as_str())
                    .unwrap_or("?");
                let ts = m
                    .get("created_date")
                    .and_then(|d| d.as_str())
                    .and_then(util::parse_chat_date);
                let subtitle = format!("{who} · {group}");
                w.write("chat", ts, text, None, Some(&subtitle), None, None)?;
            }
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(
        conn,
        svc.service_id,
        note("good", format!("{count} messages in {} conversations", msg_files.len())),
    )?;
    Ok(())
}

// ============================== Google Voice ==============================

pub fn parse_voice(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Voice", 0, 0, "Reading Google Voice…");
    let html_files = files_under(conn, &svc.root_path, ".html")?;
    let audio_files = files_under(conn, &svc.root_path, ".mp3")?;
    let mut total_size = 0i64;

    // Audio lookup by leaf-stem.
    let mut audio_by_stem: std::collections::HashMap<String, i64> = Default::default();
    for (fid, _aid, path, size) in &audio_files {
        total_size += size;
        let stem = leaf_of(path).trim_end_matches(".mp3").to_string();
        audio_by_stem.insert(stem, *fid);
    }

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (_fid, archive_id, path, size) in &html_files {
            total_size += size;
            let leaf = leaf_of(path);
            // Names look like "Jane Doe - Voicemail - 2021-03-02T18_22_11Z.html"
            let kind = if leaf.contains(" - Voicemail - ") {
                "Voicemail"
            } else if leaf.contains(" - Received - ") {
                "Received call"
            } else if leaf.contains(" - Placed - ") {
                "Placed call"
            } else if leaf.contains(" - Missed - ") {
                "Missed call"
            } else if leaf.contains(" - Text - ") {
                "Text"
            } else {
                continue;
            };
            let who = leaf.split(" - ").next().unwrap_or("Unknown").to_string();
            // Date from the filename tail: 2021-03-02T18_22_11Z
            let ts = {
                let re = regex::Regex::new(
                    r"(\d{4})-(\d{2})-(\d{2})T(\d{2})_(\d{2})_(\d{2})Z",
                )
                .unwrap();
                re.captures(leaf).and_then(|c| {
                    let s = format!(
                        "{}-{}-{}T{}:{}:{}Z",
                        &c[1], &c[2], &c[3], &c[4], &c[5], &c[6]
                    );
                    util::parse_iso(&s)
                })
            };
            let mut detail = serde_json::Map::new();
            // Voicemail transcript + audio.
            if kind == "Voicemail" || kind == "Text" {
                if let Some(bytes) = read_file(pool, *archive_id, path) {
                    let html = String::from_utf8_lossy(&bytes);
                    let doc = scraper::Html::parse_document(&html);
                    if let Ok(sel) = scraper::Selector::parse(".message, .full-text, span.full-text")
                    {
                        let text: String = doc
                            .select(&sel)
                            .take(4)
                            .map(|e| e.text().collect::<String>())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        if !text.trim().is_empty() {
                            detail.insert("transcript".into(), Value::String(text.trim().into()));
                        }
                    }
                }
            }
            let stem = leaf.trim_end_matches(".html");
            if let Some(afid) = audio_by_stem.get(stem) {
                detail.insert("audioFileId".into(), Value::Number((*afid).into()));
            }
            let subtitle = detail
                .get("transcript")
                .and_then(|t| t.as_str())
                .map(|s| s.chars().take(200).collect::<String>());
            let title = format!("{kind} — {who}");
            let dv = Value::Object(detail);
            w.write("voice", ts, &title, None, subtitle.as_deref(), Some(&dv), None)?;
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(conn, svc.service_id, note("good", format!("{count} Voice items")))?;
    Ok(())
}

// ============================== Tasks ==============================

pub fn parse_tasks(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Tasks", 0, 0, "Reading Tasks…");
    let json_files = files_under(conn, &svc.root_path, ".json")?;
    let mut total_size = 0i64;

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (_fid, archive_id, path, size) in &json_files {
            total_size += size;
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            let Some(lists) = v.get("items").and_then(|i| i.as_array()) else { continue };
            for list in lists {
                let list_name = list.get("title").and_then(|t| t.as_str()).unwrap_or("Tasks");
                let Some(tasks) = list.get("items").and_then(|i| i.as_array()) else { continue };
                for t in tasks {
                    let title = t.get("title").and_then(|x| x.as_str()).unwrap_or("");
                    if title.trim().is_empty() {
                        continue;
                    }
                    let status = t.get("status").and_then(|s| s.as_str()).unwrap_or("");
                    let due = t
                        .get("due")
                        .and_then(|d| d.as_str())
                        .and_then(util::parse_iso);
                    let updated = t
                        .get("updated")
                        .and_then(|d| d.as_str())
                        .and_then(util::parse_iso);
                    let notes_txt = t.get("notes").and_then(|n| n.as_str());
                    let done = status == "completed";
                    let subtitle = format!(
                        "{list_name}{}{}",
                        if done { " · done" } else { "" },
                        notes_txt.map(|n| format!(" · {n}")).unwrap_or_default()
                    );
                    w.write("tasks", due.or(updated), title, None, Some(&subtitle), None, None)?;
                }
            }
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    if count == 0 {
        add_health(conn, svc.service_id, note("info", "Task lists exist but hold no tasks"))?;
    } else {
        add_health(conn, svc.service_id, note("good", format!("{count} tasks")))?;
    }
    Ok(())
}

// ============================== Purchases ==============================

pub fn parse_purchases(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Purchases", 0, 0, "Reading purchases…");
    let json_files = files_under(conn, &svc.root_path, ".json")?;
    let mut total_size = 0i64;

    let tx = conn.transaction()?;
    let (count, dmin, dmax) = {
        let mut w = HistWriter::new(&tx);
        for (_fid, archive_id, path, size) in &json_files {
            total_size += size;
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            // Loose shape: look for merchant + lineItems + creationTime.
            let title = v
                .pointer("/transactionMerchant/name")
                .or_else(|| v.pointer("/merchant/name"))
                .and_then(|m| m.as_str())
                .unwrap_or("Purchase");
            let ts = v
                .pointer("/creationTime/usecSinceEpochUtc")
                .and_then(|u| u.as_str())
                .and_then(|s| s.parse::<i64>().ok())
                .map(|us| us / 1_000_000)
                .or_else(|| {
                    v.pointer("/creationTime")
                        .and_then(|c| c.as_str())
                        .and_then(util::parse_iso)
                });
            let items: Vec<String> = v
                .pointer("/lineItems")
                .and_then(|li| li.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|it| {
                            it.pointer("/lineItemProduct/name")
                                .and_then(|n| n.as_str())
                                .map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let subtitle = if items.is_empty() {
                None
            } else {
                Some(items.join(", "))
            };
            w.write("purchase", ts, title, None, subtitle.as_deref(), None, None)?;
        }
        (w.count, w.dmin, w.dmax)
    };
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(conn, svc.service_id, note("good", format!("{count} purchases")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer_test<F: FnOnce(&mut HistWriter)>(f: F) -> (i64, Vec<(String, String, Option<i64>)>) {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let count = {
            let mut w = HistWriter::new(&tx);
            f(&mut w);
            w.count
        };
        tx.commit().unwrap();
        let mut stmt = conn
            .prepare("SELECT category, title, ts FROM history_items ORDER BY id")
            .unwrap();
        let rows: Vec<(String, String, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .flatten()
            .collect();
        (count, rows)
    }

    #[test]
    fn activity_html_parses() {
        let html = r#"<html><body><div class="mdl-grid">
          <div class="outer-cell"><div class="mdl-grid">
            <div class="header-cell"><p class="mdl-typography--title">Search<br></p></div>
            <div class="content-cell mdl-typography--body-1">Searched for <a href="https://www.google.com/search?q=cats">cats</a><br>Dec 15, 2024, 4:03:00 PM MST</div>
            <div class="content-cell mdl-typography--body-1 mdl-typography--text-right"></div>
            <div class="content-cell mdl-typography--caption">noise</div>
          </div></div>
        </body></html>"#;
        let (count, rows) = writer_test(|w| {
            parse_activity_html(html, "activity:Search", w).unwrap();
        });
        assert_eq!(count, 1);
        assert_eq!(rows[0].1, "Searched for cats");
        assert!(rows[0].2.is_some());
    }

    #[test]
    fn activity_json_parses() {
        let json = br#"[{"header":"Search","title":"Searched for dogs","titleUrl":"https://x","time":"2024-12-15T23:03:00Z"}]"#;
        let (count, rows) = writer_test(|w| {
            parse_activity_json(json, "activity:Search", w).unwrap();
        });
        assert_eq!(count, 1);
        assert_eq!(rows[0].1, "Searched for dogs");
        assert_eq!(rows[0].2, Some(1734303780));
    }

    #[test]
    fn google_redirect_unwrap() {
        assert_eq!(
            unwrap_google_redirect("https://www.google.com/url?q=https://example.com/a%20b&usg=x"),
            "https://example.com/a b"
        );
    }

    // ---- End-to-end parser fixtures: taken from localized Takeout exports,
    // all names/titles invented. Files are written to a temp dir and indexed
    // exactly like the ingest does, so file selection itself is covered.

    struct Fixture {
        dir: tempfile::TempDir,
        conn: Connection,
        pool: SourcePool,
        archive_id: i64,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let conn = Connection::open_in_memory().unwrap();
            crate::db::init_schema(&conn).unwrap();
            conn.execute(
                "INSERT INTO archives(path, kind, size, mtime, status)
                 VALUES ('fixture', 'dir', 0, NULL, 'scanned')",
                [],
            )
            .unwrap();
            let archive_id = conn.last_insert_rowid();
            let pool = SourcePool::new();
            pool.register(
                archive_id,
                dir.path().join("Takeout"),
                crate::source::ArchiveKind::Dir,
            );
            Self {
                dir,
                conn,
                pool,
                archive_id,
            }
        }

        fn add(&self, path: &str, body: &str) {
            let p = self.dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            self.conn
                .execute(
                    "INSERT INTO files(archive_id, entry_path, size, is_dir)
                     VALUES (?1, ?2, ?3, 0)",
                    params![self.archive_id, path, body.len() as i64],
                )
                .unwrap();
        }

        fn service(&self, kind: &str, root: &str) -> ServiceCtx {
            self.conn
                .execute(
                    "INSERT INTO services(kind, root_path, display_name) VALUES (?1, ?2, ?3)",
                    params![kind, root, "YouTube"],
                )
                .unwrap();
            ServiceCtx {
                service_id: self.conn.last_insert_rowid(),
                root_path: root.to_string(),
                display_name: "YouTube".into(),
            }
        }

        fn rows(&self) -> Vec<(String, Option<i64>, String, Option<String>)> {
            let mut stmt = self
                .conn
                .prepare("SELECT category, ts, title, url FROM history_items ORDER BY id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .flatten()
                .collect()
        }
    }

    /// One My Activity / YouTube item, identical in every language.
    fn item(title: &str, body: &str) -> String {
        format!(
            r#"<div class="outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp"><div class="mdl-grid">
  <div class="header-cell mdl-cell mdl-cell--12-col"><p class="mdl-typography--title">{title}<br></p></div>
  <div class="content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1">{body}<br></div>
  <div class="content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1 mdl-typography--text-right"></div>
  <div class="content-cell mdl-cell mdl-cell--12-col mdl-typography--caption"><b>Products:</b><br>{title}<br></div>
</div></div>"#
        )
    }

    #[test]
    fn turkish_youtube_history_parses_by_content() {
        // Turkish leaves: "geçmiş" = history, "izleme geçmişi" = watch history,
        // "arama geçmişi" = search history, "abonelikler" = subscriptions.
        let watch_html = format!(
            "<html><body>{}{}{}</body></html>",
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/watch?v=aaa111">Deniz Kenarında</a> izlendi<br><a href="https://www.youtube.com/channel/UCaaaa">Kanal Alfa</a><br>11 Ara 2022 18:00:10 GMT+03:00"#
            ),
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/watch?v=bbb222">Küçük Kedi</a> izlendi<br>12 Ara 2022 21:30:00 GMT+03:00"#
            ),
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/watch?v=ccc333">Yıldızlı Gece</a> izlendi<br><a href="https://www.youtube.com/channel/UCcccc">Kanal Gama</a><br>13 Ara 2022 08:05:42 GMT+03:00"#
            ),
        );
        let search_html = format!(
            "<html><body>{}{}</body></html>",
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/results?search_query=deniz+manzaras%C4%B1">deniz manzarası</a> arandı<br>11 Ara 2022 18:00:10 GMT+03:00"#
            ),
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/results?search_query=kedi+videosu">kedi videosu</a> arandı<br>14 Ara 2022 09:15:00 GMT+03:00"#
            ),
        );
        let subs = "Kanal Kimliği,Kanal URL'si,Kanal Başlığı\nUCaaaa,https://www.youtube.com/channel/UCaaaa,Kanal Alfa\nUCcccc,https://www.youtube.com/channel/UCcccc,Kanal Gama\n";

        let mut fx = Fixture::new();
        fx.add(
            "Takeout/YouTube ve YouTube Music/geçmiş/izleme geçmişi.html",
            &watch_html,
        );
        fx.add(
            "Takeout/YouTube ve YouTube Music/geçmiş/arama geçmişi.html",
            &search_html,
        );
        fx.add(
            "Takeout/YouTube ve YouTube Music/abonelikler/abonelikler.csv",
            subs,
        );
        let svc = fx.service("youtube", "Takeout/YouTube ve YouTube Music");
        parse_youtube(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        assert_eq!(rows.len(), 7);

        let watch_rows: Vec<_> = rows.iter().filter(|r| r.0 == "youtube_watch").collect();
        assert_eq!(watch_rows.len(), 3);
        assert_eq!(watch_rows[0].2, "Deniz Kenarında izlendi Kanal Alfa");
        assert_eq!(
            watch_rows[0].3.as_deref(),
            Some("https://www.youtube.com/watch?v=aaa111")
        );
        assert_eq!(watch_rows[1].2, "Küçük Kedi izlendi");
        assert_eq!(watch_rows[1].1, Some(1670869800));
        assert_eq!(watch_rows[2].2, "Yıldızlı Gece izlendi Kanal Gama");
        assert_eq!(watch_rows[0].1, Some(1670770810));

        let search_rows: Vec<_> = rows.iter().filter(|r| r.0 == "youtube_search").collect();
        assert_eq!(search_rows.len(), 2);
        assert_eq!(search_rows[0].2, "deniz manzarası arandı");
        assert_eq!(
            search_rows[0].3.as_deref(),
            Some("https://www.youtube.com/results?search_query=deniz+manzaras%C4%B1")
        );
        assert_eq!(search_rows[0].1, Some(1670770810));

        let sub_rows: Vec<_> = rows
            .iter()
            .filter(|r| r.0 == "youtube_subscriptions")
            .collect();
        assert_eq!(sub_rows.len(), 2);
        assert_eq!(sub_rows[0].2, "Kanal Alfa");
        assert_eq!(
            sub_rows[0].3.as_deref(),
            Some("https://www.youtube.com/channel/UCaaaa")
        );
    }

    #[test]
    fn english_youtube_rows_unchanged() {
        let watch_html = format!(
            "<html><body>{}</body></html>",
            item(
                "YouTube",
                r#"Watched <a href="https://www.youtube.com/watch?v=xyz">Ocean</a><br>Dec 15, 2024, 4:03:00 PM MST"#
            ),
        );
        let search_html = format!(
            "<html><body>{}</body></html>",
            item(
                "YouTube",
                r#"Searched for <a href="https://www.youtube.com/results?search_query=cats">cats</a><br>Dec 15, 2024, 4:03:00 PM MST"#
            ),
        );
        let subs = "Channel Id,Channel Url,Channel Title\nUCxyz,https://www.youtube.com/channel/UCxyz,Alpha\n";

        let mut fx = Fixture::new();
        fx.add(
            "Takeout/YouTube and YouTube Music/history/watch-history.html",
            &watch_html,
        );
        fx.add(
            "Takeout/YouTube and YouTube Music/history/search-history.html",
            &search_html,
        );
        fx.add(
            "Takeout/YouTube and YouTube Music/subscriptions/subscriptions.csv",
            subs,
        );
        let svc = fx.service("youtube", "Takeout/YouTube and YouTube Music");
        parse_youtube(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        let get = |cat: &str, title: &str| {
            rows.iter()
                .find(|r| r.0 == cat && r.2 == title)
                .unwrap_or_else(|| panic!("missing {cat} row {title:?}: {rows:?}"))
                .clone()
        };
        assert_eq!(get("youtube_watch", "Watched Ocean").1, Some(1734303780));
        assert_eq!(get("youtube_search", "Searched for cats").1, Some(1734303780));
        assert_eq!(get("youtube_subscriptions", "Alpha").2, "Alpha");
    }

    #[test]
    fn turkish_my_activity_parses_by_content() {
        let html = format!(
            "<html><body>{}{}</body></html>",
            item(
                "Arama",
                r#"<a href="https://www.google.com/search?q=kedi">kedi</a> arandı<br>11 Ara 2022 18:00:10 GMT+03:00"#
            ),
            item(
                "Arama",
                r#"<a href="https://www.google.com/url?q=https://example.com/makale&usg=x">ilginç makale</a> arandı<br>12 Ara 2022 21:30:00 GMT+03:00"#
            ),
        );

        let mut fx = Fixture::new();
        fx.add("Takeout/Etkinliğim/Arama/Etkinliğim.html", &html);
        let svc = fx.service("my_activity", "Takeout/Etkinliğim");
        parse_my_activity(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "activity:Arama");
        assert_eq!(rows[0].2, "kedi arandı");
        assert_eq!(rows[0].3.as_deref(), Some("https://www.google.com/search?q=kedi"));
        assert_eq!(rows[0].1, Some(1670770810));
        assert_eq!(rows[1].2, "ilginç makale arandı");
        assert_eq!(rows[1].3.as_deref(), Some("https://example.com/makale"));
    }

    #[test]
    fn english_my_activity_rows_unchanged() {
        let html = format!(
            "<html><body>{}</body></html>",
            item(
                "Search",
                r#"Searched for <a href="https://www.google.com/search?q=cats">cats</a><br>Dec 15, 2024, 4:03:00 PM MST"#
            ),
        );
        let mut fx = Fixture::new();
        fx.add("Takeout/My Activity/Search/MyActivity.html", &html);
        let svc = fx.service("my_activity", "Takeout/My Activity");
        parse_my_activity(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "activity:Search");
        assert_eq!(rows[0].2, "Searched for cats");
        assert_eq!(rows[0].1, Some(1734303780));
    }

    fn padded_activity_page(items: &str) -> String {
        let padding = "/* ".to_string() + &"x".repeat(160 * 1024) + " */";
        let style = format!("<style>{padding} .mdl-typography--title {{ color: red; }}</style>");
        format!("<html><head>{style}</head><body>{items}</body></html>")
    }

    #[test]
    fn my_activity_html_with_large_inline_style_is_parsed() {
        // Real Turkish exports put a ~140KB inline style block before the first
        // outer-cell; selection must sniff past it or the file is skipped.
        let watch = item(
            "YouTube",
            r#"<a href="https://www.youtube.com/watch?v=aaa111">Deniz Kenarında</a> izlendi<br>11 Ara 2022 18:00:10 GMT+03:00"#,
        );
        let search = item(
            "Arama",
            r#"<a href="https://www.google.com/search?q=kedi">kedi</a> arandı<br>11 Ara 2022 18:00:10 GMT+03:00"#,
        );
        let mut fx = Fixture::new();
        fx.add(
            "Takeout/Etkinliğim/YouTube/Etkinliğim.html",
            &padded_activity_page(&watch),
        );
        fx.add(
            "Takeout/Etkinliğim/Arama/Etkinliğim.html",
            &padded_activity_page(&search),
        );
        let svc = fx.service("my_activity", "Takeout/Etkinliğim");
        parse_my_activity(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        assert_eq!(rows.len(), 2);
        let titles: Vec<&str> = rows.iter().map(|r| r.2.as_str()).collect();
        assert!(titles.iter().any(|t| t.contains("Deniz Kenarında")));
        assert!(titles.iter().any(|t| t.contains("kedi")));
        // 11 Ara 2022 18:00:10 GMT+03:00 = 1670770810 UTC
        assert!(rows.iter().all(|r| r.1 == Some(1_670_770_810)));
    }

    #[test]
    fn youtube_watch_history_with_large_inline_style_is_parsed() {
        let watch = format!(
            "{}{}",
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/watch?v=aaa111">Deniz Kenarında</a> izlendi<br>11 Ara 2022 18:00:10 GMT+03:00"#
            ),
            item(
                "YouTube",
                r#"<a href="https://www.youtube.com/watch?v=bbb222">Küçük Kedi</a> izlendi<br>12 Ara 2022 21:30:00 GMT+03:00"#
            ),
        );
        let mut fx = Fixture::new();
        fx.add(
            "Takeout/YouTube ve YouTube Music/geçmiş/izleme geçmişi.html",
            &padded_activity_page(&watch),
        );
        let svc = fx.service("youtube", "Takeout/YouTube ve YouTube Music");
        parse_youtube(&mut fx.conn, &fx.pool, &Reporter::silent(), &svc).unwrap();

        let rows = fx.rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.0 == "youtube_watch"));
        assert_eq!(rows[0].2, "Deniz Kenarında izlendi");
        assert_eq!(rows[0].3.as_deref(), Some("https://www.youtube.com/watch?v=aaa111"));
        assert_eq!(rows[0].1, Some(1_670_770_810));
        assert_eq!(rows[1].2, "Küçük Kedi izlendi");
    }
}
