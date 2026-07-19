//! Location History detector-and-explainer. MVP shows WHAT location data
//! exists and explains the 2024 on-device migration; the map viewer is v2.
//! Three incompatible schemas can coexist (docs/FORMATS.md §3):
//!   Records.json {"locations": …}, Semantic monthly {"timelineObjects": …},
//!   and the phone export {"semanticSegments": …}.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use anyhow::Result;
use rusqlite::Connection;

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("histories", "Location", 0, 0, "Checking location data…");
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let files: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let total_size: i64 = files.iter().map(|(_, _, _, s)| s).sum();
    let leaf = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();

    let mut has_records = false;
    let mut records_size = 0i64;
    let mut semantic_months = 0usize;
    let mut semantic_years: Vec<String> = Vec::new();
    let mut has_phone_export = false;

    for (_fid, archive_id, path, size) in &files {
        let l = leaf(path);
        match l.as_str() {
            "Records.json" => {
                has_records = *size > 2;
                records_size = *size;
            }
            "Timeline.json" | "location-history.json" => {
                // Confirm phone-export schema by sniffing.
                if let Ok(src) = pool.get(*archive_id) {
                    let head = {
                        let mut g = src.lock().unwrap();
                        g.read_head(path, 4096).unwrap_or_default()
                    };
                    let s = String::from_utf8_lossy(&head);
                    if s.contains("semanticSegments") || s.contains("rawSignals") {
                        has_phone_export = true;
                    }
                }
            }
            _ => {}
        }
        if path.contains("Semantic Location History") && l.ends_with(".json") {
            semantic_months += 1;
            // ".../2024/2024_JANUARY.json" → "2024"
            if let Some(year) = l.split('_').next() {
                if year.len() == 4 && !semantic_years.contains(&year.to_string()) {
                    semantic_years.push(year.to_string());
                }
            }
        }
    }
    semantic_years.sort();

    set_service_stats(conn, svc.service_id, files.len() as i64, total_size, None, None)?;

    if has_records {
        add_health(
            conn,
            svc.service_id,
            note(
                "good",
                format!(
                    "Raw location records present ({:.1} MB)",
                    records_size as f64 / 1_048_576.0
                ),
            ),
        )?;
    }
    if semantic_months > 0 {
        add_health(
            conn,
            svc.service_id,
            note(
                "good",
                format!(
                    "Semantic timeline: {semantic_months} monthly files covering {}",
                    semantic_years.join(", ")
                ),
            ),
        )?;
    }
    if has_phone_export {
        add_health(conn, svc.service_id, note("good", "Phone Timeline export present"))?;
    }
    if !has_records && semantic_months == 0 && !has_phone_export {
        add_health(
            conn,
            svc.service_id,
            note(
                "warn",
                "Location History folder is present but empty — since 2024 Google keeps Timeline data on your phone. Get it via Google Maps → Settings → Personal content → Export Timeline data, then drop the file next to your zips.",
            ),
        )?;
    } else {
        add_health(
            conn,
            svc.service_id,
            note(
                "info",
                "A map viewer for this data is planned — the files are safe to keep for it",
            ),
        )?;
        if !has_phone_export {
            add_health(
                conn,
                svc.service_id,
                note(
                    "info",
                    "Data after ~2024 lives on your phone (Google Maps → Settings → Personal content → Export Timeline data)",
                ),
            )?;
        }
    }
    Ok(())
}
