//! Locating the exiftool binary across platforms.
//!
//! Windows builds bundle `binaries/exiftool.exe`; on Linux/macOS nothing is
//! bundled, so an `exiftool` installed via the system package manager is used
//! when available. The export code treats `None` as "skip video/RAW metadata"
//! and still writes correct dates into the folder structure.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Name of the exiftool executable on this platform.
pub fn exiftool_exe() -> &'static str {
    if cfg!(windows) {
        "exiftool.exe"
    } else {
        "exiftool"
    }
}

/// First existing `candidates` entry wins; otherwise look for `exiftool` on
/// `path_env` (searched manually, empty entries skipped). `None` means there
/// is no usable exiftool.
pub fn resolve_exiftool(candidates: &[PathBuf], path_env: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(found) = candidates.iter().find(|p| p.is_file()) {
        return Some(found.clone());
    }
    let exe = exiftool_exe();
    std::env::split_paths(path_env?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(exe))
        .find(|p| is_filesystem_executable(p))
}

fn is_filesystem_executable(p: &Path) -> bool {
    let Ok(md) = std::fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// Throwaway directory under the system temp dir (no extra crate needed).
    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new(label: &str) -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "takein-exiftool-{}-{}-{label}",
                std::process::id(),
                n
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TmpDir(dir)
        }

        fn file(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, b"#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            }
            p
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn explicit_candidate_wins() {
        let tmp = TmpDir::new("candidate");
        let bundled = tmp.file(exiftool_exe());
        let on_path_dir = TmpDir::new("path-dir");
        on_path_dir.file(exiftool_exe());
        let candidates = vec![PathBuf::from("/does/not/exist"), bundled.clone()];
        let resolved = resolve_exiftool(&candidates, Some(on_path_dir.0.as_os_str()));
        assert_eq!(resolved, Some(bundled));
    }

    #[test]
    fn falls_back_to_path_when_not_bundled() {
        let on_path_dir = TmpDir::new("path-only");
        let tool = on_path_dir.file(exiftool_exe());
        let candidates = vec![
            PathBuf::from("/does/not/exist"),
            PathBuf::from("/also/missing"),
        ];
        let resolved = resolve_exiftool(&candidates, Some(on_path_dir.0.as_os_str()));
        assert_eq!(resolved, Some(tool));
    }

    #[test]
    fn skips_empty_path_entries_and_missing_tool() {
        // Empty PATH entries must not resolve to the current directory.
        let empty = std::ffi::OsString::new();
        assert_eq!(resolve_exiftool(&[], Some(&empty)), None);
        let bogus = std::ffi::OsString::from("/does/not/exist");
        assert_eq!(resolve_exiftool(&[], Some(&bogus)), None);
        // No PATH at all (Windows callers pass None) -> None.
        assert_eq!(resolve_exiftool(&[], None), None);
    }

    #[cfg(unix)]
    #[test]
    fn path_lookup_requires_executable_file() {
        let dir = TmpDir::new("non-exec");
        let p = dir.0.join(exiftool_exe());
        fs::write(&p, b"not executable").unwrap();
        assert_eq!(resolve_exiftool(&[], Some(dir.0.as_os_str())), None);
    }
}
