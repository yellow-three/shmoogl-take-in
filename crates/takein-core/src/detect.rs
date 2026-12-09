//! Structural service detection. Folder names are localized per account
//! language, so services are recognized by file shapes, stable leaf filenames,
//! and content sniffs — never by English folder-name matching.

use crate::source::{Source, SourcePool};
use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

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
    let total = files.len();
    let vcf = has_ext("vcf");
    let ics = has_ext("ics");
    let mbox = has_ext("mbox");

    // Drive-shaped root heuristic (evaluated early so a huge mixed tree is not
    // hijacked by a stray .vcf/.ics/.mbox living inside it).
    let non_json = files.iter().filter(|f| ext_of(&f.path) != "json").count();
    let has_depth = files.iter().any(|f| f.path.matches('/').count() >= 3);
    let drive_shaped = total >= 20 && non_json * 2 >= total && has_depth;

    // ---- Mail: any .mbox file
    // A real Gmail export is 1-few mbox files plus a small settings folder.
    // If the root is huge and mbox is a tiny fraction, it's a Drive/other tree
    // that happens to contain an mbox — let the Drive heuristic win instead.
    if mbox > 0 {
        let mbox_dominates = !drive_shaped || mbox * 5 >= total;
        if mbox_dominates {
            return Ok("mail".into());
        }
    }

    // ---- Contacts: .vcf files
    // Drive exports can contain a handful of .vcf files among thousands of
    // unrelated files, so require dominance. Ignore contact-photo images and
    // the .json/.html index files Google places next to contacts (see
    // parsers/contacts.rs and FORMATS.md §5) when measuring dominance.
    // "Dominates" = vcf files are >= 50% of files excluding those ignorable
    // sidecar/index/photo files. A tiny root (<=20 files) with any vcf is also
    // treated as contacts (real Contacts exports are small).
    if vcf > 0 {
        let non_ignorable = files
            .iter()
            .filter(|f| {
                !matches!(
                    ext_of(&f.path).as_str(),
                    "json" | "html" | "htm" | "jpg" | "jpeg" | "png" | "gif" | "webp"
                )
            })
            .count();
        let vcf_dominates = (non_ignorable > 0 && vcf * 2 >= non_ignorable) || (total <= 20 && vcf >= 1);
        let vcf_overrides_drive = !drive_shaped || vcf * 2 >= total;
        if vcf_dominates && vcf_overrides_drive {
            return Ok("contacts".into());
        }
    }

    // ---- Calendar: .ics files
    // Calendar exports are only .ics files plus maybe a metadata .json. Apply
    // the same dominance rule so a stray .ics inside Drive doesn't hijack it.
    if ics > 0 {
        let non_ignorable = files
            .iter()
            .filter(|f| !matches!(ext_of(&f.path).as_str(), "json" | "html" | "htm"))
            .count();
        let ics_dominates = (non_ignorable > 0 && ics * 2 >= non_ignorable) || (total <= 20 && ics >= 1);
        let ics_overrides_drive = !drive_shaped || ics * 2 >= total;
        if ics_dominates && ics_overrides_drive {
            return Ok("calendar".into());
        }
    }

    // ---- My Activity: stable leaf name MyActivity.html / MyActivity.json
    if files
        .iter()
        .any(|f| matches!(leaf_of(&f.path), "MyActivity.html" | "MyActivity.json"))
    {
        return Ok("my_activity".into());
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

    // ---- YouTube: watch-history files or subscriptions.csv shapes
    if files.iter().any(|f| {
        let l = leaf_of(&f.path).to_ascii_lowercase();
        l == "watch-history.html"
            || l == "watch-history.json"
            || l == "search-history.html"
            || l == "search-history.json"
            || l == "subscriptions.csv"
    }) {
        return Ok("youtube".into());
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
    // Heuristic: many files, mostly not json, nested folders. (Computed above
    // too, so stray vcf/ics/mbox in a Drive tree don't hijack it.)
    if drive_shaped {
        return Ok("drive".into());
    }
    let _ = root;
    Ok("other".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str) -> FRow {
        FRow {
            archive_id: 1,
            path: path.to_string(),
            size: 100,
        }
    }

    fn classify_paths(paths: &[&str]) -> String {
        let rows: Vec<FRow> = paths.iter().map(|p| f(p)).collect();
        let refs: Vec<&FRow> = rows.iter().collect();
        let pool = SourcePool::new();
        classify("Takeout/Root", &refs, &pool).unwrap()
    }

    #[test]
    fn drive_with_scattered_vcf_and_ics_is_drive() {
        // A big Drive tree can contain a few contacts/calendars among thousands
        // of ordinary files; those must not hijack the whole export.
        let mut paths: Vec<String> = (0..190)
            .map(|i| format!("Takeout/Drive/docs/folder{i}/file{i}.pdf"))
            .collect();
        paths.extend((0..6).map(|i| format!("Takeout/Drive/src/app{i}.js")));
        paths.extend((0..2).map(|i| format!("Takeout/Drive/misc/person{i}.vcf")));
        paths.push("Takeout/Drive/misc/meeting.ics".to_string());
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        assert_eq!(classify_paths(&refs), "drive");
    }

    #[test]
    fn contacts_root_is_contacts() {
        let paths = vec![
            "Takeout/Contacts/My Contacts/My Contacts.vcf",
            "Takeout/Kişiler/Tüm kişiler/Tüm kişiler.vcf",
            "Takeout/Contacts/My Contacts/John Doe.jpg",
            "Takeout/Contacts/My Contacts/Jane Doe.jpg",
        ];
        assert_eq!(classify_paths(&paths), "contacts");
    }

    #[test]
    fn calendar_root_is_calendar() {
        let paths = vec![
            "Takeout/Calendar/Work.ics",
            "Takeout/Calendar/Personal.ics",
            "Takeout/Calendar/metadata.json",
        ];
        assert_eq!(classify_paths(&paths), "calendar");
    }

    #[test]
    fn mail_mbox_still_detected() {
        let paths = vec![
            "Takeout/Mail/All mail Including Spam and Trash.mbox",
        ];
        assert_eq!(classify_paths(&paths), "mail");
    }

    #[test]
    fn keep_detection_unchanged() {
        // keep needs the content sniff; this synthetic shape (no real json content)
        // won't match keep, but it must not be misclassified as contacts/calendar/drive.
        let paths = vec![
            "Takeout/Keep/note.json",
            "Takeout/Keep/note.html",
        ];
        // Without real content sniff it falls through to "other" (same as before).
        assert_eq!(classify_paths(&paths), "other");
    }

    #[test]
    fn real_drive_shape_with_many_source_files_is_drive() {
        // Real Drive: ~25k .php, 11k .js, 4k .svg, 1.6k .json, 1.5k .ts etc.
        // Scaled down but same proportions; must still be drive.
        let mut paths: Vec<String> = Vec::new();
        for i in 0..250 { paths.push(format!("Takeout/Drive/proj/src/file{i}.php")); }
        for i in 0..110 { paths.push(format!("Takeout/Drive/proj/src/file{i}.js")); }
        for i in 0..40 { paths.push(format!("Takeout/Drive/proj/assets/icon{i}.svg")); }
        for i in 0..16 { paths.push(format!("Takeout/Drive/proj/data/file{i}.json")); }
        for i in 0..15 { paths.push(format!("Takeout/Drive/proj/src/file{i}.ts")); }
        // a couple of stray contact/calendar files inside the drive
        paths.push("Takeout/Drive/old/backup.vcf".to_string());
        paths.push("Takeout/Drive/old/cal.ics".to_string());
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        assert_eq!(classify_paths(&refs), "drive");
    }

    #[test]
    fn drive_with_single_mbox_is_still_drive() {
        let mut paths: Vec<String> = (0..120)
            .map(|i| format!("Takeout/Drive/docs/file{i}.pdf"))
            .collect();
        paths.push("Takeout/Drive/archive/old.mbox".to_string());
        let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
        assert_eq!(classify_paths(&refs), "drive");
    }

    #[test]
    fn small_contacts_with_photos_and_json_is_contacts() {
        // Contacts exports have vcf + photo jpgs + maybe html/json index files.
        let paths = vec![
            "Takeout/Contacts/All Contacts/All Contacts.vcf",
            "Takeout/Contacts/All Contacts/John.jpg",
            "Takeout/Contacts/All Contacts/Jane.png",
            "Takeout/Contacts/index.html",
        ];
        assert_eq!(classify_paths(&paths), "contacts");
    }
}
