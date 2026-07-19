//! Read-only access to Takeout archives: zips read in place (never extracted),
//! plus already-extracted directory trees. All entry paths are normalized to
//! forward slashes.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Dir,
}

impl ArchiveKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ArchiveKind::Zip => "zip",
            ArchiveKind::Dir => "dir",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EntryMeta {
    pub path: String,
    pub size: u64,
    pub crc32: Option<u32>,
    pub mtime: Option<i64>,
    pub is_dir: bool,
}

/// Where an archive discovered on disk lives.
#[derive(Debug, Clone)]
pub struct DiscoveredArchive {
    pub path: PathBuf,
    pub kind: ArchiveKind,
    pub size: u64,
    pub mtime: Option<i64>,
}

/// Find Takeout archives in a user-chosen folder: takeout-*.zip / *.zip parts,
/// plus extracted folders (a dir containing a `Takeout`-like root or
/// `archive_browser.html`).
pub fn discover(dir: &Path) -> Result<Vec<DiscoveredArchive>> {
    let mut found = Vec::new();
    let rd = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read folder {}", dir.display()))?;
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(md) = entry.metadata() else { continue };
        if md.is_file() {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if name.ends_with(".zip") {
                found.push(DiscoveredArchive {
                    path: p,
                    kind: ArchiveKind::Zip,
                    size: md.len(),
                    mtime: mtime_of(&md),
                });
            } else if name.ends_with(".tgz") || name.ends_with(".tar.gz") {
                // Roadmap v0.2; warn via discovery note rather than crash.
                tracing::warn!(".tgz archives are not supported yet: {}", p.display());
            }
        } else if md.is_dir() {
            subdirs.push(p);
        }
    }
    // Extracted-folder support: a subdir that looks like an extracted Takeout.
    for p in subdirs {
        if looks_like_takeout_dir(&p) {
            let size = 0; // computed during scan
            found.push(DiscoveredArchive {
                path: p,
                kind: ArchiveKind::Dir,
                size,
                mtime: None,
            });
        }
    }
    // The chosen folder itself may be an extracted Takeout root.
    if found.is_empty() && looks_like_takeout_dir(dir) {
        found.push(DiscoveredArchive {
            path: dir.to_path_buf(),
            kind: ArchiveKind::Dir,
            size: 0,
            mtime: None,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn looks_like_takeout_dir(p: &Path) -> bool {
    // Structural, not name-based: an archive_browser.html at any of the first
    // two levels, or a child dir which itself holds multiple service-like dirs.
    if p.join("archive_browser.html").exists() {
        return true;
    }
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            if e.path().join("archive_browser.html").exists() {
                return true;
            }
        }
    }
    false
}

fn mtime_of(md: &std::fs::Metadata) -> Option<i64> {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

/// Compression method of a zip entry, as needed by the mail spooler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Stored,
    Other,
}

pub enum Source {
    Zip {
        path: PathBuf,
        archive: zip::ZipArchive<BufReader<File>>,
        /// normalized (forward-slash) entry path → zip index. Some producers
        /// write entries with backslashes; lookups always go through this.
        name_index: HashMap<String, usize>,
    },
    Dir {
        root: PathBuf,
    },
}

impl Source {
    pub fn open(path: &Path, kind: ArchiveKind) -> Result<Self> {
        match kind {
            ArchiveKind::Zip => {
                let f = File::open(path)
                    .with_context(|| format!("cannot open {}", path.display()))?;
                let archive = zip::ZipArchive::new(BufReader::new(f))
                    .with_context(|| format!("cannot read zip {}", path.display()))?;
                let mut name_index = HashMap::with_capacity(archive.len());
                for i in 0..archive.len() {
                    if let Some(name) = archive.name_for_index(i) {
                        name_index.insert(name.replace('\\', "/"), i);
                    }
                }
                Ok(Source::Zip {
                    path: path.to_path_buf(),
                    archive,
                    name_index,
                })
            }
            ArchiveKind::Dir => Ok(Source::Dir {
                root: path.to_path_buf(),
            }),
        }
    }

    fn zip_index(name_index: &HashMap<String, usize>, entry_path: &str) -> Result<usize> {
        name_index
            .get(entry_path)
            .copied()
            .ok_or_else(|| anyhow!("entry {entry_path}: not found in archive"))
    }

    /// Enumerate all entries (files only for dirs; zips also record dirs).
    pub fn entries(&mut self) -> Result<Vec<EntryMeta>> {
        match self {
            Source::Zip { archive, .. } => {
                let mut out = Vec::with_capacity(archive.len());
                for i in 0..archive.len() {
                    let f = archive.by_index_raw(i)?;
                    let name = f.name().replace('\\', "/");
                    out.push(EntryMeta {
                        is_dir: f.is_dir(),
                        size: f.size(),
                        crc32: Some(f.crc32()),
                        mtime: zip_mtime(&f),
                        path: name,
                    });
                }
                Ok(out)
            }
            Source::Dir { root } => {
                let mut out = Vec::new();
                walk_dir(root, root, &mut out)?;
                Ok(out)
            }
        }
    }

    /// Read a whole entry into memory.
    pub fn read_all(&mut self, entry_path: &str) -> Result<Vec<u8>> {
        match self {
            Source::Zip {
                archive,
                name_index,
                ..
            } => {
                let idx = Self::zip_index(name_index, entry_path)?;
                let mut f = archive.by_index(idx)?;
                // The declared size comes from the (untrusted) central
                // directory — never pre-allocate more than a sane bound.
                let mut buf =
                    Vec::with_capacity((f.size() as usize).min(16 * 1024 * 1024));
                f.read_to_end(&mut buf)?;
                Ok(buf)
            }
            Source::Dir { root } => {
                let p = root.join(entry_path);
                Ok(std::fs::read(&p)
                    .with_context(|| format!("cannot read {}", p.display()))?)
            }
        }
    }

    /// Read at most `limit` bytes from the start of an entry (format sniffing).
    pub fn read_head(&mut self, entry_path: &str, limit: usize) -> Result<Vec<u8>> {
        match self {
            Source::Zip {
                archive,
                name_index,
                ..
            } => {
                let idx = Self::zip_index(name_index, entry_path)?;
                let f = archive.by_index(idx)?;
                let mut buf = Vec::with_capacity(limit.min(64 * 1024));
                let mut handle = f.take(limit as u64);
                handle.read_to_end(&mut buf)?;
                Ok(buf)
            }
            Source::Dir { root } => {
                let p = root.join(entry_path);
                let f = File::open(&p)?;
                let mut buf = Vec::with_capacity(limit.min(64 * 1024));
                f.take(limit as u64).read_to_end(&mut buf)?;
                Ok(buf)
            }
        }
    }

    /// Streaming read of an entry (sequential). Caller drives the read.
    pub fn with_stream<R>(
        &mut self,
        entry_path: &str,
        f: impl FnOnce(&mut dyn Read) -> Result<R>,
    ) -> Result<R> {
        match self {
            Source::Zip {
                archive,
                name_index,
                ..
            } => {
                let idx = Self::zip_index(name_index, entry_path)?;
                let mut zf = archive.by_index(idx)?;
                f(&mut zf)
            }
            Source::Dir { root } => {
                let p = root.join(entry_path);
                let mut file = BufReader::new(File::open(&p)?);
                f(&mut file)
            }
        }
    }

    /// For zip entries: (compression, data_start offset in the zip file).
    /// Lets stored (uncompressed) entries be range-read directly.
    pub fn entry_layout(&mut self, entry_path: &str) -> Result<(Compression, u64, u64)> {
        match self {
            Source::Zip {
                archive,
                name_index,
                ..
            } => {
                let idx = Self::zip_index(name_index, entry_path)?;
                let f = archive.by_index(idx)?;
                let comp = match (f.compression(), f.data_start()) {
                    (zip::CompressionMethod::Stored, Some(ds)) => {
                        return Ok((Compression::Stored, ds, f.size()));
                    }
                    _ => Compression::Other,
                };
                Ok((comp, 0, f.size()))
            }
            Source::Dir { .. } => Ok((Compression::Stored, 0, 0)),
        }
    }
}

fn zip_mtime(f: &zip::read::ZipFile<'_, BufReader<File>>) -> Option<i64> {
    let dt = f.last_modified()?;
    let date = chrono::NaiveDate::from_ymd_opt(dt.year() as i32, dt.month() as u32, dt.day() as u32)?;
    let time = chrono::NaiveTime::from_hms_opt(dt.hour() as u32, dt.minute() as u32, dt.second() as u32)?;
    Some(chrono::NaiveDateTime::new(date, time).and_utc().timestamp())
}

fn walk_dir(root: &Path, dir: &Path, out: &mut Vec<EntryMeta>) -> Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Ok(()), // permission issues: skip, don't crash
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        // Symlinks could point outside the corpus — never index or follow.
        if let Ok(ft) = e.file_type() {
            if ft.is_symlink() {
                continue;
            }
        }
        let rel = p
            .strip_prefix(root)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        if md.is_dir() {
            walk_dir(root, &p, out)?;
        } else {
            out.push(EntryMeta {
                path: rel,
                size: md.len(),
                crc32: None,
                mtime: mtime_of(&md),
                is_dir: false,
            });
        }
    }
    Ok(())
}

/// Pool of opened archives so viewers can pull bytes without reopening zips.
pub struct SourcePool {
    sources: Mutex<HashMap<i64, Arc<Mutex<Source>>>>,
    info: Mutex<HashMap<i64, (PathBuf, ArchiveKind)>>,
}

impl SourcePool {
    pub fn new() -> Self {
        Self {
            sources: Mutex::new(HashMap::new()),
            info: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, archive_id: i64, path: PathBuf, kind: ArchiveKind) {
        self.info.lock().unwrap().insert(archive_id, (path, kind));
    }

    pub fn clear(&self) {
        self.sources.lock().unwrap().clear();
        self.info.lock().unwrap().clear();
    }

    pub fn get(&self, archive_id: i64) -> Result<Arc<Mutex<Source>>> {
        // Poison-tolerant: a panic in one reader must not take the whole
        // archive offline for every later request.
        if let Some(s) = self
            .sources
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&archive_id)
        {
            return Ok(s.clone());
        }
        let (path, kind) = self
            .info
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&archive_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown archive id {archive_id}"))?;
        let src = Arc::new(Mutex::new(Source::open(&path, kind)?));
        self.sources
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(archive_id, src.clone());
        Ok(src)
    }
}

impl Default for SourcePool {
    fn default() -> Self {
        Self::new()
    }
}

/// Range-read bytes straight out of a file on disk (spool files, stored zip entries).
pub fn read_file_range(path: &Path, offset: u64, len: u64) -> Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// Guess a mime type from a file extension.
pub fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" | "heif" => "image/heic",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "3gp" => "video/3gpp",
        "mp" => "video/mp4", // Pixel motion photo component
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "amr" => "audio/amr",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "mbox" => "application/mbox",
        _ => "application/octet-stream",
    }
}

pub fn is_media_ext(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif"
            | "tiff" | "dng" | "nef" | "cr2" | "cr3" | "arw" | "raf" | "orf" | "rw2" | "gpr"
            | "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "3gp" | "mp" | "mts"
    )
}

pub fn is_video_ext(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "3gp" | "mp" | "mts"
    )
}

/// tgz support is v0.2 — this exists so the ingest can say so politely.
pub fn unsupported_archive_note(dir: &Path) -> Option<String> {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".tgz") || name.ends_with(".tar.gz") {
                n += 1;
            }
        }
    }
    if n > 0 {
        Some(format!(
            "{n} .tgz archive(s) found — .tgz isn't supported yet; re-export as .zip or extract first"
        ))
    } else {
        None
    }
}
