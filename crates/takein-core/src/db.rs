//! SQLite index — the single source of truth, and deliberately disposable:
//! dropping the DB and re-ingesting must always work.

use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;

pub const SCHEMA_VERSION: i64 = 1;

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "cache_size", -64000)?; // 64 MB page cache
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS meta(
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS archives(
            id INTEGER PRIMARY KEY,
            path TEXT NOT NULL UNIQUE,
            kind TEXT NOT NULL,              -- zip | dir
            size INTEGER NOT NULL,
            mtime INTEGER,
            status TEXT NOT NULL DEFAULT 'pending',
            entry_count INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS files(
            id INTEGER PRIMARY KEY,
            archive_id INTEGER NOT NULL REFERENCES archives(id),
            entry_path TEXT NOT NULL,        -- forward-slash normalized
            size INTEGER NOT NULL,
            crc32 INTEGER,
            mtime INTEGER,
            is_dir INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS files_by_path ON files(entry_path);
        CREATE INDEX IF NOT EXISTS files_by_archive ON files(archive_id);

        CREATE TABLE IF NOT EXISTS services(
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            root_path TEXT NOT NULL,         -- e.g. "Takeout/Google Photos"
            display_name TEXT NOT NULL,
            item_count INTEGER NOT NULL DEFAULT 0,
            total_size INTEGER NOT NULL DEFAULT 0,
            date_min INTEGER,
            date_max INTEGER,
            health_json TEXT NOT NULL DEFAULT '[]'
        );

        CREATE TABLE IF NOT EXISTS media(
            id INTEGER PRIMARY KEY,
            file_id INTEGER NOT NULL REFERENCES files(id),
            file_name TEXT NOT NULL,
            taken_at INTEGER,
            taken_src TEXT NOT NULL DEFAULT 'none', -- sidecar|exif|filename|mtime|none
            lat REAL, lon REAL, alt REAL,
            description TEXT,
            favorited INTEGER NOT NULL DEFAULT 0,
            is_edited INTEGER NOT NULL DEFAULT 0,
            original_media_id INTEGER,
            edited_media_id INTEGER,
            sidecar_file_id INTEGER,
            motion_partner_file_id INTEGER,
            is_video INTEGER NOT NULL DEFAULT 0,
            width INTEGER, height INTEGER,
            mime TEXT NOT NULL DEFAULT 'application/octet-stream',
            dup_of_media_id INTEGER          -- album-folder copy of a year-folder item
        );
        CREATE INDEX IF NOT EXISTS media_by_taken ON media(taken_at DESC);
        CREATE INDEX IF NOT EXISTS media_by_file ON media(file_id);

        CREATE TABLE IF NOT EXISTS albums(
            id INTEGER PRIMARY KEY,
            title TEXT NOT NULL,
            folder_path TEXT NOT NULL,
            meta_file_id INTEGER
        );
        CREATE TABLE IF NOT EXISTS album_media(
            album_id INTEGER NOT NULL REFERENCES albums(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            PRIMARY KEY(album_id, media_id)
        );

        CREATE TABLE IF NOT EXISTS mail_sources(
            id INTEGER PRIMARY KEY,
            file_id INTEGER NOT NULL REFERENCES files(id),
            spool_path TEXT,                 -- decompressed copy; NULL = read direct from zip (stored entry)
            direct_base_offset INTEGER,      -- for stored entries: offset of mbox byte 0 inside the zip file
            message_count INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS mail_messages(
            id INTEGER PRIMARY KEY,
            source_id INTEGER NOT NULL REFERENCES mail_sources(id),
            byte_offset INTEGER NOT NULL,
            byte_len INTEGER NOT NULL,
            msg_id TEXT,
            date INTEGER,
            from_addr TEXT,
            to_addr TEXT,
            subject TEXT
        );
        CREATE INDEX IF NOT EXISTS mail_by_date ON mail_messages(date DESC);

        CREATE TABLE IF NOT EXISTS mail_labels(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE
        );
        CREATE TABLE IF NOT EXISTS mail_message_labels(
            message_id INTEGER NOT NULL REFERENCES mail_messages(id),
            label_id INTEGER NOT NULL REFERENCES mail_labels(id),
            PRIMARY KEY(message_id, label_id)
        );
        CREATE INDEX IF NOT EXISTS mml_by_label ON mail_message_labels(label_id);

        CREATE TABLE IF NOT EXISTS contacts(
            id INTEGER PRIMARY KEY,
            file_id INTEGER NOT NULL REFERENCES files(id),
            group_name TEXT NOT NULL DEFAULT '',
            display_name TEXT NOT NULL DEFAULT '',
            emails_json TEXT NOT NULL DEFAULT '[]',
            phones_json TEXT NOT NULL DEFAULT '[]',
            orgs_json TEXT NOT NULL DEFAULT '[]',
            photo_file_id INTEGER,
            photo_b64 TEXT,
            vcard_blob TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS events(
            id INTEGER PRIMARY KEY,
            calendar_name TEXT NOT NULL,
            uid TEXT,
            start INTEGER NOT NULL,
            end INTEGER,
            all_day INTEGER NOT NULL DEFAULT 0,
            summary TEXT NOT NULL DEFAULT '',
            location TEXT,
            description TEXT,
            rrule TEXT,
            is_recurring_instance INTEGER NOT NULL DEFAULT 0,
            ical_blob TEXT
        );
        CREATE INDEX IF NOT EXISTS events_by_start ON events(calendar_name, start);

        CREATE TABLE IF NOT EXISTS keep_notes(
            id INTEGER PRIMARY KEY,
            file_id INTEGER NOT NULL REFERENCES files(id),
            title TEXT NOT NULL DEFAULT '',
            text_content TEXT,
            list_json TEXT,                  -- [{text, checked}]
            color TEXT NOT NULL DEFAULT 'DEFAULT',
            pinned INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            trashed INTEGER NOT NULL DEFAULT 0,
            labels_json TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER,
            edited_at INTEGER,
            attachments_json TEXT NOT NULL DEFAULT '[]', -- [{fileId, mime, name}]
            from_html_fallback INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS keep_by_edited ON keep_notes(edited_at DESC);

        CREATE TABLE IF NOT EXISTS history_items(
            id INTEGER PRIMARY KEY,
            category TEXT NOT NULL,
            ts INTEGER,
            title TEXT NOT NULL,
            url TEXT,
            subtitle TEXT,
            detail_json TEXT,
            file_id INTEGER
        );
        CREATE INDEX IF NOT EXISTS hist_by_cat_ts ON history_items(category, ts DESC);

        -- Location History (Places tab). loc_points can hold millions of
        -- rows; each unique index doubles as the time-range index and dedupes
        -- overlapping exports dropped into one corpus folder.
        CREATE TABLE IF NOT EXISTS loc_points(
            id INTEGER PRIMARY KEY,
            ts INTEGER NOT NULL,
            lat REAL NOT NULL,
            lon REAL NOT NULL,
            accuracy_m INTEGER,
            source TEXT,                 -- GPS|WIFI|CELL|MANUAL|PHONE|…
            altitude INTEGER,
            velocity INTEGER
        );
        CREATE UNIQUE INDEX IF NOT EXISTS loc_points_uni ON loc_points(ts, lat, lon);

        CREATE TABLE IF NOT EXISTS loc_visits(
            id INTEGER PRIMARY KEY,
            ts_start INTEGER NOT NULL,
            ts_end INTEGER NOT NULL,
            lat REAL NOT NULL,
            lon REAL NOT NULL,
            name TEXT,
            address TEXT,
            place_id TEXT,
            confidence REAL,             -- normalized 0..1
            origin TEXT NOT NULL         -- semantic | phone
        );
        CREATE UNIQUE INDEX IF NOT EXISTS loc_visits_uni ON loc_visits(ts_start, ts_end, lat, lon);

        CREATE TABLE IF NOT EXISTS loc_trips(
            id INTEGER PRIMARY KEY,
            ts_start INTEGER NOT NULL,
            ts_end INTEGER NOT NULL,
            activity TEXT NOT NULL,      -- normalized vocabulary (drive|walk|…)
            activity_raw TEXT,
            distance_m INTEGER,
            confidence REAL,
            start_lat REAL NOT NULL, start_lon REAL NOT NULL,
            end_lat REAL NOT NULL, end_lon REAL NOT NULL,
            path_json TEXT NOT NULL,     -- [[lat,lon],…] capped waypoints
            origin TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS loc_trips_uni ON loc_trips(ts_start, ts_end, start_lat, start_lon);

        -- Multi-resolution web-mercator bins so the heatmap is a bbox lookup,
        -- not a million-row scan. z = log2(cells per world side).
        CREATE TABLE IF NOT EXISTS loc_heat(
            z INTEGER NOT NULL,
            cx INTEGER NOT NULL,
            cy INTEGER NOT NULL,
            cnt INTEGER NOT NULL,
            lat REAL NOT NULL,           -- cell center
            lon REAL NOT NULL,
            PRIMARY KEY(z, cx, cy)
        ) WITHOUT ROWID;

        -- Per-day rollup (local-time days) for the timeline browser.
        CREATE TABLE IF NOT EXISTS loc_days(
            day TEXT PRIMARY KEY,        -- YYYY-MM-DD
            point_count INTEGER NOT NULL DEFAULT 0,
            visit_count INTEGER NOT NULL DEFAULT 0,
            trip_count INTEGER NOT NULL DEFAULT 0,
            distance_m INTEGER NOT NULL DEFAULT 0
        ) WITHOUT ROWID;

        CREATE TABLE IF NOT EXISTS export_runs(
            id INTEGER PRIMARY KEY,
            started_at INTEGER NOT NULL,
            finished_at INTEGER,
            dest TEXT NOT NULL,
            report_json TEXT
        );
        "#,
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION.to_string()],
    )?;
    Ok(())
}

pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT value FROM meta WHERE key = ?1")?;
    let mut rows = stmt.query([key])?;
    Ok(rows.next()?.map(|r| r.get(0)).transpose()?)
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
        [key, value],
    )?;
    Ok(())
}
