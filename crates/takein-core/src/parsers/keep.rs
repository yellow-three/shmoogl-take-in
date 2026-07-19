//! Google Keep parser. JSON is preferred (title, text/list content with
//! checkbox states, color, pinned, archived, labels, timestamps); HTML is the
//! fallback for notes that only exist in the old export format. Attachments
//! (drawings, photos, audio) are linked by their sibling files.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::{mime_for, SourcePool};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Serialize)]
struct ListItem {
    text: String,
    checked: bool,
}

#[derive(Serialize)]
struct AttachmentRef {
    #[serde(rename = "fileId")]
    file_id: i64,
    mime: String,
    name: String,
}

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let files: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let leaf = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    // Attachment lookup: leaf name -> file_id (Keep is one flat folder).
    let mut by_leaf: HashMap<String, i64> = HashMap::new();
    for (fid, _, path, _) in &files {
        by_leaf.insert(leaf(path), *fid);
    }

    let json_notes: Vec<&(i64, i64, String, i64)> = files
        .iter()
        .filter(|(_, _, p, _)| p.to_ascii_lowercase().ends_with(".json"))
        .collect();
    let mut json_stems: HashMap<String, ()> = HashMap::new();
    for (_, _, p, _) in &json_notes {
        let l = leaf(p);
        json_stems.insert(l.trim_end_matches(".json").to_string(), ());
    }
    // HTML-only notes (old exports): .html with no .json sibling.
    let html_only: Vec<&(i64, i64, String, i64)> = files
        .iter()
        .filter(|(_, _, p, _)| {
            let l = leaf(p);
            l.to_ascii_lowercase().ends_with(".html")
                && !json_stems.contains_key(l.trim_end_matches(".html"))
        })
        .collect();

    let total = (json_notes.len() + html_only.len()) as u64;
    let mut count = 0i64;
    let mut total_size = 0i64;
    let (mut dmin, mut dmax): (Option<i64>, Option<i64>) = (None, None);
    let mut n_lists = 0i64;
    let mut n_attach = 0i64;
    let mut html_fallbacks = 0i64;

    let tx = conn.transaction()?;
    {
        let mut ins = tx.prepare(
            "INSERT INTO keep_notes(file_id, title, text_content, list_json, color, pinned, archived, trashed, labels_json, created_at, edited_at, attachments_json, from_html_fallback)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        )?;

        for (i, (fid, archive_id, path, size)) in json_notes.iter().enumerate() {
            if i % 100 == 0 {
                rep.send("keep", &svc.display_name, i as u64, total, &format!("Reading notes {i}/{total}"));
            }
            total_size += size;
            let Ok(src) = pool.get(*archive_id) else { continue };
            let bytes = {
                let mut guard = src.lock().unwrap();
                match guard.read_all(path) {
                    Ok(b) => b,
                    Err(_) => continue,
                }
            };
            let Ok(v) = serde_json::from_slice::<Value>(crate::util::strip_bom(&bytes)) else {
                continue;
            };
            let Some(obj) = v.as_object() else { continue };
            // Keep note JSONs have these keys; skip Labels.txt-adjacent files.
            if !obj.contains_key("textContent")
                && !obj.contains_key("listContent")
                && !obj.contains_key("userEditedTimestampUsec")
            {
                continue;
            }

            let title = obj.get("title").and_then(|t| t.as_str()).unwrap_or("");
            let text = obj
                .get("textContent")
                .and_then(|t| t.as_str())
                .map(String::from);
            let list_json: Option<String> = obj.get("listContent").and_then(|lc| {
                let items: Vec<ListItem> = lc
                    .as_array()?
                    .iter()
                    .filter_map(|it| {
                        Some(ListItem {
                            text: it.get("text")?.as_str().unwrap_or("").to_string(),
                            checked: it
                                .get("isChecked")
                                .and_then(|c| c.as_bool())
                                .unwrap_or(false),
                        })
                    })
                    .collect();
                serde_json::to_string(&items).ok()
            });
            if list_json.is_some() {
                n_lists += 1;
            }
            let color = obj
                .get("color")
                .and_then(|c| c.as_str())
                .unwrap_or("DEFAULT");
            let pinned = obj.get("isPinned").and_then(|b| b.as_bool()).unwrap_or(false);
            let archived = obj
                .get("isArchived")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let trashed = obj
                .get("isTrashed")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let labels: Vec<String> = obj
                .get("labels")
                .and_then(|l| l.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let created = obj
                .get("createdTimestampUsec")
                .and_then(|t| t.as_i64())
                .map(|us| us / 1_000_000);
            let edited = obj
                .get("userEditedTimestampUsec")
                .and_then(|t| t.as_i64())
                .map(|us| us / 1_000_000);
            let attachments: Vec<AttachmentRef> = obj
                .get("attachments")
                .and_then(|a| a.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|att| {
                            let fp = att.get("filePath")?.as_str()?;
                            let name = fp.rsplit('/').next().unwrap_or(fp).to_string();
                            // Some exports list .jpeg while shipping .jpg — try both.
                            let fid = by_leaf.get(&name).copied().or_else(|| {
                                let alt = name.replace(".jpeg", ".jpg");
                                by_leaf.get(&alt).copied()
                            })?;
                            Some(AttachmentRef {
                                file_id: fid,
                                mime: att
                                    .get("mimetype")
                                    .and_then(|m| m.as_str())
                                    .unwrap_or_else(|| mime_for(&name))
                                    .to_string(),
                                name,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            n_attach += attachments.len() as i64;

            if let Some(e) = edited {
                dmin = Some(dmin.map_or(e, |m| m.min(e)));
                dmax = Some(dmax.map_or(e, |m| m.max(e)));
            }
            ins.execute(params![
                fid,
                title,
                text,
                list_json,
                color,
                pinned as i64,
                archived as i64,
                trashed as i64,
                serde_json::to_string(&labels)?,
                created,
                edited,
                serde_json::to_string(&attachments)?,
                0i64
            ])?;
            count += 1;
        }

        // HTML fallback for old-format notes.
        for (fid, archive_id, path, size) in &html_only {
            total_size += size;
            let Ok(src) = pool.get(*archive_id) else { continue };
            let bytes = {
                let mut guard = src.lock().unwrap();
                match guard.read_all(path) {
                    Ok(b) => b,
                    Err(_) => continue,
                }
            };
            let html = String::from_utf8_lossy(&bytes);
            let doc = scraper::Html::parse_document(&html);
            let title_sel = scraper::Selector::parse(".title").unwrap();
            let content_sel = scraper::Selector::parse(".content").unwrap();
            let title = doc
                .select(&title_sel)
                .next()
                .map(|e| e.text().collect::<String>())
                .unwrap_or_else(|| leaf(path).trim_end_matches(".html").to_string());
            let text = doc
                .select(&content_sel)
                .next()
                .map(|e| {
                    // <br> handling: scraper text() drops them; use inner_html swap.
                    let inner = e.inner_html();
                    let inner = inner.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
                    let frag = scraper::Html::parse_fragment(&inner);
                    frag.root_element().text().collect::<String>()
                })
                .unwrap_or_default();
            if text.trim().is_empty() && title.trim().is_empty() {
                continue;
            }
            ins.execute(params![
                fid,
                title.trim(),
                text,
                Option::<String>::None,
                "DEFAULT",
                0i64,
                0i64,
                0i64,
                "[]",
                Option::<i64>::None,
                Option::<i64>::None,
                "[]",
                1i64
            ])?;
            count += 1;
            html_fallbacks += 1;
        }
    }
    tx.commit()?;

    set_service_stats(conn, svc.service_id, count, total_size, dmin, dmax)?;
    add_health(
        conn,
        svc.service_id,
        note(
            "good",
            format!("{count} notes ({n_lists} checklists, {n_attach} attachments)"),
        ),
    )?;
    if html_fallbacks > 0 {
        add_health(
            conn,
            svc.service_id,
            note("info", format!("{html_fallbacks} old-format notes recovered from HTML")),
        )?;
    }
    Ok(())
}
