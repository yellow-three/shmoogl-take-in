//! Photo export: YYYY/MM tree with EXIF written INTO the files from the
//! sidecar metadata (DateTimeOriginal, GPS, description) via little_exif,
//! falling back to an exiftool sidecar binary for videos and formats
//! little_exif can't write. Edited/original policy is the one allowed knob.

use super::{ExportConfig, ExportCtx, Section};
use anyhow::{Context, Result};
use chrono::TimeZone;
use little_exif::exif_tag::ExifTag;
use little_exif::filetype::FileExtension;
use little_exif::metadata::Metadata;
use rusqlite::params;
use std::path::{Path, PathBuf};

struct Row {
    media_id: i64,
    archive_id: i64,
    entry_path: String,
    file_name: String,
    taken_at: Option<i64>,
    taken_src: String,
    lat: Option<f64>,
    lon: Option<f64>,
    description: Option<String>,
    is_video: bool,
    is_edited: bool,
    original_id: Option<i64>,
    edited_id: Option<i64>,
}

pub fn export(ctx: &ExportCtx, cfg: &ExportConfig) -> Result<Section> {
    let mut section = Section {
        name: "Photos".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Photos");
    std::fs::create_dir_all(&root)?;

    let rows: Vec<Row> = {
        let mut stmt = ctx.conn.prepare(
            "SELECT m.id, f.archive_id, f.entry_path, m.file_name, m.taken_at, m.taken_src,
                    m.lat, m.lon, m.description, m.is_video, m.is_edited,
                    m.original_media_id, m.edited_media_id
             FROM media m JOIN files f ON f.id = m.file_id",
        )?;
        let r = stmt.query_map([], |r| {
            Ok(Row {
                media_id: r.get(0)?,
                archive_id: r.get(1)?,
                entry_path: r.get(2)?,
                file_name: r.get(3)?,
                taken_at: r.get(4)?,
                taken_src: r.get(5)?,
                lat: r.get(6)?,
                lon: r.get(7)?,
                description: r.get(8)?,
                is_video: r.get::<_, i64>(9)? != 0,
                is_edited: r.get::<_, i64>(10)? != 0,
                original_id: r.get(11)?,
                edited_id: r.get(12)?,
            })
        })?;
        r.collect::<std::result::Result<_, _>>()?
    };

    let total = rows.len() as u64;
    let mut exiftool_batch: Vec<(PathBuf, Option<i64>, Option<f64>, Option<f64>, Option<String>)> =
        Vec::new();

    // Two passes: preferred copies first, recording which of them couldn't be
    // read, so the second pass can promote the twin instead of losing the
    // photo entirely.
    let mut failed_ids: std::collections::HashSet<i64> = Default::default();
    let prefers_this = |row: &Row| {
        if cfg.photos_prefer_edited {
            // Preferred copy: the edited one when a pair exists.
            !(row.edited_id.is_some())
        } else {
            !(row.is_edited && row.original_id.is_some())
        }
    };
    let ordered: Vec<&Row> = rows
        .iter()
        .filter(|r| prefers_this(r))
        .chain(rows.iter().filter(|r| !prefers_this(r)))
        .collect();

    for (i, row) in ordered.iter().enumerate() {
        let row = *row;
        if i % 20 == 0 {
            ctx.rep.send(
                "export",
                "Photos",
                i as u64,
                total,
                &format!("Photos {i}/{total}"),
            );
        }
        // Edited/original policy: the non-preferred twin goes to a subfolder
        // when keep-both is on, is skipped otherwise — unless its preferred
        // twin failed to read, in which case it's promoted to the main copy.
        let is_preferred = prefers_this(row);
        let twin_failed = row
            .edited_id
            .filter(|id| failed_ids.contains(id))
            .or(row.original_id.filter(|id| failed_ids.contains(id)))
            .is_some();
        let to_subfolder = !is_preferred && !twin_failed && cfg.photos_keep_originals;
        if !is_preferred && !twin_failed && !cfg.photos_keep_originals {
            section.skipped += 1;
            continue;
        }
        let subfolder_name = if cfg.photos_prefer_edited { "originals" } else { "edited" };

        // Destination: Photos/YYYY/MM/name (undated → Photos/undated/)
        let sub = match row.taken_at {
            Some(ts) => {
                let dt = chrono::Utc.timestamp_opt(ts, 0).single();
                match dt {
                    Some(d) => d.format("%Y/%m").to_string(),
                    None => "undated".into(),
                }
            }
            None => "undated".into(),
        };
        let dir = if to_subfolder {
            root.join(&sub).join(subfolder_name)
        } else {
            root.join(&sub)
        };
        std::fs::create_dir_all(&dir)?;
        let safe_name = crate::util::safe_filename(&row.file_name);
        let mut dest_path = dir.join(&safe_name);
        // Collision: append the media id.
        if dest_path.exists() {
            let (stem, ext) = match safe_name.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (safe_name.clone(), String::new()),
            };
            dest_path = dir.join(format!("{stem}_{}{ext}", row.media_id));
        }

        // Copy bytes out of the archive.
        let bytes = {
            let src = ctx.pool.get(row.archive_id)?;
            let mut guard = src.lock().unwrap();
            match guard.read_all(&row.entry_path) {
                Ok(b) => b,
                Err(e) => {
                    section.skipped += 1;
                    section
                        .notes
                        .push(format!("{}: read failed ({e})", row.file_name));
                    failed_ids.insert(row.media_id);
                    continue;
                }
            }
        };
        std::fs::write(&dest_path, &bytes)
            .with_context(|| format!("writing {}", dest_path.display()))?;

        // EXIF repair — only when we actually have sidecar-authoritative data.
        let needs_exif = row.taken_src == "sidecar" || row.lat.is_some() || row.description.is_some();
        if needs_exif {
            if row.is_video {
                exiftool_batch.push((
                    dest_path.clone(),
                    row.taken_at,
                    row.lat,
                    row.lon,
                    row.description.clone(),
                ));
            } else {
                match write_exif_little(
                    &dest_path,
                    row.taken_at,
                    row.lat,
                    row.lon,
                    row.description.as_deref(),
                ) {
                    Ok(()) => {}
                    Err(e) => {
                        // Fall back to exiftool for formats little_exif can't do.
                        tracing::debug!("little_exif failed for {}: {e:#}", dest_path.display());
                        exiftool_batch.push((
                            dest_path.clone(),
                            row.taken_at,
                            row.lat,
                            row.lon,
                            row.description.clone(),
                        ));
                    }
                }
            }
        }
        section.written += 1;
    }

    // exiftool pass for videos + fallbacks.
    if !exiftool_batch.is_empty() {
        match &ctx.exiftool {
            Some(tool) => {
                ctx.rep.send(
                    "export",
                    "Photos",
                    total,
                    total,
                    &format!("Writing video metadata ({} files via exiftool)…", exiftool_batch.len()),
                );
                let mut fixed = 0;
                for (path, ts, lat, lon, desc) in &exiftool_batch {
                    if run_exiftool(tool, path, *ts, *lat, *lon, desc.as_deref()).is_ok() {
                        fixed += 1;
                    }
                }
                section.notes.push(format!(
                    "{fixed}/{} video/RAW files got metadata via exiftool",
                    exiftool_batch.len()
                ));
            }
            None => {
                section.notes.push(format!(
                    "{} video/RAW files kept original metadata (exiftool not bundled — dates still correct in the folder structure)",
                    exiftool_batch.len()
                ));
            }
        }
    }
    ctx.rep.send("export", "Photos", total, total, "Photos done");
    Ok(section)
}

fn file_ext_of(path: &Path) -> Option<FileExtension> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => FileExtension::JPEG,
        "png" => FileExtension::PNG {
            as_zTXt_chunk: false,
        },
        "tif" | "tiff" => FileExtension::TIFF,
        "webp" => FileExtension::WEBP,
        "heic" | "heif" => FileExtension::HEIF,
        "jxl" => FileExtension::JXL,
        _ => return None,
    })
}

fn write_exif_little(
    path: &Path,
    taken_at: Option<i64>,
    lat: Option<f64>,
    lon: Option<f64>,
    description: Option<&str>,
) -> Result<()> {
    let Some(_ext) = file_ext_of(path) else {
        anyhow::bail!("unsupported for little_exif");
    };
    // If the file HAS metadata that little_exif can't parse, bail to the
    // exiftool fallback rather than silently rebuilding from empty (that
    // would wipe orientation, camera info and any original GPS).
    let mut meta = Metadata::new_from_path(path)
        .map_err(|e| anyhow::anyhow!("little_exif can't read existing metadata: {e:?}"))?;

    if let Some(ts) = taken_at {
        if let Some(dt) = chrono::Utc.timestamp_opt(ts, 0).single() {
            let s = dt.format("%Y:%m:%d %H:%M:%S").to_string();
            meta.set_tag(ExifTag::DateTimeOriginal(s.clone()));
            meta.set_tag(ExifTag::CreateDate(s));
        }
    }
    if let (Some(la), Some(lo)) = (lat, lon) {
        meta.set_tag(ExifTag::GPSLatitude(to_dms(la.abs())));
        meta.set_tag(ExifTag::GPSLatitudeRef(
            if la >= 0.0 { "N" } else { "S" }.to_string(),
        ));
        meta.set_tag(ExifTag::GPSLongitude(to_dms(lo.abs())));
        meta.set_tag(ExifTag::GPSLongitudeRef(
            if lo >= 0.0 { "E" } else { "W" }.to_string(),
        ));
    }
    if let Some(d) = description {
        meta.set_tag(ExifTag::ImageDescription(d.to_string()));
    }
    meta.write_to_file(path)
        .map_err(|e| anyhow::anyhow!("little_exif write: {e:?}"))?;
    Ok(())
}

fn to_dms(v: f64) -> Vec<little_exif::rational::uR64> {
    let deg = v.floor();
    let min_f = (v - deg) * 60.0;
    let min = min_f.floor();
    let sec = (min_f - min) * 60.0;
    vec![
        little_exif::rational::uR64 {
            nominator: deg as u32,
            denominator: 1,
        },
        little_exif::rational::uR64 {
            nominator: min as u32,
            denominator: 1,
        },
        little_exif::rational::uR64 {
            nominator: (sec * 1000.0) as u32,
            denominator: 1000,
        },
    ]
}

fn run_exiftool(
    tool: &Path,
    file: &Path,
    ts: Option<i64>,
    lat: Option<f64>,
    lon: Option<f64>,
    desc: Option<&str>,
) -> Result<()> {
    let mut cmd = std::process::Command::new(tool);
    cmd.arg("-overwrite_original").arg("-q").arg("-m");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    if let Some(t) = ts {
        if let Some(dt) = chrono::Utc.timestamp_opt(t, 0).single() {
            let s = dt.format("%Y:%m:%d %H:%M:%S").to_string();
            cmd.arg(format!("-DateTimeOriginal={s}"));
            cmd.arg(format!("-CreateDate={s}"));
            // QuickTime for videos:
            cmd.arg(format!("-QuickTime:CreateDate={s}"));
            cmd.arg(format!("-QuickTime:ModifyDate={s}"));
        }
    }
    if let (Some(la), Some(lo)) = (lat, lon) {
        cmd.arg(format!("-GPSLatitude={}", la.abs()));
        cmd.arg(format!("-GPSLatitudeRef={}", if la >= 0.0 { "N" } else { "S" }));
        cmd.arg(format!("-GPSLongitude={}", lo.abs()));
        cmd.arg(format!("-GPSLongitudeRef={}", if lo >= 0.0 { "E" } else { "W" }));
    }
    if let Some(d) = desc {
        cmd.arg(format!("-ImageDescription={d}"));
    }
    cmd.arg(file);
    let out = cmd.output()?;
    if !out.status.success() {
        anyhow::bail!(
            "exiftool exit {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}
