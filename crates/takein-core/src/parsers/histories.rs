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

        let texts: Vec<String> = body.text().map(|t| t.to_string()).collect();
        // Last text node is the date line.
        let ts = texts
            .iter()
            .rev()
            .find_map(|t| util::parse_activity_html_date(t.trim()));
        let link = body.select(&a_sel).next();
        let url = link.and_then(|a| a.value().attr("href")).map(String::from);
        let link_text = link.map(|a| a.text().collect::<String>());

        // Title: action prefix + linked text (e.g. "Searched for cats").
        let action = texts
            .first()
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        let title = match (&link_text, action.as_str()) {
            (Some(lt), a) if !a.is_empty() && !lt.trim().is_empty() => {
                format!("{} {}", a.trim(), lt.trim())
            }
            (Some(lt), _) => lt.trim().to_string(),
            (None, a) if !a.is_empty() => {
                // Non-link items: join all but the date line.
                let mut parts: Vec<&str> = texts
                    .iter()
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty())
                    .collect();
                if ts.is_some() && !parts.is_empty() {
                    parts.pop();
                }
                parts.join(" ")
            }
            _ => continue,
        };
        if title.trim().is_empty() {
            continue;
        }
        // Google redirect wrapper: unwrap https://www.google.com/url?q=…
        let url = url.map(|u| unwrap_google_redirect(&u));
        w.write(category, ts, title.trim(), url.as_deref(), None, None, None)?;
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
    let html_files = files_under(conn, &svc.root_path, "myactivity.html")?;
    let json_files = files_under(conn, &svc.root_path, "myactivity.json")?;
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
            let l = leaf_of(path).to_ascii_lowercase();
            total_size += size;
            let cat = match l.as_str() {
                "watch-history.json" | "watch-history.html" => "youtube_watch",
                "search-history.json" | "search-history.html" => "youtube_search",
                "subscriptions.csv" => "youtube_subscriptions",
                _ => continue,
            };
            let Some(bytes) = read_file(pool, *archive_id, path) else { continue };
            if l.ends_with(".json") {
                parse_activity_json(&bytes, cat, &mut w)?;
            } else if l.ends_with(".html") {
                let html = String::from_utf8_lossy(&bytes);
                parse_activity_html(&html, cat, &mut w)?;
            } else if l.ends_with(".csv") {
                let mut rdr = csv::ReaderBuilder::new()
                    .flexible(true)
                    .from_reader(bytes.as_slice());
                let headers = rdr.headers().cloned().unwrap_or_default();
                let title_idx = headers
                    .iter()
                    .position(|h| h.to_ascii_lowercase().contains("title"))
                    .unwrap_or(2);
                let url_idx = headers
                    .iter()
                    .position(|h| h.to_ascii_lowercase().contains("url"))
                    .unwrap_or(1);
                for rec in rdr.records().flatten() {
                    let title = rec.get(title_idx).unwrap_or("");
                    let url = rec.get(url_idx);
                    if !title.is_empty() {
                        w.write(cat, None, title, url, None, None, None)?;
                    }
                }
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
}
