//! Portable Crash-Recovery Autosave (`micropdf_recovery/`).
//!
//! - Portable-first: stores snapshots in `<exe_dir>/micropdf_recovery/` (falling back to
//!   the OS config folder only if the executable directory is read-only).
//! - Zero idle RAM: allocates nothing when no tab has unsaved edits.
//! - Atomic writes via [`crate::engine::PdfEngine::write_atomic`] so a mid-write crash
//!   never corrupts an existing recovery snapshot.
//! - Automatically cleaned on normal save, clean tab close, and clean app exit.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Interval between background crash-recovery autosave checks (seconds).
pub const RECOVERY_INTERVAL_SECS: u64 = 60;

/// Maximum PDF payload size (64 MB) eligible for periodic crash-recovery snapshots
/// so giant 200 MB PDFs never thrash disk during editing.
pub const MAX_RECOVERY_PDF_BYTES: usize = 64 * 1024 * 1024;

/// Metadata for a single recovered unsaved document found on startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEntry {
    pub id: String,
    pub orig_path: PathBuf,
    pub doc_kind: String,
    pub tab_title: String,
    pub saved_at_unix: u64,
    pub payload_path: PathBuf,
}

/// Returns the portable crash-recovery folder (`<exe_dir>/micropdf_recovery`),
/// falling back to the OS config directory only if `<exe_dir>` is read-only.
pub fn default_recovery_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let candidate = parent.join("micropdf_recovery");
            if candidate.is_dir() || is_dir_writable(parent) {
                return candidate;
            }
        }
    }
    if let Some(base) = os_config_base() {
        return base.join("micropdf").join("recovery");
    }
    std::env::temp_dir().join("micropdf_recovery")
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".micropdf_rec_probe_{}", std::process::id()));
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        true
    } else {
        false
    }
}

fn os_config_base() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(PathBuf::from)
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }
}

fn sanitize_id(id: &str) -> String {
    let clean: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(48)
        .collect();
    if clean.is_empty() {
        "tab_0".to_string()
    } else {
        clean
    }
}

/// Atomically writes a crash-recovery snapshot (`<id>.snap` + `<id>.meta`) into `dir`.
pub fn save_recovery_snapshot(
    dir: &Path,
    id: &str,
    orig_path: &Path,
    doc_kind: &str,
    tab_title: &str,
    payload: &[u8],
) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Failed to create recovery dir '{}'", dir.display()))?;
    let safe_id = sanitize_id(id);
    let snap_path = dir.join(format!("{safe_id}.snap"));
    let meta_path = dir.join(format!("{safe_id}.meta"));

    crate::engine::PdfEngine::write_atomic(&snap_path, payload)
        .with_context(|| format!("Failed to write recovery snapshot '{}'", snap_path.display()))?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let meta = format!(
        "id={safe_id}\norig_path={}\ndoc_kind={}\ntab_title={}\nsaved_at={now_unix}\n",
        orig_path.to_string_lossy().replace('\n', " "),
        doc_kind.replace('\n', " "),
        tab_title.replace('\n', " "),
    );
    crate::engine::PdfEngine::write_atomic(&meta_path, meta.as_bytes())
        .with_context(|| format!("Failed to write recovery metadata '{}'", meta_path.display()))?;
    Ok(())
}

/// Removes a single tab's recovery snapshot files and deletes `dir` if empty.
pub fn clear_recovery_snapshot(dir: &Path, id: &str) {
    let safe_id = sanitize_id(id);
    let _ = std::fs::remove_file(dir.join(format!("{safe_id}.snap")));
    let _ = std::fs::remove_file(dir.join(format!("{safe_id}.meta")));
    remove_dir_if_empty(dir);
}

/// Removes all recovery snapshots in `dir` and deletes `dir` if empty.
pub fn clear_all_recovery_snapshots(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if ext == "snap" || ext == "meta" {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    remove_dir_if_empty(dir);
}

fn remove_dir_if_empty(dir: &Path) {
    if let Ok(mut it) = std::fs::read_dir(dir) {
        if it.next().is_none() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

/// Scans `dir` for valid crash-recovery entries (sorted newest first).
pub fn list_recovery_entries(dir: &Path) -> Vec<RecoveryEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("meta") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut id = String::new();
        let mut orig_path = PathBuf::new();
        let mut doc_kind = String::new();
        let mut tab_title = String::new();
        let mut saved_at_unix = 0u64;
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "id" => id = v.trim().to_string(),
                    "orig_path" => orig_path = PathBuf::from(v.trim()),
                    "doc_kind" => doc_kind = v.trim().to_string(),
                    "tab_title" => tab_title = v.trim().to_string(),
                    "saved_at" => saved_at_unix = v.trim().parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        if id.is_empty() || doc_kind.is_empty() {
            continue;
        }
        let snap_path = dir.join(format!("{}.snap", sanitize_id(&id)));
        let valid_snap = std::fs::metadata(&snap_path)
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false);
        if !valid_snap {
            continue;
        }
        if tab_title.is_empty() {
            tab_title = orig_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("Recovered ({doc_kind})"));
        }
        out.push(RecoveryEntry {
            id,
            orig_path,
            doc_kind,
            tab_title,
            saved_at_unix,
            payload_path: snap_path,
        });
    }
    out.sort_by(|a, b| b.saved_at_unix.cmp(&a.saved_at_unix).then_with(|| a.id.cmp(&b.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_recovery_save_list_clear_and_orphan_skip() {
        let dir = std::env::temp_dir().join(format!("micropdf_recovery_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        save_recovery_snapshot(
            &dir,
            "tab_1",
            Path::new("/tmp/notes.md"),
            "markdown",
            "notes.md",
            b"# Unsaved draft\nHello world",
        )
        .unwrap();
        save_recovery_snapshot(
            &dir,
            "tab_2",
            Path::new("/tmp/paper.tex"),
            "latex",
            "paper.tex",
            b"\\section{Intro}",
        )
        .unwrap();

        // Write an orphan .meta with no .snap — must be ignored cleanly
        std::fs::write(dir.join("orphan.meta"), "id=orphan\ndoc_kind=pdf\n").unwrap();

        let entries = list_recovery_entries(&dir);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|e| e.id == "tab_1" && e.doc_kind == "markdown"));
        assert!(entries.iter().any(|e| e.id == "tab_2" && e.doc_kind == "latex"));

        // Clear single snapshot
        clear_recovery_snapshot(&dir, "tab_1");
        let after_one = list_recovery_entries(&dir);
        assert_eq!(after_one.len(), 1);
        assert_eq!(after_one[0].id, "tab_2");

        // Clear all removes remaining snapshots and directory
        clear_all_recovery_snapshots(&dir);
        assert!(list_recovery_entries(&dir).is_empty());
        assert!(!dir.exists(), "empty recovery directory should be cleaned up");
    }
}
