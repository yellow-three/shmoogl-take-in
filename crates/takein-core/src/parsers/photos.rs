//! Google Photos parser — the crown jewel. Pairs every media file with its
//! JSON sidecar across ALL archive parts, surviving the full matching
//! minefield documented in docs/FORMATS.md §2:
//!   1. old `X.jpg.json` and new `X.jpg.supplemental-metadata.json` naming
//!   2. ~46-char truncation of the sidecar suffix (`.supplemental-metadat.json`,
//!      `.suppl.json`, …) — fuzzy suffix matching
//!   3. extension-in-basename inconsistency (`X.json` for `X.jpg`)
//!   4. the `(1)` duplicate-number move (`X.jpg(1).json` ↔ `X(1).jpg`)
//!   5. `-edited` copies sharing the original's sidecar (suffix may be localized)
//!   6. motion-photo video components stacked onto their still
//!   7. missing sidecars → EXIF → filename pattern → archive mtime, with
//!      provenance recorded per item

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::{is_media_ext, is_video_ext, mime_for, SourcePool};
use crate::util;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone)]
struct FileRow {
    file_id: i64,
    archive_id: i64,
    path: String,
    size: i64,
    mtime: Option<i64>,
}

#[derive(Debug, Clone, Default)]
struct SidecarData {
    title: Option<String>,
    taken_at: Option<i64>,
    lat: Option<f64>,
    lon: Option<f64>,
    alt: Option<f64>,
    description: Option<String>,
    favorited: bool,
}

#[derive(Debug, Clone)]
struct Sidecar {
    file: FileRow,
    data: SidecarData,
    /// media-leaf candidates derived from the sidecar filename, in match priority order
    name_candidates: Vec<String>,
    /// bare stem candidate (extension-in-basename case)
    stem_candidate: Option<String>,
}

#[derive(Debug)]
struct MediaEntry {
    file: FileRow,
    leaf: String,
    folder: String,
    sidecar: Option<usize>, // index into sidecars vec
    cross_part: bool,
    is_video: bool,
    taken_at: Option<i64>,
    taken_src: &'static str,
    lat: Option<f64>,
    lon: Option<f64>,
    alt: Option<f64>,
    description: Option<String>,
    favorited: bool,
    is_edited: bool,
    original_idx: Option<usize>,
    motion_partner: Option<i64>, // file_id of video component
    suppressed: bool,            // motion component / album duplicate
    dup_of: Option<usize>,
    width: Option<i64>,
    height: Option<i64>,
}

const SUPPLEMENTAL: &str = "supplemental-metadata";

/// Strip a (possibly truncated) supplemental-metadata suffix from a sidecar
/// base name: "X.jpg.supplemental-metadata" → "X.jpg", "X.jpg.suppl" → "X.jpg".
/// Returns None when no such suffix is present.
fn strip_supplemental(base: &str) -> Option<String> {
    let (head, tail) = base.rsplit_once('.')?;
    let t = tail.to_ascii_lowercase();
    // Fuzzy: any prefix of "supplemental-metadata" of length >= 2, or a few
    // localized whole words Google has shipped.
    let is_supp = (t.len() >= 2 && SUPPLEMENTAL.starts_with(&t))
        || t.starts_with("metadat") // "metadata"/"metadata(1)" era for albums? handled elsewhere
        || t.starts_with("suppleme");
    if is_supp && !head.is_empty() {
        Some(head.to_string())
    } else {
        None
    }
}

/// "IMG_1234.jpg(1)" → "IMG_1234(1).jpg" (the (1) moves in duplicate pairs).
fn move_paren_number(base: &str) -> Option<String> {
    let re = regex::Regex::new(r"^(.*)\.([A-Za-z0-9]{1,5})\((\d+)\)$").ok()?;
    let c = re.captures(base)?;
    Some(format!("{}({}).{}", &c[1], &c[3], &c[2]))
}

fn leaf_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder_of<'a>(path: &'a str, root: &str) -> &'a str {
    let rel = path.strip_prefix(root).unwrap_or(path).trim_start_matches('/');
    match rel.rfind('/') {
        Some(i) => &rel[..i],
        None => "",
    }
}

fn stem_of(leaf: &str) -> &str {
    match leaf.rfind('.') {
        Some(i) => &leaf[..i],
        None => leaf,
    }
}

fn parse_sidecar_json(bytes: &[u8]) -> Option<SidecarData> {
    let v: Value = serde_json::from_slice(util::strip_bom(bytes)).ok()?;
    let obj = v.as_object()?;
    // Album metadata files have title+date/access but no photoTakenTime.
    let taken = obj
        .get("photoTakenTime")
        .and_then(|t| t.get("timestamp"))
        .and_then(|t| t.as_str())
        .and_then(|s| s.parse::<i64>().ok());
    let creation = obj
        .get("creationTime")
        .and_then(|t| t.get("timestamp"))
        .and_then(|t| t.as_str())
        .and_then(|s| s.parse::<i64>().ok());
    if taken.is_none() && creation.is_none() {
        return None;
    }
    let geo = |key: &str| -> (Option<f64>, Option<f64>, Option<f64>) {
        let Some(g) = obj.get(key) else {
            return (None, None, None);
        };
        let f = |k: &str| g.get(k).and_then(|x| x.as_f64());
        (f("latitude"), f("longitude"), f("altitude"))
    };
    // geoData preferred; geoDataExif fallback. 0,0 means "no location".
    let (mut lat, mut lon, mut alt) = geo("geoData");
    if lat.unwrap_or(0.0) == 0.0 && lon.unwrap_or(0.0) == 0.0 {
        let (la2, lo2, al2) = geo("geoDataExif");
        if la2.unwrap_or(0.0) != 0.0 || lo2.unwrap_or(0.0) != 0.0 {
            (lat, lon, alt) = (la2, lo2, al2);
        }
    }
    if lat.unwrap_or(0.0) == 0.0 && lon.unwrap_or(0.0) == 0.0 {
        (lat, lon, alt) = (None, None, None);
    }
    Some(SidecarData {
        title: obj.get("title").and_then(|t| t.as_str()).map(String::from),
        taken_at: taken.or(creation),
        lat,
        lon,
        alt,
        description: obj
            .get("description")
            .and_then(|d| d.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from),
        favorited: obj
            .get("favorited")
            .and_then(|f| f.as_bool())
            .unwrap_or(false),
    })
}

/// Album metadata json: {title, description, access, date}.
fn parse_album_meta(bytes: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(util::strip_bom(bytes)).ok()?;
    let obj = v.as_object()?;
    if obj.contains_key("photoTakenTime") {
        return None;
    }
    obj.get("title").and_then(|t| t.as_str()).map(String::from)
}

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    let root = &svc.root_path;
    rep.send("photos", &svc.display_name, 0, 0, "Reading photo metadata…");

    // Load all files under this root across every archive.
    let like = format!("{}/%", root.replace('%', "\\%").replace('_', "\\_"));
    let files: Vec<FileRow> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size, mtime FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([&like], |r| {
            Ok(FileRow {
                file_id: r.get(0)?,
                archive_id: r.get(1)?,
                path: r.get(2)?,
                size: r.get(3)?,
                mtime: r.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    // ---- Pass A: read every small .json once; classify sidecar vs album meta.
    let mut sidecars: Vec<Sidecar> = Vec::new();
    // folder -> [(title, file_id)] — a folder can hold several albums
    // (metadata.json, metadata(1).json, … when album names collide).
    let mut album_meta: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    let json_files: Vec<&FileRow> = files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".json") && f.size < 1_048_576)
        .collect();
    let json_total = json_files.len() as u64;

    for (i, f) in json_files.iter().enumerate() {
        if i % 200 == 0 {
            rep.send(
                "photos",
                &svc.display_name,
                i as u64,
                json_total,
                &format!("Reading metadata {i}/{json_total}"),
            );
        }
        let Ok(src) = pool.get(f.archive_id) else { continue };
        let bytes = {
            let mut guard = src.lock().unwrap();
            match guard.read_all(&f.path) {
                Ok(b) => b,
                Err(_) => continue,
            }
        };
        let leaf = leaf_of(&f.path).to_string();
        let folder = folder_of(&f.path, root).to_string();

        if let Some(data) = parse_sidecar_json(&bytes) {
            // Build name candidates from the sidecar filename.
            let base = leaf.strip_suffix(".json").unwrap_or(&leaf).to_string();
            let mut cands: Vec<String> = Vec::new();
            let effective = strip_supplemental(&base).unwrap_or_else(|| base.clone());
            cands.push(effective.clone());
            if let Some(moved) = move_paren_number(&effective) {
                cands.push(moved);
            }
            // Stem candidate only when the base has no media-looking extension.
            let stem_candidate = if effective.contains('.') {
                None
            } else {
                Some(effective.clone())
            };
            sidecars.push(Sidecar {
                file: (**f).clone(),
                data,
                name_candidates: cands,
                stem_candidate,
            });
        } else if let Some(title) = parse_album_meta(&bytes) {
            // Empty titles fall back to the folder name.
            let title = if title.trim().is_empty() {
                folder
                    .rsplit('/')
                    .next()
                    .unwrap_or(&folder)
                    .to_string()
            } else {
                title
            };
            album_meta
                .entry(folder)
                .or_default()
                .push((title, f.file_id));
        }
    }

    // ---- Pass B: collect media files.
    let mut media: Vec<MediaEntry> = files
        .iter()
        .filter(|f| is_media_ext(&f.path))
        .map(|f| {
            let leaf = leaf_of(&f.path).to_string();
            let folder = folder_of(&f.path, root).to_string();
            MediaEntry {
                is_video: is_video_ext(&f.path),
                file: f.clone(),
                leaf,
                folder,
                sidecar: None,
                cross_part: false,
                taken_at: None,
                taken_src: "none",
                lat: None,
                lon: None,
                alt: None,
                description: None,
                favorited: false,
                is_edited: false,
                original_idx: None,
                motion_partner: None,
                suppressed: false,
                dup_of: None,
                width: None,
                height: None,
            }
        })
        .collect();

    // Index media by (folder, leaf) and (folder, stem).
    let mut by_folder_leaf: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut by_folder_stem: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, m) in media.iter().enumerate() {
        by_folder_leaf
            .entry((m.folder.clone(), m.leaf.clone()))
            .or_default()
            .push(i);
        by_folder_stem
            .entry((m.folder.clone(), stem_of(&m.leaf).to_string()))
            .or_default()
            .push(i);
    }

    // ---- Pass C: match sidecars to media (same folder, across all parts).
    let mut matched_sidecars = vec![false; sidecars.len()];
    let mut cross_part_pairs = 0u64;
    let mut truncated_matches = 0u64;

    for (si, sc) in sidecars.iter().enumerate() {
        let folder = folder_of(&sc.file.path, root).to_string();
        let mut hit: Option<usize> = None;

        // 1+2: name candidates (exact, paren-moved)
        for cand in &sc.name_candidates {
            if let Some(list) = by_folder_leaf.get(&(folder.clone(), cand.clone())) {
                // Prefer an unmatched media entry in the same archive, else any.
                hit = list
                    .iter()
                    .copied()
                    .find(|&mi| media[mi].sidecar.is_none())
                    .or_else(|| list.first().copied());
                if hit.is_some() {
                    break;
                }
            }
        }
        // 3: extension-in-basename → stem match (must be unique)
        if hit.is_none() {
            if let Some(stem) = &sc.stem_candidate {
                if let Some(list) = by_folder_stem.get(&(folder.clone(), stem.clone())) {
                    let unmatched: Vec<usize> = list
                        .iter()
                        .copied()
                        .filter(|&mi| media[mi].sidecar.is_none())
                        .collect();
                    if unmatched.len() == 1 {
                        hit = Some(unmatched[0]);
                    }
                }
            }
        }
        // 4: title-field match
        if hit.is_none() {
            if let Some(title) = &sc.data.title {
                if let Some(list) = by_folder_leaf.get(&(folder.clone(), title.clone())) {
                    hit = list
                        .iter()
                        .copied()
                        .find(|&mi| media[mi].sidecar.is_none())
                        .or_else(|| list.first().copied());
                }
            }
        }
        // 5: truncated-name prefix match (sidecar names get clipped ~46 chars)
        if hit.is_none() {
            let cand = &sc.name_candidates[0];
            if cand.len() >= 24 {
                let matches: Vec<usize> = media
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        m.folder == folder && m.leaf.starts_with(cand.as_str())
                            || (m.folder == folder
                                && cand.starts_with(stem_of(&m.leaf))
                                && stem_of(&m.leaf).len() >= 24)
                    })
                    .map(|(i, _)| i)
                    .collect();
                if matches.len() == 1 {
                    hit = Some(matches[0]);
                    truncated_matches += 1;
                }
            }
        }

        if let Some(mi) = hit {
            let m = &mut media[mi];
            if m.sidecar.is_none() {
                m.sidecar = Some(si);
                m.cross_part = m.file.archive_id != sc.file.archive_id;
                if m.cross_part {
                    cross_part_pairs += 1;
                }
                matched_sidecars[si] = true;
            }
        }
    }

    // ---- Pass D: edited copies. "X-edited.jpg" (suffix may be localized) shares
    // the original's sidecar; prefer-edited policy applies at display/export.
    let mut edited_links: Vec<(usize, usize)> = Vec::new(); // (edited_idx, original_idx)
    for i in 0..media.len() {
        if media[i].sidecar.is_some() {
            continue;
        }
        let stem = stem_of(&media[i].leaf).to_string();
        let ext = media[i].leaf.rsplit('.').next().unwrap_or("").to_string();
        // Only suffixes Google Photos actually emits (localized "-edited").
        // A generic "-word" rule would steal unrelated photos' metadata
        // whenever their own sidecar is missing.
        const EDITED_SUFFIXES: &[&str] = &[
            "edited", "bearbeitet", "modifié", "modifie", "editado", "modificato",
            "bewerkt", "redigerad", "redigeret", "muokattu", "upravené", "upraveno",
            "edytowane", "編集済み", "编辑", "편집됨", "düzenlendi",
        ];
        let candidates: Vec<String> = match stem.rfind('-') {
            Some(pos) => {
                let suffix = stem[pos + 1..].to_lowercase();
                if EDITED_SUFFIXES.contains(&suffix.as_str()) {
                    vec![stem[..pos].to_string()]
                } else {
                    vec![]
                }
            }
            None => vec![],
        };
        for base in candidates {
            let key = (media[i].folder.clone(), format!("{base}.{ext}"));
            if let Some(list) = by_folder_leaf.get(&key) {
                if let Some(&oi) = list.first() {
                    if media[oi].sidecar.is_some() {
                        edited_links.push((i, oi));
                        break;
                    }
                }
            }
        }
    }
    for (ei, oi) in &edited_links {
        media[*ei].is_edited = true;
        media[*ei].original_idx = Some(*oi);
        // Share the original's sidecar-derived metadata.
        if let Some(si) = media[*oi].sidecar {
            media[*ei].sidecar = Some(si);
        }
    }

    // ---- Pass E: motion-photo components. A video with no sidecar whose stem
    // matches a still image in the same folder is that still's motion part.
    let mut motion_pairs = 0u64;
    for i in 0..media.len() {
        if !media[i].is_video || media[i].sidecar.is_some() {
            continue;
        }
        let stem = stem_of(&media[i].leaf).to_string();
        let key = (media[i].folder.clone(), stem);
        if let Some(list) = by_folder_stem.get(&key) {
            if let Some(&still) = list.iter().find(|&&j| j != i && !media[j].is_video) {
                media[still].motion_partner = Some(media[i].file.file_id);
                media[i].suppressed = true;
                motion_pairs += 1;
            }
        }
    }

    // ---- Pass F: resolve metadata + date fallback chain.
    let total_media = media.len() as u64;
    let mut exif_reads = 0u64;
    for i in 0..media.len() {
        if i % 100 == 0 {
            rep.send(
                "photos",
                &svc.display_name,
                i as u64,
                total_media,
                &format!("Resolving dates {i}/{total_media}"),
            );
        }
        let (sidecar_idx, is_video, suppressed) =
            (media[i].sidecar, media[i].is_video, media[i].suppressed);
        if let Some(si) = sidecar_idx {
            let d = sidecars[si].data.clone();
            let m = &mut media[i];
            m.taken_at = d.taken_at;
            m.taken_src = "sidecar";
            m.lat = d.lat;
            m.lon = d.lon;
            m.alt = d.alt;
            m.description = d.description;
            m.favorited = d.favorited;
            continue;
        }
        if suppressed {
            continue;
        }
        // EXIF fallback (images only; bounded read).
        if !is_video && media[i].file.size < 64 * 1024 * 1024 {
            if let Ok(src) = pool.get(media[i].file.archive_id) {
                let head = {
                    let mut guard = src.lock().unwrap();
                    guard.read_head(&media[i].file.path, 512 * 1024).ok()
                };
                if let Some(bytes) = head {
                    exif_reads += 1;
                    if let Some((ts, w, h)) = exif_taken_at(&bytes) {
                        let m = &mut media[i];
                        m.taken_at = Some(ts);
                        m.taken_src = "exif";
                        m.width = w;
                        m.height = h;
                        continue;
                    }
                }
            }
        }
        // Filename pattern fallback.
        if let Some(ts) = util::date_from_filename(&media[i].leaf) {
            media[i].taken_at = Some(ts);
            media[i].taken_src = "filename";
            continue;
        }
        // Archive mtime fallback. Zip DOS-epoch placeholders (1980) don't count.
        if let Some(ts) = media[i].file.mtime.filter(|&t| t > 631_152_000) {
            media[i].taken_at = Some(ts);
            media[i].taken_src = "mtime";
        }
    }

    // ---- Pass G: dedupe album-folder copies against timeline copies.
    // Key on (leaf, size); primary = the copy in a non-album folder if any.
    let mut primary_of: HashMap<(String, i64), usize> = HashMap::new();
    for (i, m) in media.iter().enumerate() {
        if m.suppressed {
            continue;
        }
        let key = (m.leaf.clone(), m.file.size);
        let is_album_copy = album_meta.contains_key(&m.folder);
        match primary_of.get(&key) {
            None => {
                primary_of.insert(key, i);
            }
            Some(&existing) => {
                let existing_is_album = album_meta.contains_key(&media[existing].folder);
                if existing_is_album && !is_album_copy {
                    primary_of.insert(key, i);
                }
            }
        }
    }
    for i in 0..media.len() {
        if media[i].suppressed {
            continue;
        }
        let key = (media[i].leaf.clone(), media[i].file.size);
        if let Some(&pi) = primary_of.get(&key) {
            if pi != i {
                media[i].dup_of = Some(pi);
                media[i].suppressed = true;
            }
        }
    }

    // ---- Write to the index.
    rep.send("photos", &svc.display_name, total_media, total_media, "Writing index…");
    let tx = conn.transaction()?;
    let mut media_row_ids: Vec<Option<i64>> = vec![None; media.len()];
    {
        let mut ins = tx.prepare(
            "INSERT INTO media(file_id, file_name, taken_at, taken_src, lat, lon, alt,
                description, favorited, is_edited, sidecar_file_id, motion_partner_file_id,
                is_video, width, height, mime)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        )?;
        for (i, m) in media.iter().enumerate() {
            if m.suppressed {
                continue;
            }
            ins.execute(params![
                m.file.file_id,
                m.leaf,
                m.taken_at,
                m.taken_src,
                m.lat,
                m.lon,
                m.alt,
                m.description,
                m.favorited as i64,
                m.is_edited as i64,
                m.sidecar.map(|si| sidecars[si].file.file_id),
                m.motion_partner,
                m.is_video as i64,
                m.width,
                m.height,
                mime_for(&m.leaf),
            ])?;
            media_row_ids[i] = Some(tx.last_insert_rowid());
        }
    }
    // Edited/original cross-links.
    for (ei, oi) in &edited_links {
        if let (Some(eid), Some(oid)) = (media_row_ids[*ei], media_row_ids[*oi]) {
            tx.execute(
                "UPDATE media SET original_media_id = ?2 WHERE id = ?1",
                params![eid, oid],
            )?;
            tx.execute(
                "UPDATE media SET edited_media_id = ?2 WHERE id = ?1",
                params![oid, eid],
            )?;
        }
    }
    // Albums. When a folder holds several album definitions (name collisions),
    // the folder's media is attributed to the first; the rest are listed empty.
    let mut album_count = 0;
    for (folder, defs) in &album_meta {
        for (di, (title, meta_fid)) in defs.iter().enumerate() {
            tx.execute(
                "INSERT INTO albums(title, folder_path, meta_file_id) VALUES (?1, ?2, ?3)",
                params![title, format!("{root}/{folder}"), meta_fid],
            )?;
            let album_id = tx.last_insert_rowid();
            album_count += 1;
            if di > 0 {
                continue;
            }
            for (i, m) in media.iter().enumerate() {
                if &m.folder == folder {
                    // Point at the primary row when this copy was deduped.
                    let target = m
                        .dup_of
                        .and_then(|pi| media_row_ids[pi])
                        .or(media_row_ids[i]);
                    if let Some(mid) = target {
                        tx.execute(
                            "INSERT OR IGNORE INTO album_media(album_id, media_id) VALUES (?1, ?2)",
                            params![album_id, mid],
                        )?;
                    }
                }
            }
        }
    }
    tx.commit()?;

    // ---- Stats + health.
    let shown: Vec<&MediaEntry> = media.iter().filter(|m| !m.suppressed).collect();
    let item_count = shown.len() as i64;
    let total_size: i64 = shown.iter().map(|m| m.file.size).sum();
    let dates: Vec<i64> = shown.iter().filter_map(|m| m.taken_at).collect();
    let date_min = dates.iter().min().copied();
    let date_max = dates.iter().max().copied();
    set_service_stats(conn, svc.service_id, item_count, total_size, date_min, date_max)?;

    let missing_sidecar = shown.iter().filter(|m| m.taken_src != "sidecar").count();
    let from_exif = shown.iter().filter(|m| m.taken_src == "exif").count();
    let from_name = shown.iter().filter(|m| m.taken_src == "filename").count();
    let from_mtime = shown.iter().filter(|m| m.taken_src == "mtime").count();
    let dateless = shown.iter().filter(|m| m.taken_at.is_none()).count();
    let videos = shown.iter().filter(|m| m.is_video).count();
    let unmatched_sidecars = matched_sidecars.iter().filter(|&&m| !m).count();

    if missing_sidecar == 0 {
        add_health(conn, svc.service_id, note("good", "Every item has its metadata sidecar"))?;
    } else {
        add_health(
            conn,
            svc.service_id,
            note(
                "warn",
                format!(
                    "{missing_sidecar} of {item_count} items have no metadata sidecar (a known Takeout bug) — dates recovered from: EXIF {from_exif}, filename {from_name}, file-time {from_mtime}"
                ),
            ),
        )?;
    }
    if dateless > 0 {
        add_health(conn, svc.service_id, note("warn", format!("{dateless} items have no date at all")))?;
    }
    if cross_part_pairs > 0 {
        add_health(
            conn,
            svc.service_id,
            note("info", format!("{cross_part_pairs} sidecar pairs span archive parts")),
        )?;
    }
    if truncated_matches > 0 {
        add_health(
            conn,
            svc.service_id,
            note("info", format!("{truncated_matches} truncated sidecar names recovered")),
        )?;
    }
    if album_count > 0 {
        add_health(conn, svc.service_id, note("info", format!("{album_count} albums")))?;
    }
    if videos > 0 {
        add_health(conn, svc.service_id, note("info", format!("{videos} videos")))?;
    }
    if motion_pairs > 0 {
        add_health(
            conn,
            svc.service_id,
            note("info", format!("{motion_pairs} motion-photo videos stacked with their stills")),
        )?;
    }
    if unmatched_sidecars > 0 {
        add_health(
            conn,
            svc.service_id,
            note("info", format!("{unmatched_sidecars} sidecar files matched no media (may pair with a missing part)")),
        )?;
    }
    tracing::info!(
        "photos: {item_count} items, {} sidecar-matched, {exif_reads} EXIF reads, {cross_part_pairs} cross-part, {truncated_matches} truncated-name matches",
        item_count as usize - missing_sidecar
    );
    Ok(())
}

/// Extract DateTimeOriginal (or CreateDate) + dimensions from image bytes.
fn exif_taken_at(bytes: &[u8]) -> Option<(i64, Option<i64>, Option<i64>)> {
    let mut cursor = std::io::Cursor::new(bytes);
    let reader = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let get_str = |tag: exif::Tag| -> Option<String> {
        reader
            .get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().to_string())
    };
    let ts = get_str(exif::Tag::DateTimeOriginal)
        .or_else(|| get_str(exif::Tag::DateTimeDigitized))
        .or_else(|| get_str(exif::Tag::DateTime))
        .and_then(|s| util::parse_exif_datetime(&s))?;
    let dim = |tag: exif::Tag| -> Option<i64> {
        reader
            .get_field(tag, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
            .map(|v| v as i64)
    };
    let w = dim(exif::Tag::PixelXDimension);
    let h = dim(exif::Tag::PixelYDimension);
    Some((ts, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplemental_stripping() {
        assert_eq!(
            strip_supplemental("IMG_1234.jpg.supplemental-metadata"),
            Some("IMG_1234.jpg".into())
        );
        assert_eq!(
            strip_supplemental("IMG_1234.jpg.supplemental-metadat"),
            Some("IMG_1234.jpg".into())
        );
        assert_eq!(
            strip_supplemental("IMG_1234.jpg.suppl"),
            Some("IMG_1234.jpg".into())
        );
        assert_eq!(
            strip_supplemental("IMG_1234.jpg.su"),
            Some("IMG_1234.jpg".into())
        );
        assert_eq!(strip_supplemental("IMG_1234.jpg"), None);
        assert_eq!(strip_supplemental("IMG_1234"), None);
    }

    #[test]
    fn paren_moves() {
        assert_eq!(
            move_paren_number("IMG_1234.jpg(1)"),
            Some("IMG_1234(1).jpg".into())
        );
        assert_eq!(move_paren_number("IMG_1234.jpg"), None);
    }
}
