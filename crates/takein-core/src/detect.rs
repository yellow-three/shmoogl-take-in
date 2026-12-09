//! Structural service detection. Folder names are localized per account
//! language, so services are recognized by file shapes, stable leaf filenames,
//! and content sniffs — never by English folder-name matching.

use crate::source::{Source, SourcePool};
use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize)]
pub struct DetectedService {
    pub kind: String,
    pub root_path: String,
    pub display_name: String,
}

/// A file row as needed for detection.
struct FRow {
    archive_id: i64,
    path: String,
    size: u64,
}

/// Root folder grouping: "Takeout/Google Photos/x/y" → root "Takeout/Google Photos".
/// Entries not under a two-level root (e.g. "Takeout/archive_browser.html")
/// group under their parent.
fn root_of(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 2 {
        Some(format!("{}/{}", parts[0], parts[1]))
    } else {
        None
    }
}

pub fn detect_services(conn: &Connection, pool: &SourcePool) -> Result<Vec<DetectedService>> {
    let mut stmt =
        conn.prepare("SELECT archive_id, entry_path, size FROM files WHERE is_dir = 0")?;
    let rows: Vec<FRow> = stmt
        .query_map([], |r| {
            Ok(FRow {
                archive_id: r.get(0)?,
                path: r.get(1)?,
                size: r.get::<_, i64>(2)? as u64,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;

    // Group by root folder across all archives (multi-part corpora share roots).
    let mut by_root: BTreeMap<String, Vec<&FRow>> = BTreeMap::new();
    for row in &rows {
        if row.path.ends_with('/') {
            continue;
        }
        let Some(root) = root_of(&row.path) else { continue };
        // Files directly at top level (archive_browser.html) are corpus-level; skip.
        if !root.contains('/') {
            continue;
        }
        by_root.entry(root).or_default().push(row);
    }

    let mut out = Vec::new();
    for (root, files) in &by_root {
        // The folder under the takeout root is the (possibly localized) display name.
        let display = root.split('/').nth(1).unwrap_or(root).to_string();
        // Skip pure directory markers, and loose top-level files
        // (archive_browser.html) whose "root" is the file itself.
        if files.is_empty() || (files.len() == 1 && files[0].path == *root) {
            continue;
        }
        let kind = classify(root, files, pool)?;
        out.push(DetectedService {
            kind,
            root_path: root.clone(),
            display_name: display,
        });
    }
    Ok(out)
}

fn ext_of(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

fn leaf_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Read up to `limit` bytes of an entry via the pool.
fn sniff(pool: &SourcePool, archive_id: i64, path: &str, limit: usize) -> Option<Vec<u8>> {
    let src = pool.get(archive_id).ok()?;
    let mut guard = src.lock().unwrap();
    match &mut *guard {
        s @ Source::Zip { .. } | s @ Source::Dir { .. } => s.read_head(path, limit).ok(),
    }
}

fn sniff_str(pool: &SourcePool, archive_id: i64, path: &str, limit: usize) -> String {
    sniff(pool, archive_id, path, limit)
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default()
}

fn classify(root: &str, files: &[&FRow], pool: &SourcePool) -> Result<String> {
    let mut ext_counts: HashMap<String, usize> = HashMap::new();
    for f in files {
        *ext_counts.entry(ext_of(&f.path)).or_default() += 1;
    }
    let has_ext = |e: &str| ext_counts.get(e).copied().unwrap_or(0);

    // ---- Mail: any .mbox file
    if has_ext("mbox") > 0 {
        return Ok("mail".into());
    }

    // ---- Contacts: .vcf files
    if has_ext("vcf") > 0 {
        return Ok("contacts".into());
    }

    // ---- Calendar: .ics files
    if has_ext("ics") > 0 {
        return Ok("calendar".into());
    }

    // ---- My Activity / YouTube. The folder AND the leaf names are localized
    // ("My Activity" / "Etkinliğim", "history/watch-history.html" /
    // "geçmiş/izleme geçmişi.html"), so the English leaves are only a fast
    // path and the real signal is the item markup itself.
    if files
        .iter()
        .any(|f| matches!(leaf_of(&f.path), "MyActivity.html" | "MyActivity.json"))
    {
        return Ok("my_activity".into());
    }
    {
        let old_youtube_name = files.iter().any(|f| {
            let l = leaf_of(&f.path).to_ascii_lowercase();
            matches!(
                l.as_str(),
                "watch-history.html"
                    | "watch-history.json"
                    | "search-history.html"
                    | "search-history.json"
                    | "subscriptions.csv"
            )
        });
        if old_youtube_name {
            return Ok("youtube".into());
        }

        // My Activity is one activity file per product subfolder; the YouTube
        // service root keeps its history in a single folder (and its items
        // link to youtube.com). Both shapes are sniffed from content.
        let mut activity_dirs: HashSet<String> = HashSet::new();
        let mut youtube_links = false;
        let mut youtube_csv = false;
        let mut sniffed = 0;
        for f in files {
            let ext = ext_of(&f.path);
            if ext == "csv" {
                let head = sniff_str(pool, f.archive_id, &f.path, 8192);
                if head.contains("youtube.com/channel")
                    || head.contains("youtube.com/@")
                    || head.contains("youtube.com/user")
                {
                    youtube_csv = true;
                }
            } else if matches!(ext.as_str(), "html" | "htm" | "json") && sniffed < 64 {
                sniffed += 1;
                // Real exports can prepend a large inline <style>/script block
                // before the first item, so sniff HTML far enough to reach the
                // actual outer-cell markers. JSON keeps the small sniff.
                let limit = if ext == "json" { 16 * 1024 } else { 512 * 1024 };
                let head = sniff_str(pool, f.archive_id, &f.path, limit);
                let shaped = if ext == "json" {
                    head.contains("\"header\"")
                        && head.contains("\"time\"")
                        && head.contains("\"title\"")
                } else {
                    head.contains("outer-cell") && head.contains("mdl-typography--title")
                };
                if !shaped {
                    continue;
                }
                if head.contains("youtube.com/watch")
                    || head.contains("youtube.com/results?search_query")
                {
                    youtube_links = true;
                }
                if let Some((dir, _)) = f.path.rsplit_once('/') {
                    activity_dirs.insert(dir.to_string());
                }
                // Two product folders settle it — My Activity, regardless of
                // what its products link to (its YouTube product does).
                if activity_dirs.len() >= 2 {
                    return Ok("my_activity".into());
                }
            }
        }
        if youtube_links || youtube_csv {
            return Ok("youtube".into());
        }
        if !activity_dirs.is_empty() {
            // Single-product exports still look like My Activity.
            return Ok("my_activity".into());
        }
    }

    // ---- Google Chat: Groups/*/messages.json shape
    if files.iter().any(|f| {
        f.path.contains("/Groups/")
            && (leaf_of(&f.path) == "messages.json" || leaf_of(&f.path) == "group_info.json")
    }) {
        return Ok("chat".into());
    }

    // ---- Location History: json with locations/timelineObjects/semanticSegments
    {
        let loc_markers = files.iter().any(|f| {
            matches!(
                leaf_of(&f.path),
                "Records.json" | "Settings.json" | "Timeline Edits.json"
            ) || f.path.contains("Semantic Location History")
        });
        if loc_markers {
            // Confirm with a content sniff of one json.
            if let Some(f) = files.iter().find(|f| ext_of(&f.path) == "json") {
                let head = sniff_str(pool, f.archive_id, &f.path, 4096);
                if head.contains("\"locations\"")
                    || head.contains("\"timelineObjects\"")
                    || head.contains("\"semanticSegments\"")
                    || head.contains("deviceSettings")
                    || head.contains("timelineEdits")
                {
                    return Ok("location".into());
                }
            }
        }
        // Phone-export files can sit at root level too.
        if files.iter().any(|f| {
            matches!(leaf_of(&f.path), "Timeline.json" | "location-history.json")
        }) {
            return Ok("location".into());
        }
    }

    // ---- Tasks: json with kind: tasks#
    if files.len() <= 3 && has_ext("json") >= 1 {
        if let Some(f) = files.iter().find(|f| ext_of(&f.path) == "json") {
            let head = sniff_str(pool, f.archive_id, &f.path, 512);
            if head.contains("tasks#taskLists") || head.contains("tasks#tasks") {
                return Ok("tasks".into());
            }
        }
    }

    // ---- Keep: same-stem .json + .html pairs (+ Labels.txt), sniff for Keep fields
    {
        let mut stems: HashMap<&str, (bool, bool)> = HashMap::new();
        for f in files {
            let leaf = leaf_of(&f.path);
            if let Some(stem) = leaf.strip_suffix(".json") {
                stems.entry(stem).or_default().0 = true;
            } else if let Some(stem) = leaf.strip_suffix(".html") {
                stems.entry(stem).or_default().1 = true;
            }
        }
        let pairs = stems.values().filter(|(j, h)| *j && *h).count();
        if pairs >= 1 {
            if let Some(f) = files.iter().find(|f| ext_of(&f.path) == "json") {
                let head = sniff_str(pool, f.archive_id, &f.path, 2048);
                if head.contains("userEditedTimestampUsec")
                    || head.contains("\"listContent\"")
                    || head.contains("\"textContent\"")
                {
                    return Ok("keep".into());
                }
            }
        }
    }

    // ---- Photos: media files paired with sidecar jsons containing photoTakenTime
    {
        let media_count = files
            .iter()
            .filter(|f| crate::source::is_media_ext(&f.path))
            .count();
        if media_count >= 1 && has_ext("json") >= 1 {
            let mut checked = 0;
            for f in files.iter().filter(|f| ext_of(&f.path) == "json") {
                if checked >= 5 {
                    break;
                }
                // Skip big jsons (photos sidecars are small)
                if f.size > 64 * 1024 {
                    continue;
                }
                checked += 1;
                let head = sniff_str(pool, f.archive_id, &f.path, 4096);
                if head.contains("photoTakenTime") || head.contains("googlePhotosOrigin") {
                    return Ok("photos".into());
                }
            }
        }
    }

    // ---- Chrome: History.json with "Browser History" key, or Netscape bookmarks
    {
        let chrome_jsons = files
            .iter()
            .filter(|f| ext_of(&f.path) == "json")
            .take(10)
            .collect::<Vec<_>>();
        for f in &chrome_jsons {
            if f.size > 512 * 1024 * 1024 {
                continue;
            }
            let head = sniff_str(pool, f.archive_id, &f.path, 512);
            if head.contains("\"Browser History\"")
                || head.contains("\"Typed Url\"")
                || head.contains("\"Extensions\"")
                || head.contains("\"Autofill\"")
            {
                return Ok("chrome".into());
            }
        }
    }

    // ---- Google Voice: Calls folder with html transcripts + audio
    if files.iter().any(|f| {
        let l = leaf_of(&f.path);
        (l.contains(" - Received - ")
            || l.contains(" - Placed - ")
            || l.contains(" - Missed - ")
            || l.contains(" - Text - ")
            || l.contains(" - Voicemail - "))
            && ext_of(&f.path) == "html"
    }) {
        return Ok("voice".into());
    }

    // ---- Purchases: per-order json
    if files.len() >= 1
        && files
            .iter()
            .take(3)
            .filter(|f| ext_of(&f.path) == "json")
            .any(|f| {
                let head = sniff_str(pool, f.archive_id, &f.path, 2048);
                head.contains("\"orderId\"") || head.contains("\"merchantOrderId\"")
            })
    {
        return Ok("purchases".into());
    }

    // ---- Drive-ish: a large tree of ordinary user files (docs, images, etc.)
    // Heuristic: many files, mostly not json, nested folders.
    let non_json = files.iter().filter(|f| ext_of(&f.path) != "json").count();
    if files.len() >= 20 && non_json * 2 >= files.len() {
        let has_depth = files.iter().any(|f| f.path.matches('/').count() >= 3);
        if has_depth {
            return Ok("drive".into());
        }
    }
    let _ = root;
    Ok("other".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::ArchiveKind;
    use rusqlite::params;

    /// One activity item exactly as Google emits it in every language.
    fn item(link_href: &str, link_text: &str, rest: &str) -> String {
        format!(
            r#"<div class="outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp"><div class="mdl-grid">
  <div class="header-cell mdl-cell mdl-cell--12-col"><p class="mdl-typography--title">YouTube<br></p></div>
  <div class="content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1"><a href="{link_href}">{link_text}</a>{rest}<br></div>
  <div class="content-cell mdl-cell mdl-cell--12-col mdl-typography--caption"><b>Products:</b><br>YouTube<br></div>
</div></div>"#
        )
    }

    fn page(items: &[String]) -> String {
        format!("<html><body>{}</body></html>", items.concat())
    }

    struct Fixture {
        dir: tempfile::TempDir,
        conn: Connection,
        pool: SourcePool,
        archive_id: i64,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let conn = Connection::open_in_memory().unwrap();
            crate::db::init_schema(&conn).unwrap();
            conn.execute(
                "INSERT INTO archives(path, kind, size, mtime, status)
                 VALUES ('fixture', 'dir', 0, NULL, 'scanned')",
                [],
            )
            .unwrap();
            let archive_id = conn.last_insert_rowid();
            let pool = SourcePool::new();
            pool.register(
                archive_id,
                dir.path().join("Takeout"),
                ArchiveKind::Dir,
            );
            Self {
                dir,
                conn,
                pool,
                archive_id,
            }
        }

        fn add(&self, path: &str, body: &str) {
            let p = self.dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            self.conn
                .execute(
                    "INSERT INTO files(archive_id, entry_path, size, is_dir)
                     VALUES (?1, ?2, ?3, 0)",
                    params![self.archive_id, path, body.len() as i64],
                )
                .unwrap();
        }

        fn kinds(&self) -> BTreeMap<String, String> {
            detect_services(&self.conn, &self.pool)
                .unwrap()
                .into_iter()
                .map(|d| (d.root_path, d.kind))
                .collect()
        }
    }

    /// A localised corpus: Turkish "My Activity" (Etkinliğim, one file per
    /// product) next to the top-level "YouTube and YouTube Music" folder.
    fn turkish_corpus(activity_root: &str, youtube_root: &str) -> Fixture {
        let fx = Fixture::new();
        fx.add(
            &format!("{activity_root}/Arama/Etkinliğim.html"),
            &page(&[item(
                "https://www.google.com/search?q=kedi",
                "kedi",
                " arandı",
            )]),
        );
        fx.add(
            &format!("{activity_root}/YouTube/Etkinliğim.html"),
            &page(&[item("https://www.youtube.com/watch?v=aaa", "Deniz Kenarında", " izlendi")]),
        );
        fx.add(
            &format!("{activity_root}/Chrome/Etkinliğim.html"),
            &page(&[item(
                "https://example.com/sayfa",
                "ilginç sayfa",
                " ziyaret edildi",
            )]),
        );
        fx.add(
            &format!("{youtube_root}/geçmiş/izleme geçmişi.html"),
            &page(&[item("https://www.youtube.com/watch?v=aaa", "Deniz Kenarında", " izlendi")]),
        );
        fx.add(
            &format!("{youtube_root}/geçmiş/arama geçmişi.html"),
            &page(&[item(
                "https://www.youtube.com/results?search_query=kedi",
                "kedi",
                " arandı",
            )]),
        );
        fx.add(
            &format!("{youtube_root}/abonelikler/abonelikler.csv"),
            "Kanal Kimliği,Kanal URL'si,Kanal Başlığı\nUCaaa,https://www.youtube.com/channel/UCaaa,Kanal Alfa\n",
        );
        fx
    }

    #[test]
    fn detects_turkish_activity_and_youtube_roots() {
        let fx = turkish_corpus("Takeout/Etkinliğim", "Takeout/YouTube ve YouTube Music");
        let kinds = fx.kinds();
        // My Activity keeps the per-product shape; its YouTube subfolder must
        // not turn the root into a YouTube service.
        assert_eq!(kinds["Takeout/Etkinliğim"], "my_activity");
        assert_eq!(kinds["Takeout/YouTube ve YouTube Music"], "youtube");
    }

    #[test]
    fn detection_order_activity_root_first() {
        // "A Etkinliğim" sorts before "Z YouTube…": My Activity is classified
        // first, and the YouTube root must still come out as YouTube.
        let fx = turkish_corpus(
            "Takeout/A Etkinliğim",
            "Takeout/Z YouTube ve YouTube Music",
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/A Etkinliğim"], "my_activity");
        assert_eq!(kinds["Takeout/Z YouTube ve YouTube Music"], "youtube");
    }

    #[test]
    fn detection_order_youtube_root_first() {
        // Same corpus with the YouTube root sorting first — classification of
        // one root must not depend on what was seen before it.
        let fx = turkish_corpus(
            "Takeout/Z Etkinliğim",
            "Takeout/A YouTube ve YouTube Music",
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/Z Etkinliğim"], "my_activity");
        assert_eq!(kinds["Takeout/A YouTube ve YouTube Music"], "youtube");
    }

    #[test]
    fn detects_json_era_activity_and_youtube() {
        let fx = Fixture::new();
        let one = r#"[{"header":"Arama","title":"kedi arandı","titleUrl":"https://www.google.com/search?q=kedi","time":"2022-12-11T15:00:10Z"}]"#;
        fx.add("Takeout/Etkinliğim/Arama/Etkinliğim.json", one);
        fx.add("Takeout/Etkinliğim/Chrome/Etkinliğim.json", one);
        let watch = r#"[{"header":"YouTube","title":"Deniz Kenarında izlendi","titleUrl":"https://www.youtube.com/watch?v=aaa","time":"2022-12-11T15:00:10Z"}]"#;
        fx.add(
            "Takeout/YouTube ve YouTube Music/geçmiş/izleme geçmişi.json",
            watch,
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/Etkinliğim"], "my_activity");
        assert_eq!(kinds["Takeout/YouTube ve YouTube Music"], "youtube");
    }

    #[test]
    fn english_leaf_names_still_detect() {
        let fx = Fixture::new();
        fx.add(
            "Takeout/My Activity/Search/MyActivity.html",
            &page(&[item(
                "https://www.google.com/search?q=cats",
                "cats",
                " arandı",
            )]),
        );
        fx.add(
            "Takeout/YouTube and YouTube Music/history/watch-history.html",
            &page(&[item("https://www.youtube.com/watch?v=xyz", "Ocean", " izlendi")]),
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/My Activity"], "my_activity");
        assert_eq!(kinds["Takeout/YouTube and YouTube Music"], "youtube");
    }

    #[test]
    fn subscriptions_csv_alone_detects_youtube() {
        let fx = Fixture::new();
        fx.add(
            "Takeout/YouTube ve YouTube Music/abonelikler/abonelikler.csv",
            "Kanal Kimliği,Kanal URL'si,Kanal Başlığı\nUCaaa,https://www.youtube.com/channel/UCaaa,Kanal Alfa\n",
        );
        assert_eq!(fx.kinds()["Takeout/YouTube ve YouTube Music"], "youtube");
    }

    /// Real Turkish exports prepend a huge inline <style>/script block before
    /// the first item, so the outer-cell marker lands well past 16 KiB while
    /// mdl-typography--title appears early inside the CSS. Detection must sniff
    /// past that block.
    #[test]
    fn detects_activity_html_past_large_inline_style_block() {
        let padding = "/* ".to_string() + &"x".repeat(160 * 1024) + " */";
        let style = format!("<style>{padding} .mdl-typography--title {{ color: red; }}</style>");
        let watch_item = item(
            "https://www.youtube.com/watch?v=aaa111",
            "Deniz Kenarında",
            " izlendi<br>11 Ara 2022 18:00:10 GMT+03:00",
        );
        let search_item = item(
            "https://www.google.com/search?q=kedi",
            "kedi",
            " arandı<br>11 Ara 2022 18:00:10 GMT+03:00",
        );
        let page_with_padding = |items: &[String]| {
            format!("<html><head>{style}</head><body>{}</body></html>", items.concat())
        };

        let fx = Fixture::new();
        fx.add(
            "Takeout/Etkinliğim/YouTube/Etkinliğim.html",
            &page_with_padding(&[watch_item]),
        );
        fx.add(
            "Takeout/Etkinliğim/Arama/Etkinliğim.html",
            &page_with_padding(&[search_item]),
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/Etkinliğim"], "my_activity");
    }

    #[test]
    fn detects_youtube_watch_history_past_large_inline_style_block() {
        let padding = "/* ".to_string() + &"x".repeat(160 * 1024) + " */";
        let style = format!("<style>{padding} .mdl-typography--title {{ color: red; }}</style>");
        let watch_item = item(
            "https://www.youtube.com/watch?v=aaa111",
            "Deniz Kenarında",
            " izlendi<br>11 Ara 2022 18:00:10 GMT+03:00",
        );
        let html = format!("<html><head>{style}</head><body>{}</body></html>", watch_item);

        let fx = Fixture::new();
        fx.add(
            "Takeout/YouTube ve YouTube Music/geçmiş/izleme geçmişi.html",
            &html,
        );
        let kinds = fx.kinds();
        assert_eq!(kinds["Takeout/YouTube ve YouTube Music"], "youtube");
    }
}
