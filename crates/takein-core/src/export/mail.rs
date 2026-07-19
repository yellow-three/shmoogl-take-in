//! Mail export: split the giant mbox into one .mbox per Gmail label
//! (Thunderbird-ready) or per-label .eml folder trees. Message bytes are
//! copied verbatim from the source — mboxrd escaping is preserved as-is.

use super::{ExportCtx, MailFormat, Section};
use crate::parsers::mail::read_message_bytes;
use anyhow::Result;
use rusqlite::params;
use std::collections::HashMap;
use std::io::Write;

pub fn export(ctx: &ExportCtx, format: MailFormat) -> Result<Section> {
    let mut section = Section {
        name: "Mail".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Mail");
    std::fs::create_dir_all(&root)?;

    let labels: Vec<(i64, String)> = {
        let mut stmt = ctx
            .conn
            .prepare("SELECT id, name FROM mail_labels ORDER BY name")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let total_msgs: i64 = ctx
        .conn
        .query_row("SELECT COUNT(*) FROM mail_messages", [], |r| r.get(0))?;

    // Skip the giant category labels that would duplicate everything? No —
    // faithful per-label split; the report lists sizes so the user can prune.
    let mut written_total = 0i64;
    let mut label_files: HashMap<String, i64> = HashMap::new();

    for (li, (label_id, label_name)) in labels.iter().enumerate() {
        let safe = crate::util::safe_filename(&label_name.replace('/', " - "));
        ctx.rep.send(
            "export",
            "Mail",
            li as u64,
            labels.len() as u64,
            &format!("Mail label: {label_name}"),
        );

        let ids: Vec<i64> = {
            let mut stmt = ctx.conn.prepare(
                "SELECT m.id FROM mail_messages m
                 JOIN mail_message_labels ml ON ml.message_id = m.id
                 WHERE ml.label_id = ?1
                 ORDER BY (m.date IS NULL) ASC, m.date ASC, m.id ASC",
            )?;
            let rows = stmt.query_map(params![label_id], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if ids.is_empty() {
            continue;
        }

        match format {
            MailFormat::Mbox => {
                let path = root.join(format!("{safe}.mbox"));
                let mut out = std::io::BufWriter::new(std::fs::File::create(&path)?);
                for id in &ids {
                    match read_message_bytes(ctx.conn, ctx.pool, *id) {
                        Ok(bytes) => {
                            out.write_all(&bytes)?;
                            // Message blocks in the source end with their EOL;
                            // ensure separation stays valid.
                            if !bytes.ends_with(b"\n") {
                                out.write_all(b"\r\n")?;
                            }
                            written_total += 1;
                        }
                        Err(e) => {
                            section.skipped += 1;
                            section.notes.push(format!("message {id}: {e}"));
                        }
                    }
                }
                out.flush()?;
                label_files.insert(label_name.clone(), ids.len() as i64);
            }
            MailFormat::Eml => {
                let dir = root.join(&safe);
                std::fs::create_dir_all(&dir)?;
                for id in &ids {
                    match read_message_bytes(ctx.conn, ctx.pool, *id) {
                        Ok(bytes) => {
                            // Strip the leading "From " separator line for .eml.
                            let body = match bytes.iter().position(|&b| b == b'\n') {
                                Some(pos) if bytes.starts_with(b"From ") => &bytes[pos + 1..],
                                _ => &bytes[..],
                            };
                            let (date, subject): (Option<i64>, Option<String>) =
                                ctx.conn.query_row(
                                    "SELECT date, subject FROM mail_messages WHERE id = ?1",
                                    [id],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )?;
                            let stamp = date
                                .and_then(|d| {
                                    chrono::DateTime::from_timestamp(d, 0)
                                        .map(|dt| dt.format("%Y%m%d-%H%M%S").to_string())
                                })
                                .unwrap_or_else(|| "undated".into());
                            let subj = crate::util::safe_filename(
                                subject.as_deref().unwrap_or("no subject"),
                            );
                            let subj: String = subj.chars().take(60).collect();
                            let path = dir.join(format!("{stamp} {subj} [{id}].eml"));
                            std::fs::write(path, body)?;
                            written_total += 1;
                        }
                        Err(e) => {
                            section.skipped += 1;
                            section.notes.push(format!("message {id}: {e}"));
                        }
                    }
                }
                label_files.insert(label_name.clone(), ids.len() as i64);
            }
        }
    }

    section.written = written_total;
    section.notes.insert(
        0,
        format!(
            "{} label files from {total_msgs} unique messages (a message with 3 labels lands in 3 files)",
            label_files.len()
        ),
    );
    if format == MailFormat::Mbox {
        section.notes.push(
            "Thunderbird: copy .mbox files (without extension) into your profile's Mail/Local Folders/".into(),
        );
    }
    ctx.rep.send("export", "Mail", labels.len() as u64, labels.len() as u64, "Mail done");
    Ok(section)
}
