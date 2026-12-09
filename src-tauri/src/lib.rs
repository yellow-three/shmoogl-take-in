//! Shmoogl Take-In — Tauri shell around takein-core.
//! Commands are thin: open a WAL connection, call the query layer, serialize.
//! Media bytes stream through the custom `takein` protocol
//! (http://takein.localhost/… inside the webview on Windows).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use takein_core::rusqlite::Connection;
use takein_core::source::SourcePool;
use takein_core::{db, export, ingest, query, thumbs};
use tauri::{Emitter, Manager, State};

struct AppPaths {
    db_path: PathBuf,
    cache_dir: PathBuf,
}

struct AppState {
    paths: AppPaths,
    pool: Mutex<Option<Arc<SourcePool>>>,
    thumbnailer: Arc<thumbs::Thumbnailer>,
    ingesting: Arc<AtomicBool>,
    exporting: Arc<AtomicBool>,
}

impl AppState {
    fn conn(&self) -> Result<Connection, String> {
        db::open(&self.paths.db_path).map_err(err_str)
    }

    /// Source pool, rebuilt from the index on first use after launch.
    /// Never built (or cached) mid-ingest — archive ids are being rewritten.
    fn pool(&self) -> Result<Arc<SourcePool>, String> {
        if self.ingesting.load(Ordering::SeqCst) {
            return Err("The index is being rebuilt — try again in a moment".into());
        }
        let mut guard = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(p) = guard.as_ref() {
            return Ok(p.clone());
        }
        let conn = self.conn()?;
        let pool = Arc::new(ingest::pool_from_db(&conn).map_err(err_str)?);
        *guard = Some(pool.clone());
        Ok(pool.clone())
    }
}

fn err_str<E: std::fmt::Display>(e: E) -> String {
    format!("{e}")
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveInfo {
    id: i64,
    path: String,
    size: i64,
    status: String,
    entry_count: i64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CorpusInfo {
    source_dir: String,
    archives: Vec<ArchiveInfo>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStateDto {
    phase: String,
    corpus: Option<CorpusInfo>,
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> Result<AppStateDto, String> {
    if state.ingesting.load(Ordering::SeqCst) {
        return Ok(AppStateDto {
            phase: "ingesting".into(),
            corpus: None,
        });
    }
    if !state.paths.db_path.exists() {
        return Ok(AppStateDto {
            phase: "empty".into(),
            corpus: None,
        });
    }
    let conn = state.conn()?;
    let complete = db::meta_get(&conn, "ingest_complete")
        .map_err(err_str)?
        .as_deref()
        == Some("1");
    if !complete {
        return Ok(AppStateDto {
            phase: "empty".into(),
            corpus: None,
        });
    }
    let source_dir = db::meta_get(&conn, "corpus_dir")
        .map_err(err_str)?
        .unwrap_or_default();
    let mut stmt = conn
        .prepare("SELECT id, path, size, status, entry_count FROM archives ORDER BY path")
        .map_err(err_str)?;
    let archives: Vec<ArchiveInfo> = stmt
        .query_map([], |r| {
            Ok(ArchiveInfo {
                id: r.get(0)?,
                path: r.get(1)?,
                size: r.get(2)?,
                status: r.get(3)?,
                entry_count: r.get(4)?,
            })
        })
        .map_err(err_str)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(AppStateDto {
        phase: "ready".into(),
        corpus: Some(CorpusInfo {
            source_dir,
            archives,
        }),
    })
}

#[tauri::command]
fn start_ingest(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<(), String> {
    if state.ingesting.swap(true, Ordering::SeqCst) {
        return Err("An ingest is already running".into());
    }
    // Invalidate the pool: the index is about to be rebuilt.
    *state.pool.lock().unwrap_or_else(|p| p.into_inner()) = None;

    let cfg = ingest::IngestConfig {
        db_path: state.paths.db_path.clone(),
        source_dir: PathBuf::from(dir),
        cache_dir: state.paths.cache_dir.clone(),
    };
    let ingesting = state.ingesting.clone();
    std::thread::spawn(move || {
        let (tx, rx) = crossbeam_channel::unbounded::<takein_core::Progress>();
        let rep = takein_core::Reporter::new(tx);
        let app2 = app.clone();
        let forwarder = std::thread::spawn(move || {
            let mut last = std::time::Instant::now();
            for p in rx {
                // Throttle UI events to ~30/s, but always deliver notes.
                if last.elapsed().as_millis() > 33 || !p.note.is_empty() {
                    let _ = app2.emit("ingest-progress", &p);
                    last = std::time::Instant::now();
                }
            }
        });
        let result = ingest::run_ingest(&cfg, &rep);
        drop(rep);
        let _ = forwarder.join();
        // Invalidate any pool snapshot taken from the mid-rebuild DB before
        // viewers are told to reload.
        {
            let state = app.state::<AppState>();
            *state
                .pool
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        }
        ingesting.store(false, Ordering::SeqCst);
        match result {
            Ok(()) => {
                let _ = app.emit("ingest-done", ());
            }
            Err(e) => {
                let _ = app.emit("ingest-error", format!("{e:#}"));
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn rescan(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.conn()?;
    let dir = db::meta_get(&conn, "corpus_dir")
        .map_err(err_str)?
        .ok_or("No previous folder to re-scan")?;
    drop(conn);
    start_ingest(app, state, dir)
}

#[tauri::command]
fn get_services(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.conn()?;
    let services = query::services(&conn).map_err(err_str)?;
    serde_json::to_value(services).map_err(err_str)
}

#[tauri::command]
fn photos_summary(state: State<'_, AppState>) -> Result<query::PhotosSummary, String> {
    query::photos_summary(&state.conn()?).map_err(err_str)
}

#[tauri::command]
fn photos_page(
    state: State<'_, AppState>,
    offset: i64,
    limit: i64,
) -> Result<Vec<query::MediaItem>, String> {
    query::photos_page(&state.conn()?, offset, limit.min(1000)).map_err(err_str)
}

#[tauri::command]
fn photo_detail(state: State<'_, AppState>, id: i64) -> Result<query::MediaDetail, String> {
    query::photo_detail(&state.conn()?, id).map_err(err_str)
}

#[tauri::command]
fn mail_labels(state: State<'_, AppState>) -> Result<Vec<query::LabelInfo>, String> {
    query::mail_labels(&state.conn()?).map_err(err_str)
}

#[tauri::command]
fn mail_list(
    state: State<'_, AppState>,
    label_id: Option<i64>,
    offset: i64,
    limit: i64,
) -> Result<query::MailPage, String> {
    query::mail_list(&state.conn()?, label_id, offset, limit.min(1000)).map_err(err_str)
}

#[tauri::command]
fn mail_message(state: State<'_, AppState>, id: i64) -> Result<query::MailFull, String> {
    let pool = state.pool()?;
    query::mail_message(&state.conn()?, &pool, id).map_err(err_str)
}

#[tauri::command]
fn contacts_list(
    state: State<'_, AppState>,
    search: String,
) -> Result<Vec<query::ContactRow>, String> {
    query::contacts_list(&state.conn()?, &search).map_err(err_str)
}

#[tauri::command]
fn calendars_list(state: State<'_, AppState>) -> Result<Vec<query::CalendarInfo>, String> {
    query::calendars_list(&state.conn()?).map_err(err_str)
}

#[tauri::command]
fn events_page(
    state: State<'_, AppState>,
    calendar_name: Option<String>,
    offset: i64,
    limit: i64,
) -> Result<query::EventsPage, String> {
    query::events_page(
        &state.conn()?,
        calendar_name.as_deref(),
        offset,
        limit.min(1000),
    )
    .map_err(err_str)
}

#[tauri::command]
fn keep_notes(
    state: State<'_, AppState>,
    label: Option<String>,
    include_archived: bool,
) -> Result<Vec<query::KeepNote>, String> {
    query::keep_notes(&state.conn()?, label.as_deref(), include_archived).map_err(err_str)
}

#[tauri::command]
fn history_categories(
    state: State<'_, AppState>,
) -> Result<Vec<query::HistoryCategory>, String> {
    query::history_categories(&state.conn()?).map_err(err_str)
}

#[tauri::command]
fn history_page(
    state: State<'_, AppState>,
    category: String,
    offset: i64,
    limit: i64,
    search: String,
) -> Result<query::HistoryPage, String> {
    query::history_page(&state.conn()?, &category, offset, limit.min(1000), &search)
        .map_err(err_str)
}

#[tauri::command]
fn export_start(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    config: export::ExportConfig,
) -> Result<(), String> {
    if state.exporting.swap(true, Ordering::SeqCst) {
        return Err("An export is already running".into());
    }
    let db_path = state.paths.db_path.clone();
    let pool = state.pool()?;
    let exporting = state.exporting.clone();
    let exiftool = find_exiftool(&app);
    std::thread::spawn(move || {
        let run = || -> anyhow::Result<()> {
            let conn = db::open(&db_path)?;
            let (tx, rx) = crossbeam_channel::unbounded::<takein_core::Progress>();
            let rep = takein_core::Reporter::new(tx);
            let app2 = app.clone();
            let forwarder = std::thread::spawn(move || {
                let mut last = std::time::Instant::now();
                for p in rx {
                    if last.elapsed().as_millis() > 50 || !p.note.is_empty() {
                        let _ = app2.emit(
                            "export-progress",
                            serde_json::json!({
                                "stage": p.note.clone(),
                                "done": p.done,
                                "total": p.total,
                                "note": p.note,
                            }),
                        );
                        last = std::time::Instant::now();
                    }
                }
            });
            let result = export::run_export(&conn, &pool, &rep, &config, exiftool);
            drop(rep);
            let _ = forwarder.join();
            result.map(|_| ())
        };
        let result = run();
        exporting.store(false, Ordering::SeqCst);
        match result {
            Ok(()) => {
                let _ = app.emit("export-done", ());
            }
            Err(e) => {
                let _ = app.emit("export-error", format!("{e:#}"));
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn location_summary(state: State<'_, AppState>) -> Result<query::LocSummary, String> {
    query::loc_summary(&state.conn()?).map_err(err_str)
}

#[tauri::command]
fn location_days(state: State<'_, AppState>, ym: String) -> Result<Vec<query::LocDay>, String> {
    query::loc_days(&state.conn()?, &ym).map_err(err_str)
}

#[tauri::command]
fn location_day(state: State<'_, AppState>, day: String) -> Result<query::LocDayDetail, String> {
    query::loc_day(&state.conn()?, &day).map_err(err_str)
}

#[tauri::command]
fn location_heat(
    state: State<'_, AppState>,
    zoom: f64,
    min_lat: f64,
    min_lon: f64,
    max_lat: f64,
    max_lon: f64,
) -> Result<Vec<query::HeatCell>, String> {
    query::loc_heat(&state.conn()?, zoom, min_lat, min_lon, max_lat, max_lon).map_err(err_str)
}

#[tauri::command]
fn location_places(
    state: State<'_, AppState>,
    search: String,
    limit: i64,
) -> Result<Vec<query::LocPlace>, String> {
    query::loc_places(&state.conn()?, &search, limit.min(1000)).map_err(err_str)
}

#[tauri::command]
fn save_attachment(
    state: State<'_, AppState>,
    message_id: i64,
    index: usize,
    dest_path: String,
) -> Result<(), String> {
    let pool = state.pool()?;
    let conn = state.conn()?;
    let (_, _, bytes) =
        query::mail_attachment(&conn, &pool, message_id, index).map_err(err_str)?;
    std::fs::write(&dest_path, bytes).map_err(err_str)?;
    Ok(())
}

#[tauri::command]
fn export_last_report(
    state: State<'_, AppState>,
) -> Result<Option<export::ExportReport>, String> {
    export::last_report(&state.conn()?).map_err(err_str)
}

/// Bundled exiftool sidecar (Windows packaging) or a system install on
/// Linux/macOS; dev fallback: repo copy. `None` only when neither exists —
/// the export code then skips video/RAW metadata (dates still get written).
fn find_exiftool(app: &tauri::AppHandle) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(
            dir.join("binaries")
                .join(export::exiftool::exiftool_exe()),
        );
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(export::exiftool::exiftool_exe()),
    );
    // Windows builds always bundle exiftool.exe; elsewhere an `exiftool` on
    // PATH (e.g. `apt install libimage-exiftool-perl`) is the expected source.
    #[cfg(windows)]
    let path_env: Option<std::ffi::OsString> = None;
    #[cfg(not(windows))]
    let path_env = std::env::var_os("PATH");
    export::exiftool::resolve_exiftool(&candidates, path_env.as_deref())
}

// ============================== takein:// protocol ==============================

fn parse_range(headers: &tauri::http::HeaderMap, total: u64) -> Option<(u64, u64)> {
    let v = headers.get("range")?.to_str().ok()?;
    let v = v.strip_prefix("bytes=")?;
    let (start, end) = v.split_once('-')?;
    if total == 0 {
        return None;
    }
    // Suffix form "bytes=-N": the last N bytes.
    if start.is_empty() {
        let n: u64 = end.parse().ok()?;
        if n == 0 {
            return None;
        }
        let start = total.saturating_sub(n);
        return Some((start, total - 1));
    }
    let start: u64 = start.parse().ok()?;
    let end: u64 = if end.is_empty() {
        // Cap open-ended ranges so video seeks stay snappy.
        (start + 4 * 1024 * 1024 - 1).min(total - 1)
    } else {
        end.parse().ok().unwrap_or(total - 1).min(total - 1)
    };
    if start > end || start >= total {
        return None;
    }
    Some((start, end))
}

fn http_response(
    status: u16,
    mime: &str,
    body: Vec<u8>,
    extra: &[(&str, String)],
) -> tauri::http::Response<Vec<u8>> {
    let mut b = tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "max-age=31536000, immutable");
    for (k, v) in extra {
        b = b.header(*k, v);
    }
    b.body(body).unwrap()
}

fn handle_takein(
    state: &AppState,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let uri = request.uri();
    let path = uri.path().to_string();
    let query: std::collections::HashMap<String, String> = uri
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

    let result = (|| -> anyhow::Result<tauri::http::Response<Vec<u8>>> {
        let conn = db::open(&state.paths.db_path)?;
        let pool = state
            .pool()
            .map_err(|e| anyhow::anyhow!(e))?;

        let parts: Vec<&str> = path.trim_start_matches('/').splitn(2, '/').collect();
        let (kind, id_str) = (parts.first().copied().unwrap_or(""), parts.get(1).copied().unwrap_or(""));
        let id: i64 = id_str.parse().unwrap_or(-1);

        match kind {
            "thumb" => {
                let size: u32 = query
                    .get("size")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(256)
                    .clamp(32, 1024);
                let bytes = state.thumbnailer.thumb_for_media(&conn, &pool, id, size)?;
                Ok(http_response(200, "image/jpeg", bytes, &[]))
            }
            "media" => {
                let (archive_id, entry_path, mime, size) = query::media_source(&conn, id)?;
                let total = size as u64;
                let is_video = mime.starts_with("video/");
                if !is_video {
                    let src = pool.get(archive_id)?;
                    let bytes = {
                        let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
                        guard.read_all(&entry_path)?
                    };
                    return Ok(http_response(200, &mime, bytes, &[("Accept-Ranges", "bytes".into())]));
                }
                // Video: serve ranges from a seekable source (spool deflated entries once).
                let seekable = seekable_path_for(state, &pool, &conn, archive_id, &entry_path)?;
                // No/invalid Range header: never materialize a whole video in
                // memory — answer 206 with the first chunk; players follow up
                // with real ranges.
                let (start, end) = parse_range(request.headers(), total)
                    .unwrap_or((0, (4 * 1024 * 1024 - 1).min(total.saturating_sub(1))));
                let len = end - start + 1;
                let bytes =
                    takein_core::source::read_file_range(&seekable.0, seekable.1 + start, len)?;
                Ok(http_response(
                    206,
                    &mime,
                    bytes,
                    &[
                        ("Accept-Ranges", "bytes".into()),
                        ("Content-Range", format!("bytes {start}-{end}/{total}")),
                    ],
                ))
            }
            "file" => {
                let (archive_id, entry_path, mime, _size) = query::file_source(&conn, id)?;
                let src = pool.get(archive_id)?;
                let bytes = {
                    let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
                    guard.read_all(&entry_path)?
                };
                // Simple in-memory range support (audio elements ask for it).
                if let Some((start, end)) = parse_range(request.headers(), bytes.len() as u64) {
                    let total = bytes.len() as u64;
                    let slice = bytes[start as usize..=(end as usize)].to_vec();
                    return Ok(http_response(
                        206,
                        &mime,
                        slice,
                        &[
                            ("Accept-Ranges", "bytes".into()),
                            ("Content-Range", format!("bytes {start}-{end}/{total}")),
                        ],
                    ));
                }
                Ok(http_response(200, &mime, bytes, &[("Accept-Ranges", "bytes".into())]))
            }
            "mail-att" => {
                let index: usize = query
                    .get("i")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let (name, mime, bytes) = query::mail_attachment(&conn, &pool, id, index)?;
                // In-memory range support so <video>/<audio> previews can seek.
                if let Some((start, end)) = parse_range(request.headers(), bytes.len() as u64) {
                    let total = bytes.len() as u64;
                    let slice = bytes[start as usize..=(end as usize)].to_vec();
                    return Ok(http_response(
                        206,
                        &mime,
                        slice,
                        &[
                            ("Accept-Ranges", "bytes".into()),
                            ("Content-Range", format!("bytes {start}-{end}/{total}")),
                        ],
                    ));
                }
                Ok(http_response(
                    200,
                    &mime,
                    bytes,
                    &[
                        ("Accept-Ranges", "bytes".into()),
                        (
                            "Content-Disposition",
                            format!("inline; filename=\"{}\"", name.replace('"', "")),
                        ),
                    ],
                ))
            }
            "contact-photo" => {
                match query::contact_photo(&conn, id)? {
                    Some(bytes) => Ok(http_response(200, "image/jpeg", bytes, &[])),
                    None => Ok(http_response(404, "text/plain", b"no photo".to_vec(), &[])),
                }
            }
            _ => Ok(http_response(404, "text/plain", b"not found".to_vec(), &[])),
        }
    })();

    match result {
        Ok(resp) => resp,
        Err(e) => http_response(500, "text/plain", format!("{e:#}").into_bytes(), &[]),
    }
}

/// A file path + base offset that can be range-read for this entry:
/// stored zip entries read straight from the zip; deflated ones are spooled
/// once into the cache; extracted-dir entries are just files.
fn seekable_path_for(
    state: &AppState,
    pool: &SourcePool,
    conn: &Connection,
    archive_id: i64,
    entry_path: &str,
) -> anyhow::Result<(PathBuf, u64)> {
    let (archive_path, kind): (String, String) = conn.query_row(
        "SELECT path, kind FROM archives WHERE id = ?1",
        [archive_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if kind == "dir" {
        return Ok((
            takein_core::source::dir_entry_path(std::path::Path::new(&archive_path), entry_path),
            0,
        ));
    }
    let src = pool.get(archive_id)?;
    let (compression, data_start, _) = {
        let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
        guard.entry_layout(entry_path)?
    };
    if compression == takein_core::source::Compression::Stored {
        return Ok((PathBuf::from(archive_path), data_start));
    }
    // Deflated: spool once — streamed to a temp file (O(buffer) memory, not
    // O(video)), renamed into place so a partial spool is never trusted, and
    // validated by size so a crash mid-spool self-heals on the next request.
    let (_, _, expected_size) = {
        let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
        guard.entry_layout(entry_path)?
    };
    let key = blake3::hash(format!("{archive_id}|{entry_path}").as_bytes()).to_hex();
    let spool = state.paths.cache_dir.join("media").join(format!("{key}.bin"));
    let valid = spool
        .metadata()
        .map(|m| m.len() == expected_size)
        .unwrap_or(false);
    if !valid {
        std::fs::create_dir_all(spool.parent().unwrap())?;
        let tmp = spool.with_extension(format!("tmp-{}", std::process::id()));
        {
            let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
            let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
            guard.with_stream(entry_path, |r| {
                std::io::copy(r, &mut out)?;
                Ok(())
            })?;
            use std::io::Write as _;
            out.flush()?;
        }
        // Lost race with a concurrent spool of the same entry: theirs won.
        if std::fs::rename(&tmp, &spool).is_err() {
            let _ = std::fs::remove_file(&tmp);
            if !spool.exists() {
                anyhow::bail!("spool failed for {entry_path}");
            }
        }
    }
    Ok((spool, 0))
}

type Job = Box<dyn FnOnce() + Send + 'static>;

/// Fixed pool serving takein:// requests — a fast-scrolled photo grid fires
/// hundreds of thumb requests; without a bound each became its own OS thread
/// and its own full-size image decode in flight.
fn media_workers() -> &'static crossbeam_channel::Sender<Job> {
    use std::sync::OnceLock;
    static POOL: OnceLock<crossbeam_channel::Sender<Job>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().min(6))
            .unwrap_or(4);
        for i in 0..workers {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("takein-media-{i}"))
                .spawn(move || {
                    for job in rx {
                        job();
                    }
                })
                .expect("spawn media worker");
        }
        tx
    })
}

pub fn run() {
    tracing_subscriber::fmt().init();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir).ok();
            let cache_dir = data_dir.join("cache");
            std::fs::create_dir_all(&cache_dir).ok();
            let paths = AppPaths {
                db_path: data_dir.join("index.db"),
                cache_dir: cache_dir.clone(),
            };
            app.manage(AppState {
                thumbnailer: Arc::new(thumbs::Thumbnailer::new(&cache_dir)),
                paths,
                pool: Mutex::new(None),
                ingesting: Arc::new(AtomicBool::new(false)),
                exporting: Arc::new(AtomicBool::new(false)),
            });
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("takein", move |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let _ = media_workers().send(Box::new(move || {
                let state = app.state::<AppState>();
                // A panic (e.g. on a corrupt zip entry) must still answer the
                // request and must not poison anything shared.
                let resp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_takein(&state, &request)
                }))
                .unwrap_or_else(|_| {
                    http_response(500, "text/plain", b"internal error".to_vec(), &[])
                });
                responder.respond(resp);
            }));
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            start_ingest,
            rescan,
            get_services,
            photos_summary,
            photos_page,
            photo_detail,
            mail_labels,
            mail_list,
            mail_message,
            contacts_list,
            calendars_list,
            events_page,
            keep_notes,
            history_categories,
            history_page,
            location_summary,
            location_days,
            location_day,
            location_heat,
            location_places,
            save_attachment,
            export_start,
            export_last_report,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
