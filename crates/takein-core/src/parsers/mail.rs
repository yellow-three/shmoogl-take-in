//! Gmail mbox parser. One streaming pass records (byte_offset, byte_len) plus
//! the headers we care about — bodies are NEVER copied into SQLite.
//!
//! Random access inside a deflate-compressed zip entry isn't possible, so:
//!   - STORED entries: offsets index straight into the source zip (no copies).
//!   - DEFLATED entries: the mbox is spooled once (decompressed) into the app
//!     cache; offsets index into the spool. The spool is disposable cache.
//!     (Deviation from ARCHITECTURE.md's "read from the archive on demand" —
//!     that assumed range reads into compressed members, which deflate can't do.)
//!
//! Labels live only in `X-Gmail-Labels:` (comma-separated, RFC-2047 encoded) —
//! this is the thing every other tool throws away.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::{Compression, SourcePool};
use crate::util::{decode_rfc2047, parse_rfc2822};
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};

struct MsgRec {
    offset: u64,
    len: u64,
    msg_id: Option<String>,
    date: Option<i64>,
    from: Option<String>,
    to: Option<String>,
    subject: Option<String>,
    labels: Vec<String>,
}

/// Streaming mbox splitter: finds "From " separator lines, captures headers.
struct MboxScanner<W: FnMut(MsgRec)> {
    pos: u64,
    msg_start: Option<u64>,
    prev_blank: bool,
    in_headers: bool,
    header_buf: Vec<u8>,
    header_bytes: usize,
    emit: W,
}

const MAX_HEADER_BYTES: usize = 256 * 1024;

impl<W: FnMut(MsgRec)> MboxScanner<W> {
    fn new(emit: W) -> Self {
        Self {
            pos: 0,
            msg_start: None,
            prev_blank: true, // file start counts as boundary
            in_headers: false,
            header_buf: Vec::new(),
            header_bytes: 0,
            emit,
        }
    }

    fn feed_line(&mut self, line: &[u8]) {
        let is_from_line = self.prev_blank && line.starts_with(b"From ");
        if is_from_line {
            self.finish_message(self.pos);
            self.msg_start = Some(self.pos);
            self.in_headers = true;
            self.header_buf.clear();
            self.header_bytes = 0;
        } else if self.in_headers {
            let stripped = strip_eol(line);
            if stripped.is_empty() {
                self.in_headers = false;
            } else if self.header_bytes < MAX_HEADER_BYTES {
                self.header_buf.extend_from_slice(line);
                self.header_bytes += line.len();
            }
        }
        let stripped = strip_eol(line);
        self.prev_blank = stripped.is_empty();
        self.pos += line.len() as u64;
    }

    fn finish_message(&mut self, end: u64) {
        if let Some(start) = self.msg_start.take() {
            let rec = parse_headers(&self.header_buf, start, end - start);
            (self.emit)(rec);
        }
    }

    fn finish(&mut self) {
        self.finish_message(self.pos);
    }
}

fn strip_eol(line: &[u8]) -> &[u8] {
    let mut l = line;
    if l.ends_with(b"\n") {
        l = &l[..l.len() - 1];
    }
    if l.ends_with(b"\r") {
        l = &l[..l.len() - 1];
    }
    l
}

/// Unfold headers and pull out the fields we index.
fn parse_headers(raw: &[u8], offset: u64, len: u64) -> MsgRec {
    let mut rec = MsgRec {
        offset,
        len,
        msg_id: None,
        date: None,
        from: None,
        to: None,
        subject: None,
        labels: Vec::new(),
    };
    let text = String::from_utf8_lossy(raw);
    let mut current: Option<(String, String)> = None;
    let mut handle = |name: &str, value: &str| {
        let v = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "message-id" => rec.msg_id = Some(v.trim_matches(['<', '>']).to_string()),
            "date" => rec.date = parse_rfc2822(v),
            "from" => rec.from = Some(decode_rfc2047(v)),
            "to" => rec.to = Some(decode_rfc2047(v)),
            "subject" => rec.subject = Some(decode_rfc2047(v)),
            "x-gmail-labels" => {
                let decoded = decode_rfc2047(v);
                rec.labels = decoded
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            _ => {}
        }
    };
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some((_, val)) = current.as_mut() {
                val.push(' ');
                val.push_str(line.trim_start());
            }
            continue;
        }
        if let Some((name, val)) = current.take() {
            handle(&name, &val);
        }
        if let Some(colon) = line.find(':') {
            let name = line[..colon].to_string();
            let val = line[colon + 1..].to_string();
            current = Some((name, val));
        }
    }
    if let Some((name, val)) = current.take() {
        handle(&name, &val);
    }
    rec
}

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let mboxes: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\' AND LOWER(entry_path) LIKE '%.mbox'",
        )?;
        let rows = stmt.query_map([&like], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let cache_dir: String = crate::db::meta_get(conn, "cache_dir")?.unwrap_or_default();
    let mut total_messages: i64 = 0;
    let mut label_counts: HashMap<String, i64> = HashMap::new();
    let mut date_min: Option<i64> = None;
    let mut date_max: Option<i64> = None;
    let mut total_size: i64 = 0;

    for (file_id, archive_id, entry_path, size) in &mboxes {
        total_size += size;
        let label = entry_path.rsplit('/').next().unwrap_or(entry_path);
        rep.send("mail", label, 0, *size as u64, &format!("Indexing {label}…"));

        let src = pool.get(*archive_id)?;
        let (compression, data_start, _) = {
            let mut guard = src.lock().unwrap();
            guard.entry_layout(entry_path)?
        };

        // Decide read strategy: direct-range for stored entries; spool for deflated.
        let (spool_path, direct_base): (Option<String>, Option<i64>) = match compression {
            Compression::Stored => (None, Some(data_start as i64)),
            Compression::Other => {
                // Key includes the archive so two exports holding the same
                // canonical mbox path never share (and clobber) one spool.
                let spool = format!(
                    "{}/mail-spool-{}.mbox",
                    cache_dir,
                    blake3::hash(format!("{archive_id}|{entry_path}").as_bytes()).to_hex()
                );
                (Some(spool), None)
            }
        };

        conn.execute(
            "INSERT INTO mail_sources(file_id, spool_path, direct_base_offset) VALUES (?1, ?2, ?3)",
            params![file_id, spool_path, direct_base],
        )?;
        let source_id = conn.last_insert_rowid();

        // Single streaming pass: scan + (optionally) spool.
        let mut records: Vec<MsgRec> = Vec::new();
        {
            let mut spool_file = match &spool_path {
                Some(p) => Some(std::io::BufWriter::new(
                    std::fs::File::create(p)
                        .with_context(|| format!("creating mail spool {p}"))?,
                )),
                None => None,
            };
            let mut scanner = MboxScanner::new(|rec| records.push(rec));
            let mut guard = src.lock().unwrap();
            let entry_size = *size as u64;
            let rep2 = rep.clone();
            let label2 = label.to_string();
            guard.with_stream(entry_path, |stream| {
                let mut reader = BufReader::with_capacity(1 << 20, ByteCounter::new(stream));
                let mut line = Vec::with_capacity(4096);
                let mut read_total = 0u64;
                let mut next_report = 0u64;
                loop {
                    line.clear();
                    let n = reader.read_until(b'\n', &mut line)?;
                    if n == 0 {
                        break;
                    }
                    read_total += n as u64;
                    if read_total >= next_report {
                        rep2.send(
                            "mail",
                            &label2,
                            read_total.min(entry_size),
                            entry_size,
                            &format!(
                                "Indexing {label2}: {} MB read",
                                read_total / (1024 * 1024)
                            ),
                        );
                        next_report = read_total + 64 * 1024 * 1024;
                    }
                    if let Some(sf) = spool_file.as_mut() {
                        sf.write_all(&line)?;
                    }
                    scanner.feed_line(&line);
                }
                scanner.finish();
                if let Some(mut sf) = spool_file.take() {
                    sf.flush()?;
                }
                Ok(())
            })?;
        }

        // Write records.
        let tx = conn.transaction()?;
        {
            let mut ins_msg = tx.prepare(
                "INSERT INTO mail_messages(source_id, byte_offset, byte_len, msg_id, date, from_addr, to_addr, subject)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            )?;
            let mut label_ids: HashMap<String, i64> = HashMap::new();
            {
                let mut get_label = tx.prepare(
                    "INSERT INTO mail_labels(name) VALUES (?1)
                     ON CONFLICT(name) DO UPDATE SET name = name RETURNING id",
                )?;
                let mut ins_ml = tx.prepare(
                    "INSERT OR IGNORE INTO mail_message_labels(message_id, label_id) VALUES (?1, ?2)",
                )?;
                for rec in &records {
                    ins_msg.execute(params![
                        source_id,
                        rec.offset as i64,
                        rec.len as i64,
                        rec.msg_id,
                        rec.date,
                        rec.from,
                        rec.to,
                        rec.subject
                    ])?;
                    let msg_row = tx.last_insert_rowid();
                    if let Some(d) = rec.date {
                        date_min = Some(date_min.map_or(d, |m| m.min(d)));
                        date_max = Some(date_max.map_or(d, |m| m.max(d)));
                    }
                    for l in &rec.labels {
                        let id = if let Some(id) = label_ids.get(l) {
                            *id
                        } else {
                            let id: i64 = get_label.query_row([l], |r| r.get(0))?;
                            label_ids.insert(l.clone(), id);
                            id
                        };
                        ins_ml.execute(params![msg_row, id])?;
                        *label_counts.entry(l.clone()).or_default() += 1;
                    }
                }
            }
        }
        tx.commit()?;
        conn.execute(
            "UPDATE mail_sources SET message_count = ?2 WHERE id = ?1",
            params![source_id, records.len() as i64],
        )?;
        total_messages += records.len() as i64;
        rep.send(
            "mail",
            label,
            *size as u64,
            *size as u64,
            &format!("{label}: {} messages", records.len()),
        );
    }

    set_service_stats(conn, svc.service_id, total_messages, total_size, date_min, date_max)?;
    let user_labels = label_counts
        .keys()
        .filter(|l| {
            !matches!(
                l.as_str(),
                "Inbox" | "Sent" | "Archived" | "Starred" | "Important" | "Unread" | "Opened"
                    | "Spam" | "Trash" | "Drafts" | "Chat"
            ) && !l.starts_with("Category ")
        })
        .count();
    add_health(
        conn,
        svc.service_id,
        note(
            "good",
            format!(
                "{} mbox file(s), {total_messages} messages, {user_labels} user labels preserved",
                mboxes.len()
            ),
        ),
    )?;
    let undated: i64 = conn.query_row(
        "SELECT COUNT(*) FROM mail_messages WHERE date IS NULL",
        [],
        |r| r.get(0),
    )?;
    if undated > 0 {
        add_health(conn, svc.service_id, note("info", format!("{undated} messages have no parseable date")))?;
    }
    Ok(())
}

/// Wraps a reader to keep spool + scan positions aligned (also lets BufReader
/// own something Send-free).
struct ByteCounter<'a> {
    inner: &'a mut dyn Read,
}

impl<'a> ByteCounter<'a> {
    fn new(inner: &'a mut dyn Read) -> Self {
        Self { inner }
    }
}

impl Read for ByteCounter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

/// Fetch raw message bytes for the reader pane / export.
pub fn read_message_bytes(
    conn: &Connection,
    pool: &SourcePool,
    message_id: i64,
) -> Result<Vec<u8>> {
    let (source_id, offset, len): (i64, i64, i64) = conn.query_row(
        "SELECT source_id, byte_offset, byte_len FROM mail_messages WHERE id = ?1",
        [message_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (file_id, spool_path, direct_base): (i64, Option<String>, Option<i64>) = conn.query_row(
        "SELECT file_id, spool_path, direct_base_offset FROM mail_sources WHERE id = ?1",
        [source_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if let Some(spool) = spool_path {
        return crate::source::read_file_range(
            std::path::Path::new(&spool),
            offset as u64,
            len as u64,
        );
    }
    // Direct range read: stored zip entry, or plain file in an extracted dir.
    let (archive_id, archive_path, kind, entry_path): (i64, String, String, String) = conn
        .query_row(
            "SELECT f.archive_id, a.path, a.kind, f.entry_path
             FROM files f JOIN archives a ON a.id = f.archive_id WHERE f.id = ?1",
            [file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    let _ = archive_id;
    if kind == "dir" {
        let p = crate::source::dir_entry_path(std::path::Path::new(&archive_path), &entry_path);
        return crate::source::read_file_range(&p, offset as u64, len as u64);
    }
    let base = direct_base.unwrap_or(0) as u64;
    crate::source::read_file_range(
        std::path::Path::new(&archive_path),
        base + offset as u64,
        len as u64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_mbox_boundaries() {
        let data = b"From 123@xxx Thu Jan 01 00:00:00 2015\r\nSubject: Hello\r\nX-Gmail-Labels: Inbox,Work/Deep\r\n\r\nBody line\r\nFrom not a boundary\r\n\r\nFrom 456@xxx Thu Jan 02 00:00:00 2015\r\nSubject: =?UTF-8?B?SGVsbG8=?=\r\n\r\nBody2\r\n";
        let mut recs = Vec::new();
        {
            let mut sc = MboxScanner::new(|r| recs.push(r));
            let mut input: &[u8] = data;
            let mut reader = BufReader::new(&mut input);
            let mut line = Vec::new();
            loop {
                line.clear();
                if reader.read_until(b'\n', &mut line).unwrap() == 0 {
                    break;
                }
                sc.feed_line(&line);
            }
            sc.finish();
        }
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].subject.as_deref(), Some("Hello"));
        assert_eq!(recs[0].labels, vec!["Inbox", "Work/Deep"]);
        assert_eq!(recs[1].subject.as_deref(), Some("Hello"));
        assert_eq!(recs[0].offset, 0);
        let total: u64 = data.len() as u64;
        assert_eq!(recs[1].offset + recs[1].len, total);
    }
}
