//! Histories export: tidy CSV + JSON per category.

use super::{ExportCtx, Section};
use anyhow::Result;
use serde_json::{json, Value};
use std::io::Write;

pub fn export(ctx: &ExportCtx) -> Result<Section> {
    let mut section = Section {
        name: "Histories".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Histories");

    let categories: Vec<String> = {
        let mut stmt = ctx
            .conn
            .prepare("SELECT DISTINCT category FROM history_items ORDER BY category")?;
        let r = stmt.query_map([], |r| r.get(0))?;
        r.collect::<std::result::Result<_, _>>()?
    };
    if categories.is_empty() {
        section.notes.push("No history data in this export".into());
        return Ok(section);
    }
    std::fs::create_dir_all(&root)?;

    let mut names = super::UniqueNames::default();
    for (ci, cat) in categories.iter().enumerate() {
        ctx.rep.send(
            "export",
            "Histories",
            ci as u64,
            categories.len() as u64,
            &format!("Histories: {cat}"),
        );
        let safe = names.claim(&crate::util::safe_filename(&cat.replace(':', " - ")), "");

        let rows: Vec<(Option<i64>, String, Option<String>, Option<String>, Option<String>)> = {
            let mut stmt = ctx.conn.prepare(
                "SELECT ts, title, url, subtitle, detail_json FROM history_items
                 WHERE category = ?1 ORDER BY (ts IS NULL) ASC, ts DESC, id ASC",
            )?;
            let r = stmt.query_map([cat], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            r.collect::<std::result::Result<_, _>>()?
        };

        // CSV
        {
            let mut w = csv::Writer::from_path(root.join(format!("{safe}.csv")))?;
            w.write_record(["timestamp_utc", "title", "url", "detail"])?;
            for (ts, title, url, subtitle, _) in &rows {
                let stamp = ts
                    .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_default();
                w.write_record([
                    stamp.as_str(),
                    title.as_str(),
                    url.as_deref().unwrap_or(""),
                    subtitle.as_deref().unwrap_or(""),
                ])?;
            }
            w.flush()?;
        }
        // JSON
        {
            let items: Vec<Value> = rows
                .iter()
                .map(|(ts, title, url, subtitle, detail)| {
                    json!({
                        "timestamp": ts,
                        "title": title,
                        "url": url,
                        "subtitle": subtitle,
                        "detail": detail.as_deref().and_then(|d| serde_json::from_str::<Value>(d).ok()),
                    })
                })
                .collect();
            let mut f = std::io::BufWriter::new(std::fs::File::create(
                root.join(format!("{safe}.json")),
            )?);
            serde_json::to_writer_pretty(&mut f, &items)?;
            f.flush()?;
        }
        section.written += rows.len() as i64;
    }
    section
        .notes
        .push(format!("{} categories, CSV + JSON each", categories.len()));
    ctx.rep.send(
        "export",
        "Histories",
        categories.len() as u64,
        categories.len() as u64,
        "Histories done",
    );
    Ok(section)
}
