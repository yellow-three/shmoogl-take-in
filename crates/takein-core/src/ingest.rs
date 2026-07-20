//! Ingest: discover archives → stream-index every entry → detect services →
//! run per-service parsers → compute dashboard stats. One pass, bounded memory,
//! never extracts or mutates the source archives.

use crate::db;
use crate::detect;
use crate::progress::Reporter;
use crate::source::{self, ArchiveKind, Source, SourcePool};
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthNote {
    pub level: String, // good | info | warn
    pub text: String,
}

pub fn note(level: &str, text: impl Into<String>) -> HealthNote {
    HealthNote {
        level: level.into(),
        text: text.into(),
    }
}

pub struct IngestConfig {
    pub db_path: PathBuf,
    pub source_dir: PathBuf,
    pub cache_dir: PathBuf,
}

pub fn run_ingest(cfg: &IngestConfig, rep: &Reporter) -> Result<()> {
    // Fresh index every time — the index is disposable by design. On Windows
    // the delete fails while another connection (a viewer request) still holds
    // the file open; in that case wipe the tables in place instead of silently
    // ingesting into stale data.
    let _ = std::fs::remove_file(&cfg.db_path);
    let _ = std::fs::remove_file(cfg.db_path.with_extension("db-wal"));
    let _ = std::fs::remove_file(cfg.db_path.with_extension("db-shm"));
    std::fs::create_dir_all(&cfg.cache_dir).ok();

    let mut conn = db::open(&cfg.db_path)?;
    let leftover: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'archives'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if leftover > 0 {
        conn.execute_batch(
            "DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS archives; DROP TABLE IF EXISTS files;
             DROP TABLE IF EXISTS services; DROP TABLE IF EXISTS media; DROP TABLE IF EXISTS albums;
             DROP TABLE IF EXISTS album_media; DROP TABLE IF EXISTS mail_sources;
             DROP TABLE IF EXISTS mail_messages; DROP TABLE IF EXISTS mail_labels;
             DROP TABLE IF EXISTS mail_message_labels; DROP TABLE IF EXISTS contacts;
             DROP TABLE IF EXISTS events; DROP TABLE IF EXISTS keep_notes;
             DROP TABLE IF EXISTS history_items; DROP TABLE IF EXISTS export_runs;
             DROP TABLE IF EXISTS loc_points; DROP TABLE IF EXISTS loc_visits;
             DROP TABLE IF EXISTS loc_trips; DROP TABLE IF EXISTS loc_heat;
             DROP TABLE IF EXISTS loc_days;",
        )?;
    }
    db::init_schema(&conn)?;
    db::meta_set(&conn, "corpus_dir", &cfg.source_dir.to_string_lossy())?;
    db::meta_set(&conn, "cache_dir", &cfg.cache_dir.to_string_lossy())?;

    rep.send("scan", "", 0, 0, "Looking for archives…");
    let discovered = source::discover(&cfg.source_dir)?;
    if discovered.is_empty() {
        anyhow::bail!(
            "No Takeout archives found in {} — expected takeout-*.zip files or an extracted Takeout folder.",
            cfg.source_dir.display()
        );
    }

    let mut corpus_warnings: Vec<String> = Vec::new();
    if let Some(n) = source::unsupported_archive_note(&cfg.source_dir) {
        corpus_warnings.push(n);
    }
    check_missing_parts(&discovered, &mut corpus_warnings);

    let pool = SourcePool::new();

    // ---- Stage 1: scan every archive's entry table into `files`.
    let total_archives = discovered.len() as u64;
    for (i, d) in discovered.iter().enumerate() {
        let label = d
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| d.path.display().to_string());
        rep.send("scan", &label, i as u64, total_archives, &format!("Reading {label}"));

        conn.execute(
            "INSERT INTO archives(path, kind, size, mtime, status) VALUES (?1, ?2, ?3, ?4, 'scanning')",
            params![
                d.path.to_string_lossy(),
                d.kind.as_str(),
                d.size as i64,
                d.mtime
            ],
        )?;
        let archive_id = conn.last_insert_rowid();

        let mut src = match Source::open(&d.path, d.kind) {
            Ok(s) => s,
            Err(e) => {
                conn.execute(
                    "UPDATE archives SET status = ?2 WHERE id = ?1",
                    params![archive_id, format!("error: {e:#}")],
                )?;
                corpus_warnings.push(format!("{label}: could not be read ({e:#})"));
                continue;
            }
        };
        let entries = src
            .entries()
            .with_context(|| format!("listing entries of {label}"))?;
        let n = entries.len();

        let tx = conn.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO files(archive_id, entry_path, size, crc32, mtime, is_dir)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (j, e) in entries.iter().enumerate() {
                ins.execute(params![
                    archive_id,
                    e.path,
                    e.size as i64,
                    e.crc32.map(|c| c as i64),
                    e.mtime,
                    e.is_dir as i64
                ])?;
                if j % 2000 == 0 {
                    rep.send(
                        "scan",
                        &label,
                        i as u64,
                        total_archives,
                        &format!("{label}: {j}/{n} entries"),
                    );
                }
            }
        }
        tx.commit()?;

        conn.execute(
            "UPDATE archives SET status = 'scanned', entry_count = ?2 WHERE id = ?1",
            params![archive_id, n as i64],
        )?;
        pool.register(archive_id, d.path.clone(), d.kind);
        rep.send(
            "scan",
            &label,
            (i + 1) as u64,
            total_archives,
            &format!("{label}: {n} entries indexed"),
        );
    }

    // ---- Stage 2: structural service detection.
    rep.send("detect", "", 0, 0, "Detecting services…");
    let detected = detect::detect_services(&conn, &pool)?;
    for d in &detected {
        conn.execute(
            "INSERT INTO services(kind, root_path, display_name) VALUES (?1, ?2, ?3)",
            params![d.kind, d.root_path, d.display_name],
        )?;
    }
    let names: Vec<String> = detected
        .iter()
        .map(|d| format!("{} ({})", d.display_name, d.kind))
        .collect();
    rep.send("detect", "", 0, 0, &format!("Found: {}", names.join(", ")));

    // ---- Stage 3: per-service parsers. A parser failure downgrades to a
    // health warning instead of killing the whole ingest.
    run_parser(&mut conn, &pool, rep, "photos", crate::parsers::photos::parse);
    run_parser(&mut conn, &pool, rep, "mail", crate::parsers::mail::parse);
    run_parser(&mut conn, &pool, rep, "contacts", crate::parsers::contacts::parse);
    run_parser(&mut conn, &pool, rep, "calendar", crate::parsers::calendar::parse);
    run_parser(&mut conn, &pool, rep, "keep", crate::parsers::keep::parse);
    run_parser(&mut conn, &pool, rep, "my_activity", crate::parsers::histories::parse_my_activity);
    run_parser(&mut conn, &pool, rep, "chrome", crate::parsers::histories::parse_chrome);
    run_parser(&mut conn, &pool, rep, "youtube", crate::parsers::histories::parse_youtube);
    run_parser(&mut conn, &pool, rep, "chat", crate::parsers::histories::parse_chat);
    run_parser(&mut conn, &pool, rep, "voice", crate::parsers::histories::parse_voice);
    run_parser(&mut conn, &pool, rep, "tasks", crate::parsers::histories::parse_tasks);
    run_parser(&mut conn, &pool, rep, "purchases", crate::parsers::histories::parse_purchases);
    run_parser(&mut conn, &pool, rep, "location", crate::parsers::location::parse);
    run_parser(&mut conn, &pool, rep, "drive", crate::parsers::inventory::parse);
    run_parser(&mut conn, &pool, rep, "other", crate::parsers::inventory::parse);

    // ---- Stage 4: corpus card + finish.
    write_corpus_card(&conn, &corpus_warnings)?;
    db::meta_set(&conn, "ingest_complete", "1")?;
    db::meta_set(
        &conn,
        "corpus_warnings",
        &serde_json::to_string(&corpus_warnings)?,
    )?;
    rep.send("finish", "", 1, 1, "Done");
    Ok(())
}

/// Info about a service passed to its parser.
pub struct ServiceCtx {
    pub service_id: i64,
    pub root_path: String,
    pub display_name: String,
}

type ParserFn = fn(&mut Connection, &SourcePool, &Reporter, &ServiceCtx) -> Result<()>;

fn run_parser(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    kind: &str,
    f: ParserFn,
) {
    let services: Vec<ServiceCtx> = {
        let mut stmt = conn
            .prepare("SELECT id, root_path, display_name FROM services WHERE kind = ?1")
            .expect("prepare services query");
        let rows = stmt
            .query_map([kind], |r| {
                Ok(ServiceCtx {
                    service_id: r.get(0)?,
                    root_path: r.get(1)?,
                    display_name: r.get(2)?,
                })
            })
            .expect("query services");
        rows.filter_map(|r| r.ok()).collect()
    };
    for svc in services {
        if let Err(e) = f(conn, pool, rep, &svc) {
            tracing::error!("parser {kind} failed for {}: {e:#}", svc.root_path);
            let _ = add_health(
                conn,
                svc.service_id,
                note("warn", format!("Couldn't fully read this data: {e:#}")),
            );
        }
    }
}

/// Update a service's stats. Any of the Option fields can be None to skip.
pub fn set_service_stats(
    conn: &Connection,
    service_id: i64,
    item_count: i64,
    total_size: i64,
    date_min: Option<i64>,
    date_max: Option<i64>,
) -> Result<()> {
    conn.execute(
        "UPDATE services SET item_count = ?2, total_size = ?3, date_min = ?4, date_max = ?5 WHERE id = ?1",
        params![service_id, item_count, total_size, date_min, date_max],
    )?;
    Ok(())
}

pub fn add_health(conn: &Connection, service_id: i64, n: HealthNote) -> Result<()> {
    let current: String = conn.query_row(
        "SELECT health_json FROM services WHERE id = ?1",
        [service_id],
        |r| r.get(0),
    )?;
    let mut notes: Vec<HealthNote> =
        serde_json::from_str(&current).unwrap_or_default();
    notes.push(n);
    conn.execute(
        "UPDATE services SET health_json = ?2 WHERE id = ?1",
        params![service_id, serde_json::to_string(&notes)?],
    )?;
    Ok(())
}

/// Sum of sizes of all files under a service root.
pub fn size_of_root(conn: &Connection, root: &str) -> Result<i64> {
    let like = format!("{}/%", root.replace('%', "\\%").replace('_', "\\_"));
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(size), 0) FROM files WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        [like],
        |r| r.get(0),
    )?)
}

fn check_missing_parts(archives: &[source::DiscoveredArchive], warnings: &mut Vec<String>) {
    use regex::Regex;
    let re = Regex::new(r"takeout-(\d{8}T\d{6}Z)-(\d{3})\.zip$").unwrap();
    let mut groups: std::collections::HashMap<String, Vec<u32>> = Default::default();
    for a in archives {
        if a.kind != ArchiveKind::Zip {
            continue;
        }
        let name = a.path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(c) = re.captures(&name) {
            groups
                .entry(c[1].to_string())
                .or_default()
                .push(c[2].parse().unwrap_or(0));
        }
    }
    for (stamp, mut parts) in groups {
        parts.sort_unstable();
        let &max = parts.last().unwrap_or(&0);
        let missing: Vec<String> = (1..=max)
            .filter(|n| !parts.contains(n))
            .map(|n| format!("{n:03}"))
            .collect();
        if !missing.is_empty() {
            warnings.push(format!(
                "Export {stamp} looks incomplete — missing part(s) {}. Files in those parts won't appear.",
                missing.join(", ")
            ));
        }
    }
}

fn write_corpus_card(conn: &Connection, warnings: &[String]) -> Result<()> {
    let (count, size): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM archives",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let entries: i64 = conn.query_row(
        "SELECT COALESCE(SUM(entry_count), 0) FROM archives",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO services(kind, root_path, display_name, item_count, total_size) VALUES ('archives', '', 'Archives', ?1, ?2)",
        params![count, size],
    )?;
    let id = conn.last_insert_rowid();
    if warnings.is_empty() {
        add_health(
            conn,
            id,
            note("good", format!("{entries} entries across {count} archive(s) — all parts present")),
        )?;
    } else {
        for w in warnings {
            add_health(conn, id, note("warn", w.clone()))?;
        }
    }
    add_health(
        conn,
        id,
        note("info", "Read in place — nothing was extracted or modified"),
    )?;
    Ok(())
}

/// Re-open the source pool from an existing index (app restart).
pub fn pool_from_db(conn: &Connection) -> Result<SourcePool> {
    let pool = SourcePool::new();
    let mut stmt = conn.prepare("SELECT id, path, kind FROM archives")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (id, path, kind) = row?;
        let kind = if kind == "zip" {
            ArchiveKind::Zip
        } else {
            ArchiveKind::Dir
        };
        pool.register(id, Path::new(&path).to_path_buf(), kind);
    }
    Ok(pool)
}
