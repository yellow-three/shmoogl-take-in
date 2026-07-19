//! Keep export: Markdown with YAML front-matter (color/labels/pinned) plus an
//! attachments folder — drops straight into Obsidian or Joplin.

use super::{ExportCtx, Section};
use anyhow::Result;
use chrono::TimeZone;
use serde_json::Value;
use std::io::Write;

pub fn export(ctx: &ExportCtx) -> Result<Section> {
    let mut section = Section {
        name: "Keep".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Keep");
    let attach_dir = root.join("attachments");

    let rows: Vec<(
        i64,
        String,
        Option<String>,
        Option<String>,
        String,
        i64,
        i64,
        String,
        Option<i64>,
        String,
    )> = {
        let mut stmt = ctx.conn.prepare(
            "SELECT id, title, text_content, list_json, color, pinned, archived,
                    labels_json, edited_at, attachments_json
             FROM keep_notes WHERE trashed = 0 ORDER BY pinned DESC, edited_at DESC",
        )?;
        let r = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?;
        r.collect::<std::result::Result<_, _>>()?
    };
    if rows.is_empty() {
        section.notes.push("No Keep notes in this export".into());
        return Ok(section);
    }
    std::fs::create_dir_all(&root)?;

    let total = rows.len() as u64;
    let mut used_names: std::collections::HashSet<String> = Default::default();
    let mut attachments_written = 0i64;

    for (i, (id, title, text, list_json, color, pinned, archived, labels_json, edited_at, attachments_json)) in
        rows.iter().enumerate()
    {
        if i % 50 == 0 {
            ctx.rep.send("export", "Keep", i as u64, total, &format!("Keep {i}/{total}"));
        }
        let labels: Vec<String> = serde_json::from_str(labels_json).unwrap_or_default();
        let base = if title.trim().is_empty() {
            format!("note-{id}")
        } else {
            crate::util::safe_filename(title)
        };
        let mut name = format!("{base}.md");
        let mut n = 2;
        while used_names.contains(&name) {
            name = format!("{base} ({n}).md");
            n += 1;
        }
        used_names.insert(name.clone());

        let mut out = std::io::BufWriter::new(std::fs::File::create(root.join(&name))?);
        // Front-matter
        writeln!(out, "---")?;
        writeln!(out, "title: {}", yaml_str(title))?;
        if let Some(e) = edited_at {
            if let Some(dt) = chrono::Utc.timestamp_opt(*e, 0).single() {
                writeln!(out, "updated: {}", dt.format("%Y-%m-%dT%H:%M:%SZ"))?;
            }
        }
        if *pinned != 0 {
            writeln!(out, "pinned: true")?;
        }
        if *archived != 0 {
            writeln!(out, "archived: true")?;
        }
        if color != "DEFAULT" {
            writeln!(out, "color: {}", color.to_lowercase())?;
        }
        if !labels.is_empty() {
            writeln!(out, "tags:")?;
            for l in &labels {
                writeln!(out, "  - {}", yaml_str(l))?;
            }
        }
        writeln!(out, "---")?;
        writeln!(out)?;
        if !title.trim().is_empty() {
            writeln!(out, "# {title}")?;
            writeln!(out)?;
        }
        if let Some(list) = list_json.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            if let Some(items) = list.as_array() {
                for it in items {
                    let checked = it.get("checked").and_then(|c| c.as_bool()).unwrap_or(false);
                    let text = it.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    writeln!(out, "- [{}] {}", if checked { "x" } else { " " }, text)?;
                }
                writeln!(out)?;
            }
        } else if let Some(t) = text {
            writeln!(out, "{t}")?;
            writeln!(out)?;
        }

        // Attachments: copy from archives; link relatively.
        let atts: Vec<Value> = serde_json::from_str(attachments_json).unwrap_or_default();
        for att in &atts {
            let Some(fid) = att.get("fileId").and_then(|f| f.as_i64()) else { continue };
            let name = att
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("attachment");
            let Ok((archive_id, entry_path, _, _)) = crate::query::file_source(ctx.conn, fid)
            else {
                continue;
            };
            std::fs::create_dir_all(&attach_dir)?;
            let safe = crate::util::safe_filename(name);
            let dest = attach_dir.join(&safe);
            if !dest.exists() {
                if let Ok(src) = ctx.pool.get(archive_id) {
                    let bytes = {
                        let mut guard = src.lock().unwrap();
                        guard.read_all(&entry_path)
                    };
                    if let Ok(b) = bytes {
                        std::fs::write(&dest, b)?;
                        attachments_written += 1;
                    }
                }
            }
            writeln!(out, "![[attachments/{safe}]]")?;
        }
        out.flush()?;
        section.written += 1;
    }
    if attachments_written > 0 {
        section
            .notes
            .push(format!("{attachments_written} attachments copied"));
    }
    ctx.rep.send("export", "Keep", total, total, "Keep done");
    Ok(section)
}

fn yaml_str(s: &str) -> String {
    // Full double-quoted-scalar escaping: a raw newline in a title would
    // otherwise break out of the front-matter block ("---" injection).
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
