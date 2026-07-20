//! takein-cli — headless harness for exercising the engine against real
//! Takeout exports. Used by the build/test loop; the GUI shares all of this
//! code through takein-core.

use anyhow::{bail, Result};
use std::path::PathBuf;
use takein_core::rusqlite;
use takein_core::{db, export, ingest, query, Reporter};

fn main() {
    tracing_subscriber::fmt().init();
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!(
        r#"takein-cli — Shmoogl Take-In headless harness

USAGE:
  takein-cli ingest <source-dir> --db <index.db> [--cache <dir>]
  takein-cli stats --db <index.db>
  takein-cli photos-verify --db <index.db> [-n <count>]
  takein-cli mail-verify --db <index.db> [-n <count>]
  takein-cli location-verify --db <index.db> [-n <count>]
  takein-cli thumb --db <index.db> --id <media-id> --out <file.jpg>
  takein-cli export <dest-dir> --db <index.db> [--only photos,mail,contacts,calendar,keep,histories]
             [--eml] [--no-prefer-edited] [--exiftool <path>]
  takein-cli sample <table> --db <index.db> [-n <count>]
"#
    );
    std::process::exit(2);
}

struct Args {
    positional: Vec<String>,
    flags: std::collections::HashMap<String, String>,
    switches: std::collections::HashSet<String>,
}

fn parse_args() -> Args {
    let mut positional = Vec::new();
    let mut flags = std::collections::HashMap::new();
    let mut switches = std::collections::HashSet::new();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if let Some(name) = a.strip_prefix("--") {
            if matches!(name, "eml" | "no-prefer-edited") {
                switches.insert(name.to_string());
                i += 1;
            } else if i + 1 < argv.len() {
                flags.insert(name.to_string(), argv[i + 1].clone());
                i += 2;
            } else {
                switches.insert(name.to_string());
                i += 1;
            }
        } else if a == "-n" {
            if i + 1 < argv.len() {
                flags.insert("n".to_string(), argv[i + 1].clone());
                i += 2;
            } else {
                i += 1;
            }
        } else {
            positional.push(a.clone());
            i += 1;
        }
    }
    Args {
        positional,
        flags,
        switches,
    }
}

fn progress_reporter() -> (Reporter, std::thread::JoinHandle<()>) {
    let (tx, rx) = crossbeam_channel::unbounded::<takein_core::Progress>();
    let handle = std::thread::spawn(move || {
        let mut last = std::time::Instant::now();
        for p in rx {
            if last.elapsed().as_millis() > 300 || (p.total > 0 && p.done == p.total) {
                eprintln!(
                    "[{}] {} {}/{} {}",
                    p.stage, p.archive, p.done, p.total, p.note
                );
                last = std::time::Instant::now();
            }
        }
    });
    (Reporter::new(tx), handle)
}

fn run() -> Result<()> {
    let args = parse_args();
    let cmd = args.positional.first().cloned().unwrap_or_default();
    let db_path = args
        .flags
        .get("db")
        .cloned()
        .unwrap_or_else(|| "takein-index.db".to_string());

    match cmd.as_str() {
        "ingest" => {
            let Some(src) = args.positional.get(1) else { usage() };
            let cache = args
                .flags
                .get("cache")
                .cloned()
                .unwrap_or_else(|| format!("{db_path}.cache"));
            let cfg = ingest::IngestConfig {
                db_path: PathBuf::from(&db_path),
                source_dir: PathBuf::from(src),
                cache_dir: PathBuf::from(&cache),
            };
            let (rep, handle) = progress_reporter();
            let t0 = std::time::Instant::now();
            ingest::run_ingest(&cfg, &rep)?;
            drop(rep);
            let _ = handle.join();
            println!("ingest complete in {:.1?}", t0.elapsed());
            print_stats(&db_path)?;
        }
        "stats" => print_stats(&db_path)?,
        "photos-verify" => photos_verify(&db_path, n_of(&args, 20))?,
        "mail-verify" => mail_verify(&db_path, n_of(&args, 5))?,
        "location-verify" => location_verify(&db_path, n_of(&args, 8))?,
        "thumb" => {
            let conn = db::open(PathBuf::from(&db_path).as_path())?;
            let pool = ingest::pool_from_db(&conn)?;
            let id: i64 = args
                .flags
                .get("id")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            let out = args
                .flags
                .get("out")
                .cloned()
                .unwrap_or_else(|| "thumb.jpg".into());
            let cache: String = db::meta_get(&conn, "cache_dir")?.unwrap_or_else(|| ".".into());
            let t = takein_core::thumbs::Thumbnailer::new(PathBuf::from(cache).as_path());
            let bytes = t.thumb_for_media(&conn, &pool, id, 256)?;
            std::fs::write(&out, &bytes)?;
            println!("thumb for media {id} -> {out} ({} bytes)", bytes.len());
        }
        "export" => {
            let Some(dest) = args.positional.get(1) else { usage() };
            let conn = db::open(PathBuf::from(&db_path).as_path())?;
            let pool = ingest::pool_from_db(&conn)?;
            let only = args
                .flags
                .get("only")
                .map(|s| s.split(',').map(|x| x.to_string()).collect::<Vec<_>>());
            let has = |k: &str| only.as_ref().map(|o| o.iter().any(|x| x == k)).unwrap_or(true);
            let cfg = export::ExportConfig {
                dest: dest.clone(),
                photos: has("photos"),
                photos_prefer_edited: !args.switches.contains("no-prefer-edited"),
                photos_keep_originals: true,
                mail: has("mail"),
                mail_format: if args.switches.contains("eml") {
                    export::MailFormat::Eml
                } else {
                    export::MailFormat::Mbox
                },
                contacts: has("contacts"),
                calendar: has("calendar"),
                keep: has("keep"),
                histories: has("histories"),
            };
            let exiftool = args.flags.get("exiftool").map(PathBuf::from);
            let (rep, handle) = progress_reporter();
            let t0 = std::time::Instant::now();
            let report = export::run_export(&conn, &pool, &rep, &cfg, exiftool)?;
            drop(rep);
            let _ = handle.join();
            println!("export complete in {:.1?}", t0.elapsed());
            for s in &report.sections {
                println!("  {}: {} written, {} skipped", s.name, s.written, s.skipped);
                for n in &s.notes {
                    println!("    - {n}");
                }
            }
        }
        "sample" => {
            let Some(table) = args.positional.get(1) else { usage() };
            sample_table(&db_path, table, n_of(&args, 10))?;
        }
        "attachment" => {
            let conn = db::open(PathBuf::from(&db_path).as_path())?;
            let pool = ingest::pool_from_db(&conn)?;
            // Find the message by subject substring or explicit --id.
            let id: i64 = match args.flags.get("id") {
                Some(s) => s.parse()?,
                None => {
                    let subj = args.flags.get("subject").cloned().unwrap_or_default();
                    conn.query_row(
                        "SELECT id FROM mail_messages WHERE subject LIKE '%' || ?1 || '%' LIMIT 1",
                        [&subj],
                        |r| r.get(0),
                    )?
                }
            };
            let index: usize = args.flags.get("i").and_then(|s| s.parse().ok()).unwrap_or(0);
            let (name, mime, bytes) = query::mail_attachment(&conn, &pool, id, index)?;
            let out = args
                .flags
                .get("out")
                .cloned()
                .unwrap_or_else(|| takein_core::util::safe_filename(&name));
            std::fs::write(&out, &bytes)?;
            println!("message #{id} attachment {index}: {name} ({mime}, {} bytes) -> {out}", bytes.len());
        }
        _ => usage(),
    }
    Ok(())
}

fn n_of(args: &Args, default: usize) -> usize {
    args.flags
        .get("n")
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn print_stats(db_path: &str) -> Result<()> {
    let conn = db::open(PathBuf::from(db_path).as_path())?;
    println!("== services ==");
    for s in query::services(&conn)? {
        println!(
            "  [{}] {} — {} items, {:.1} MB, {}..{}",
            s.kind,
            s.display_name,
            s.item_count,
            s.total_size as f64 / 1_048_576.0,
            s.date_min
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "—".into()),
            s.date_max
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "—".into()),
        );
        if let Some(arr) = s.health.as_array() {
            for h in arr {
                println!(
                    "      {} {}",
                    h.get("level").and_then(|l| l.as_str()).unwrap_or("info"),
                    h.get("text").and_then(|t| t.as_str()).unwrap_or("")
                );
            }
        }
    }
    println!("== tables ==");
    for t in [
        "archives",
        "files",
        "media",
        "albums",
        "album_media",
        "mail_messages",
        "mail_labels",
        "contacts",
        "events",
        "keep_notes",
        "history_items",
        "loc_points",
        "loc_visits",
        "loc_trips",
        "loc_heat",
        "loc_days",
    ] {
        let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?;
        println!("  {t}: {n}");
    }
    Ok(())
}

fn location_verify(db_path: &str, n: usize) -> Result<()> {
    let conn = db::open(PathBuf::from(db_path).as_path())?;
    let s = query::loc_summary(&conn)?;
    let fmt_day = |t: Option<i64>| {
        t.and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "—".into())
    };
    println!(
        "== summary ==\n  points={} visits={} trips={} range={}..{} months-with-data={} center={:.4},{:.4}",
        s.point_count,
        s.visit_count,
        s.trip_count,
        fmt_day(s.date_min),
        fmt_day(s.date_max),
        s.months.len(),
        s.center_lat,
        s.center_lon,
    );
    println!("== activity breakdown ==");
    {
        let mut stmt = conn.prepare(
            "SELECT activity, COUNT(*), COALESCE(SUM(distance_m), 0) / 1000 FROM loc_trips
             GROUP BY activity ORDER BY COUNT(*) DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (act, cnt, km) = row?;
            println!("  {act}: {cnt} trips, {km} km");
        }
    }
    println!("== top places ==");
    for p in query::loc_places(&conn, "", n as i64)? {
        println!(
            "  {} — {} visits, {:.1} h total{}",
            p.name,
            p.visit_count,
            p.total_secs as f64 / 3600.0,
            p.address.map(|a| format!(" ({a})")).unwrap_or_default()
        );
    }
    println!("== heat tiers ==");
    {
        let mut stmt = conn.prepare(
            "SELECT z, COUNT(*), SUM(cnt) FROM loc_heat GROUP BY z ORDER BY z",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (z, cells, total) = row?;
            println!("  z={z}: {cells} cells, {total} points binned");
        }
    }
    // A busy-day spot check: fetch the densest day end-to-end like the UI would.
    let busiest: Option<String> = conn
        .query_row(
            "SELECT day FROM loc_days ORDER BY point_count + visit_count * 100 DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok();
    if let Some(day) = busiest {
        let t0 = std::time::Instant::now();
        let d = query::loc_day(&conn, &day)?;
        println!(
            "== busiest day {day} ==\n  visits={} trips={} track-points={} ({:?})",
            d.visits.len(),
            d.trips.len(),
            d.track.len(),
            t0.elapsed()
        );
        for v in d.visits.iter().take(n) {
            println!(
                "  {} → {}  {}",
                chrono::DateTime::from_timestamp(v.ts_start, 0)
                    .map(|d| d.format("%H:%M").to_string())
                    .unwrap_or_default(),
                chrono::DateTime::from_timestamp(v.ts_end, 0)
                    .map(|d| d.format("%H:%M").to_string())
                    .unwrap_or_default(),
                v.name.clone().unwrap_or_else(|| "(unnamed)".into())
            );
        }
    }
    Ok(())
}

fn photos_verify(db_path: &str, n: usize) -> Result<()> {
    let conn = db::open(PathBuf::from(db_path).as_path())?;
    println!("== provenance breakdown ==");
    {
        let mut stmt = conn.prepare(
            "SELECT taken_src, COUNT(*) FROM media GROUP BY taken_src ORDER BY COUNT(*) DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (src, count) = row?;
            println!("  {src}: {count}");
        }
    }
    println!("== {n} random items ==");
    let mut stmt = conn.prepare(&format!(
        "SELECT m.id, m.file_name, m.taken_at, m.taken_src, m.lat, m.lon,
                (m.sidecar_file_id IS NOT NULL), f.entry_path
         FROM media m JOIN files f ON f.id = m.file_id ORDER BY RANDOM() LIMIT {n}"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, Option<f64>>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, String>(7)?,
        ))
    })?;
    for row in rows {
        let (id, name, taken, src, lat, lon, has_sidecar, path) = row?;
        println!(
            "  #{id} {name} taken={} src={src} gps={} sidecar={} @ {path}",
            taken
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "NONE".into()),
            match (lat, lon) {
                (Some(a), Some(b)) => format!("{a:.4},{b:.4}"),
                _ => "—".into(),
            },
            if has_sidecar != 0 { "yes" } else { "no" },
        );
    }
    Ok(())
}

fn mail_verify(db_path: &str, n: usize) -> Result<()> {
    let conn = db::open(PathBuf::from(db_path).as_path())?;
    let pool = ingest::pool_from_db(&conn)?;
    println!("== labels ==");
    for l in query::mail_labels(&conn)? {
        println!("  {} — {}", l.name, l.count);
    }
    println!("== {n} random messages, full read ==");
    let ids: Vec<i64> = {
        let mut stmt =
            conn.prepare(&format!("SELECT id FROM mail_messages ORDER BY RANDOM() LIMIT {n}"))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        let t0 = std::time::Instant::now();
        let full = query::mail_message(&conn, &pool, id)?;
        println!(
            "  #{id} [{}] from={} subj={:.60} labels={:?} html={} text={} atts={} ({:?})",
            full.date
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "—".into()),
            full.from_addr.chars().take(40).collect::<String>(),
            full.subject,
            full.labels,
            full.body_html.is_some(),
            full.body_text.is_some(),
            full.attachments.len(),
            t0.elapsed()
        );
    }
    Ok(())
}

fn sample_table(db_path: &str, table: &str, n: usize) -> Result<()> {
    let allowed = [
        "archives",
        "files",
        "services",
        "media",
        "albums",
        "mail_messages",
        "mail_labels",
        "contacts",
        "events",
        "keep_notes",
        "history_items",
        "loc_points",
        "loc_visits",
        "loc_trips",
        "loc_heat",
        "loc_days",
    ];
    if !allowed.contains(&table) {
        bail!("unknown table {table}");
    }
    let conn = db::open(PathBuf::from(db_path).as_path())?;
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} LIMIT {n}"))?;
    let ncols = stmt.column_count();
    let names: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let mut parts = Vec::new();
        for i in 0..ncols {
            let v: rusqlite::types::Value = row.get(i)?;
            let s = match v {
                rusqlite::types::Value::Null => "∅".into(),
                rusqlite::types::Value::Integer(x) => x.to_string(),
                rusqlite::types::Value::Real(x) => format!("{x:.4}"),
                rusqlite::types::Value::Text(t) => {
                    let t: String = t.chars().take(60).collect();
                    format!("'{t}'")
                }
                rusqlite::types::Value::Blob(b) => format!("<{} bytes>", b.len()),
            };
            parts.push(format!("{}={}", names[i], s));
        }
        println!("  {}", parts.join(" "));
    }
    Ok(())
}
