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
/// plus extracted folders (a dir that is, or contains, an extracted Takeout
/// root). The extracted root is recognised structurally — `archive_browser.html`
/// is missing from plenty of real exports, so its presence is a bonus, not a
/// requirement.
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
    // Extracted-folder support. A child that clearly holds a Takeout service
    // (mail/contacts/calendar) means the chosen folder is just its parent, so
    // root there. Otherwise the chosen folder wins if it is itself a root:
    // scanning its service dirs as separate roots would misname every service.
    // Last, accept photos-only roots one level down (or inside an extraction
    // wrapper folder). Zips found above stay in the corpus too, so a folder
    // holding both is fully indexed.
    let mut dir_roots: Vec<PathBuf> = Vec::new();
    if looks_like_takeout_dir(dir) && has_non_media_below(dir) {
        // Unambiguous root: don't let a nested service folder (or a photos
        // year folder) be mistaken for it.
        dir_roots.push(dir.to_path_buf());
    } else {
        let child_roots: Vec<PathBuf> = subdirs
            .iter()
            .filter_map(|p| takeout_root_within(p))
            .filter(|root| has_non_media_below(root))
            .collect();
        if !child_roots.is_empty() {
            dir_roots = child_roots;
        } else if looks_like_takeout_dir(dir) {
            // Photos-only export: accept the chosen folder on its own.
            dir_roots.push(dir.to_path_buf());
        } else {
            dir_roots.extend(subdirs.iter().filter_map(|p| takeout_root_within(p)));
        }
    }
    for path in dir_roots {
        found.push(DiscoveredArchive {
            path,
            kind: ArchiveKind::Dir,
            size: 0, // computed during scan
            mtime: None,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    Ok(found)
}

/// Discovery must never walk a whole tree: everything here is a bounded peek.
const MAX_DISCOVERY_ENTRIES: usize = 256;
const MAX_SERVICE_DIRS: usize = 32;
const MAX_SIGNATURE_FILES: usize = 256;
const MAX_NESTED_DIRS: usize = 8;

/// `p` itself is an extracted Takeout root, or holds one directly below it.
fn takeout_root_within(p: &Path) -> Option<PathBuf> {
    if looks_like_takeout_dir(p) {
        return Some(p.to_path_buf());
    }
    let rd = std::fs::read_dir(p).ok()?;
    for e in rd.flatten().take(MAX_DISCOVERY_ENTRIES) {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() && looks_like_takeout_dir(&e.path()) {
            return Some(e.path());
        }
    }
    None
}

/// Structural Takeout-root test. Names are localized per account language, so
/// the only signals used are the (optional) `archive_browser.html` marker and
/// file shapes: an export root holds at least two service folders, at least
/// one of which carries a known Takeout signature (mail/contacts/calendar file,
/// or a photo/video with a JSON sidecar).
fn looks_like_takeout_dir(p: &Path) -> bool {
    if p.join("archive_browser.html").exists() {
        return true;
    }
    let Ok(rd) = std::fs::read_dir(p) else {
        return false;
    };
    let mut service_dirs = Vec::new();
    for e in rd.flatten().take(MAX_DISCOVERY_ENTRIES) {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            service_dirs.push(e.path());
            if service_dirs.len() >= MAX_SERVICE_DIRS {
                break;
            }
        }
    }
    if service_dirs.len() < 2 {
        return false;
    }
    service_dirs
        .iter()
        .any(|d| has_direct_signature(d) || has_nested_photo_signature(d))
}

/// Signature files directly inside a service folder. `non_media` also accepts
/// mail/contacts/calendar files; the nested photo check below must not, or a
/// wrapper folder holding `Takeout/Mail/` would look like a root itself.
fn has_signature(dir: &Path, non_media: bool) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut media = Vec::new();
    let mut jsons = Vec::new();
    for (i, e) in rd.flatten().enumerate() {
        if i >= MAX_SIGNATURE_FILES {
            break;
        }
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if non_media {
            match name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("") {
                "mbox" | "vcf" | "ics" => return true,
                _ => {}
            }
        }
        if is_media_ext(&name) {
            media.push(name);
        } else if name.ends_with(".json") {
            jsons.push(name);
        }
    }
    media_has_json_sidecar(&media, &jsons)
}

fn has_direct_signature(dir: &Path) -> bool {
    has_signature(dir, true)
}

/// Photos nest media under year folders, so one bounded level deeper.
fn has_nested_photo_signature(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut checked = 0;
    for e in rd.flatten() {
        if checked >= MAX_NESTED_DIRS {
            break;
        }
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        checked += 1;
        if has_signature(&e.path(), false) {
            return true;
        }
    }
    false
}

/// A folder clearly *is* a Takeout root when one of its service dirs holds a
/// non-photo signature directly. Used to prefer `Takeout/` over the folder
/// above it (e.g. a home dir that also contains photo backups with sidecars).
fn has_non_media_below(p: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(p) else {
        return false;
    };
    for (i, e) in rd.flatten().enumerate() {
        if i >= MAX_SERVICE_DIRS {
            break;
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() && has_non_media_file(&e.path()) {
            return true;
        }
    }
    false
}

fn has_non_media_file(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for (i, e) in rd.flatten().enumerate() {
        if i >= MAX_SIGNATURE_FILES {
            break;
        }
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if matches!(
            name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or(""),
            "mbox" | "vcf" | "ics"
        ) {
            return true;
        }
    }
    false
}

fn media_has_json_sidecar(media: &[String], jsons: &[String]) -> bool {
    media.iter().any(|m| {
        let stem = m.rsplit_once('.').map(|(s, _)| s).unwrap_or(m);
        jsons.iter().any(|j| {
            // IMG_1.jpg.json, IMG_1.jpg.supplemental-metadata.json, IMG_1.json,
            // and the truncated sidecar names Google ships after ~46 chars.
            j == &format!("{m}.json")
                || j == &format!("{stem}.json")
                || j.starts_with(&format!("{m}."))
        })
    })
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
        /// Base folder entry paths are relative to: the parent of the extracted
        /// Takeout root, so entries keep the same `Takeout/<Service>/…` shape
        /// they have inside a zip.
        root: PathBuf,
        /// The extracted Takeout root itself; enumeration starts here.
        start: PathBuf,
    },
}

/// Base folder a Dir archive's entry paths are relative to.
fn dir_entry_base(archive_root: &Path) -> &Path {
    archive_root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// On-disk path of an entry inside an extracted-dir archive.
pub fn dir_entry_path(archive_root: &Path, entry_path: &str) -> PathBuf {
    dir_entry_base(archive_root).join(entry_path)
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
                root: dir_entry_base(path).to_path_buf(),
                start: path.to_path_buf(),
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
            Source::Dir { root, start } => {
                let mut out = Vec::new();
                walk_dir(root, start, &mut out)?;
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
            Source::Dir { root, .. } => {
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
            Source::Dir { root, .. } => {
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
            Source::Dir { root, .. } => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn entry_paths(archive: &Path, kind: ArchiveKind) -> Vec<String> {
        let mut src = Source::open(archive, kind).unwrap();
        let mut paths: Vec<String> = src
            .entries()
            .unwrap()
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path)
            .collect();
        paths.sort();
        paths
    }

    /// Small synthetic export: one mail and one contacts service.
    fn english_export(root: &Path) {
        write(
            &root.join("Takeout/Mail/All mail.mbox"),
            b"From a@example.com Thu Jan 01 00:00:00 2015\r\nSubject: Hi\r\n\r\nBody\r\n",
        );
        write(
            &root.join("Takeout/Contacts/contacts.vcf"),
            b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Test Person\r\nEND:VCARD\r\n",
        );
    }

    #[test]
    fn detects_parent_of_takeout_without_archive_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        english_export(&export);

        let found = discover(&export).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].kind, ArchiveKind::Dir);
        assert_eq!(found[0].path, export.join("Takeout"));
    }

    #[test]
    fn detects_takeout_folder_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        english_export(&export);

        let found = discover(&export.join("Takeout")).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].kind, ArchiveKind::Dir);
        assert_eq!(found[0].path, export.join("Takeout"));
    }

    #[test]
    fn turkish_names_and_photo_sidecars_are_structural() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        write(
            &export.join("Takeout/Posta/All mail.mbox"),
            b"From a@example.com Thu Jan 01 00:00:00 2015\r\n\r\nBody\r\n",
        );
        write(
            &export.join("Takeout/Kişiler/contacts.vcf"),
            b"BEGIN:VCARD\r\nEND:VCARD\r\n",
        );
        write(
            &export.join("Takeout/Google Fotoğraflar/2020/IMG_1.jpg"),
            b"\xff\xd8\xff\xe0",
        );
        write(
            &export.join("Takeout/Google Fotoğraflar/2020/IMG_1.jpg.json"),
            b"{\"photoTakenTime\":{\"timestamp\":\"1577836800\"}}",
        );

        let found = discover(&export).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].path, export.join("Takeout"));
    }

    #[test]
    fn photos_nested_in_year_folders_are_a_signature() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        write(
            &export.join("Takeout/Google Fotoğraflar/2020/IMG_1.jpg"),
            b"\xff\xd8\xff\xe0",
        );
        write(
            &export.join("Takeout/Google Fotoğraflar/2020/IMG_1.jpg.supplemental-metadata.json"),
            b"{\"photoTakenTime\":{\"timestamp\":\"1577836800\"}}",
        );
        write(&export.join("Takeout/Drive/notes.txt"), b"hello");

        let found = discover(&export).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].path, export.join("Takeout"));
    }

    #[test]
    fn dir_entry_paths_keep_zip_shape_with_or_without_archive_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().join("plain");
        let marked = tmp.path().join("marked");
        english_export(&plain);
        english_export(&marked);
        write(
            &marked.join("Takeout/archive_browser.html"),
            b"<html></html>",
        );

        let plain_paths = entry_paths(&plain.join("Takeout"), ArchiveKind::Dir);
        let marked_paths = entry_paths(&marked.join("Takeout"), ArchiveKind::Dir);

        let expected = vec![
            "Takeout/Contacts/contacts.vcf".to_string(),
            "Takeout/Mail/All mail.mbox".to_string(),
        ];
        assert_eq!(plain_paths, expected);
        let marked_service: Vec<&String> = marked_paths
            .iter()
            .filter(|p| !p.ends_with("archive_browser.html"))
            .collect();
        assert_eq!(marked_service, plain_paths.iter().collect::<Vec<_>>());
    }

    #[test]
    fn extracted_entry_paths_match_a_zip_of_the_same_export() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        english_export(&export);
        let zip_path = tmp.path().join("takeout-20240101T000000Z-001.zip");
        {
            use std::io::Write;
            let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for rel in [
                "Takeout/Mail/All mail.mbox",
                "Takeout/Contacts/contacts.vcf",
            ] {
                w.start_file(rel, opts).unwrap();
                w.write_all(b"data").unwrap();
            }
            w.finish().unwrap();
        }

        let found = discover(tmp.path()).unwrap();

        assert_eq!(found.len(), 2, "found: {found:?}");
        let zip = found.iter().find(|a| a.kind == ArchiveKind::Zip).unwrap();
        let dir = found.iter().find(|a| a.kind == ArchiveKind::Dir).unwrap();
        assert_eq!(
            entry_paths(&zip.path, ArchiveKind::Zip),
            entry_paths(&dir.path, ArchiveKind::Dir)
        );
    }

    #[test]
    fn parent_with_other_folders_roots_at_takeout_not_at_the_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let export = tmp.path().join("export");
        english_export(&export);
        write(&export.join("Documents/notes.txt"), b"hello");
        write(&export.join("Pictures/IMG_1.jpg"), b"\xff\xd8");

        let found = discover(&export).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].path, export.join("Takeout"));
    }

    #[test]
    fn home_folder_with_a_takeout_export_roots_at_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        english_export(&home);
        // A phone-photo backup also lives here; its sidecars must not make the
        // whole home dir look like a Takeout root.
        write(&home.join("Pictures/IMG_9.jpg"), b"\xff\xd8");
        write(&home.join("Pictures/IMG_9.jpg.json"), b"{}");

        let found = discover(&home).unwrap();

        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].path, home.join("Takeout"));
    }

    #[test]
    fn plain_home_folder_is_not_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        write(&home.join("Documents/notes.txt"), b"hello");
        write(&home.join("Pictures/IMG_1.jpg"), b"\xff\xd8");
        write(&home.join("Pictures/Trip/IMG_2.jpg"), b"\xff\xd8");
        write(&home.join("Downloads/report.pdf"), b"%PDF");

        assert!(discover(&home).unwrap().is_empty());
    }

    #[test]
    fn folder_with_zips_still_returns_zips() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("zips");
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("takeout-20240101T000000Z-001.zip"),
            b"not a real zip",
        )
        .unwrap();

        let found = discover(&src).unwrap();

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, ArchiveKind::Zip);
    }
}
