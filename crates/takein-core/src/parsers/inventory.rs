//! Inventory-level "parser" for services we don't deep-parse (Drive, and the
//! long tail of small folders): counts, sizes and a type breakdown.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use anyhow::Result;
use rusqlite::Connection;
use std::collections::HashMap;

pub fn parse(
    conn: &mut Connection,
    _pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("detect", &svc.display_name, 0, 0, "");
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let files: Vec<(String, i64, Option<i64>)> = {
        let mut stmt = conn.prepare(
            "SELECT entry_path, size, mtime FROM files WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let count = files.len() as i64;
    let total: i64 = files.iter().map(|(_, s, _)| s).sum();
    // Zip DOS-epoch placeholder mtimes (1980) are noise, not dates.
    let dates: Vec<i64> = files
        .iter()
        .filter_map(|(_, _, m)| *m)
        .filter(|&t| t > 631_152_000)
        .collect();
    set_service_stats(
        conn,
        svc.service_id,
        count,
        total,
        dates.iter().min().copied(),
        dates.iter().max().copied(),
    )?;

    // Type breakdown for the card.
    let mut by_ext: HashMap<String, i64> = HashMap::new();
    for (p, _, _) in &files {
        let ext = p.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let bucket = match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" => "images",
            "mp4" | "mov" | "avi" | "mkv" | "webm" => "videos",
            "doc" | "docx" | "odt" | "pdf" | "txt" | "md" => "documents",
            "xls" | "xlsx" | "ods" | "csv" => "spreadsheets",
            "ppt" | "pptx" | "odp" => "presentations",
            "mp3" | "m4a" | "wav" | "flac" | "ogg" => "audio",
            "json" | "html" => "metadata",
            _ => "other",
        };
        *by_ext.entry(bucket.to_string()).or_default() += 1;
    }
    let mut parts: Vec<(String, i64)> = by_ext.into_iter().collect();
    parts.sort_by(|a, b| b.1.cmp(&a.1));
    let breakdown = parts
        .iter()
        .take(4)
        .map(|(k, v)| format!("{v} {k}"))
        .collect::<Vec<_>>()
        .join(", ");
    if count > 0 {
        add_health(conn, svc.service_id, note("info", format!("Files listed, not deep-parsed: {breakdown}")))?;
    }
    Ok(())
}
