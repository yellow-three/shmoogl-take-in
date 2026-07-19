//! vCard contacts parser. Groups come from the folder structure; photos are
//! either embedded (PHOTO;ENCODING=b) or sibling image files.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use anyhow::Result;
use rusqlite::{params, Connection};

#[derive(Debug, Default)]
struct VCard {
    fn_name: String,
    n_name: String,
    emails: Vec<String>,
    phones: Vec<String>,
    orgs: Vec<String>,
    photo_b64: Option<String>,
    raw: String,
}

/// Unfold RFC 6350 folded lines (continuation = leading space/tab).
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            let cont = &line[1..];
            out.last_mut().unwrap().push_str(cont);
        } else {
            out.push(line.to_string());
        }
    }
    out
}

fn parse_vcards(text: &str) -> Vec<VCard> {
    let mut cards = Vec::new();
    let mut current: Option<(VCard, Vec<String>)> = None;
    for line in unfold(text) {
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("BEGIN:VCARD") {
            current = Some((VCard::default(), vec![line]));
            continue;
        }
        let Some((card, raw_lines)) = current.as_mut() else { continue };
        raw_lines.push(line.clone());
        if upper.starts_with("END:VCARD") {
            let (mut card, raw_lines) = current.take().unwrap();
            card.raw = raw_lines.join("\r\n");
            if card.fn_name.is_empty() {
                card.fn_name = card.n_name.clone();
            }
            cards.push(card);
            continue;
        }
        // Property: NAME[;PARAMS]:VALUE — possibly with item1. prefix
        let Some(colon) = line.find(':') else { continue };
        let (lhs, value) = line.split_at(colon);
        let value = &value[1..];
        let lhs = lhs.split_once('.').map(|(_, r)| r).unwrap_or(lhs); // strip item1.
        let prop = lhs.split(';').next().unwrap_or("").to_ascii_uppercase();
        match prop.as_str() {
            "FN" => card.fn_name = unescape(value),
            "N" => {
                let parts: Vec<String> = value.split(';').map(unescape).collect();
                // Family;Given;Middle;Prefix;Suffix → "Given Family"
                let given = parts.get(1).cloned().unwrap_or_default();
                let family = parts.first().cloned().unwrap_or_default();
                card.n_name = format!("{given} {family}").trim().to_string();
            }
            "EMAIL" => {
                let v = unescape(value);
                if !v.is_empty() && !card.emails.contains(&v) {
                    card.emails.push(v);
                }
            }
            "TEL" => {
                let v = unescape(value);
                if !v.is_empty() && !card.phones.contains(&v) {
                    card.phones.push(v);
                }
            }
            "ORG" => {
                let v = unescape(value).replace(';', " ").trim().to_string();
                if !v.is_empty() {
                    card.orgs.push(v);
                }
            }
            "PHOTO" => {
                let params = lhs.to_ascii_uppercase();
                if params.contains("ENCODING=B") || params.contains("BASE64") {
                    card.photo_b64 = Some(value.trim().to_string());
                }
            }
            _ => {}
        }
    }
    cards
}

fn unescape(v: &str) -> String {
    v.replace("\\n", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
        .trim()
        .to_string()
}

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let vcfs: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\' AND LOWER(entry_path) LIKE '%.vcf'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let mut count = 0i64;
    let mut total_size = 0i64;
    let mut all_contacts_seen = false;
    let n_files = vcfs.len();

    for (i, (file_id, archive_id, path, size)) in vcfs.iter().enumerate() {
        rep.send("contacts", &svc.display_name, i as u64, n_files as u64, path);
        total_size += size;
        // Group name: folder immediately above the file, relative to root.
        let rel = path
            .strip_prefix(&format!("{}/", svc.root_path))
            .unwrap_or(path);
        let group = match rel.rfind('/') {
            Some(idx) => rel[..idx].to_string(),
            None => String::new(),
        };
        if group.eq_ignore_ascii_case("All Contacts") {
            all_contacts_seen = true;
        }
        let src = pool.get(*archive_id)?;
        let bytes = {
            let mut guard = src.lock().unwrap();
            guard.read_all(path)?
        };
        let text = String::from_utf8_lossy(crate::util::strip_bom(&bytes));
        let cards = parse_vcards(&text);
        let tx = conn.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO contacts(file_id, group_name, display_name, emails_json, phones_json, orgs_json, photo_b64, vcard_blob)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            )?;
            for c in &cards {
                ins.execute(params![
                    file_id,
                    group,
                    c.fn_name,
                    serde_json::to_string(&c.emails)?,
                    serde_json::to_string(&c.phones)?,
                    serde_json::to_string(&c.orgs)?,
                    c.photo_b64,
                    c.raw
                ])?;
                count += 1;
            }
        }
        tx.commit()?;
    }

    // De-emphasize duplicates: contacts in "All Contacts" that also exist in a
    // named group keep both rows (the UI groups them) — informational only.
    set_service_stats(conn, svc.service_id, count, total_size, None, None)?;
    let with_photo: i64 = conn.query_row(
        "SELECT COUNT(*) FROM contacts WHERE photo_b64 IS NOT NULL",
        [],
        |r| r.get(0),
    )?;
    add_health(
        conn,
        svc.service_id,
        note(
            "good",
            format!("{count} contacts across {n_files} file(s); {with_photo} with photos"),
        ),
    )?;
    let _ = all_contacts_seen;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vcards() {
        let text = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Israelsen;Andrew;;;\r\nFN:Andrew Israelsen\r\nEMAIL;TYPE=INTERNET:a@b.com\r\nTEL;TYPE=CELL:+1 555 000 1111\r\nORG:Invite Networks\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:Second\r\n Person\r\nEND:VCARD\r\n";
        let cards = parse_vcards(text);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].fn_name, "Andrew Israelsen");
        assert_eq!(cards[0].emails, vec!["a@b.com"]);
        assert_eq!(cards[0].phones, vec!["+1 555 000 1111"]);
        assert_eq!(cards[1].fn_name, "SecondPerson");
    }
}
