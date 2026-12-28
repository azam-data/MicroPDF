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
pub const AUTOSAVE_INTERVAL_SECS: u64 = RECOVERY_INTERVAL_SECS;

/// Maximum PDF payload size (64 MB) eligible for periodic crash-recovery snapshots
/// so giant 200 MB PDFs never thrash disk during editing.
pub const MAX_RECOVERY_PDF_BYTES: usize = 64 * 1024 * 1024;

/// Metadata for a single recovered unsaved document found on startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEntry {
    pub id: String,
    /// Session subfolder name (empty for legacy top-level entries).
    pub session_id: String,
    pub orig_path: PathBuf,
    pub doc_kind: String,
    pub tab_title: String,
    pub saved_at_unix: u64,
    pub redacted: bool,
    pub metadata_scrubbed: bool,
    pub payload_path: PathBuf,
}

/// Generates a unique per-session directory name (`session_p<pid>_<hex>`) so new sessions never
/// overwrite or delete unrecovered files from prior crashed sessions, and running windows can
/// detect and preserve each other's live crash-recovery folders.
pub fn new_session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ seq.rotate_left(17);
    format!("session_p{pid}_{mixed:016x}")
}

/// Parses the PID embedded in a `session_p<pid>_<hex>` directory name.
fn parse_session_pid(dir_name: &str) -> Option<u32> {
    let rest = dir_name.strip_prefix("session_p")?;
    let (pid_str, _) = rest.split_once('_')?;
    pid_str.parse::<u32>().ok()
}

/// Returns `true` if `pid` corresponds to a currently running OS process.
pub(crate) fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // SAFETY: `kill(pid, 0)` performs a standard POSIX existence check without delivering a signal.
        let rc = unsafe { kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM (1) means the process exists even if owned by another user.
        std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut core::ffi::c_void;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        // SAFETY: Standard Win32 handle open/close for process liveness check.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if !h.is_null() {
            unsafe { CloseHandle(h) };
            true
        } else {
            false
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// Returns `true` if `dir_name` belongs to another currently running MicroPDF process.
pub fn is_other_live_session_dir(dir_name: &str) -> bool {
    let Some(pid) = parse_session_pid(dir_name) else {
        return false;
    };
    pid != std::process::id() && is_process_alive(pid)
}

/// Returns the isolated subfolder for a specific session inside `root`.
pub fn session_dir(root: &Path, session_id: &str) -> PathBuf {
    root.join(sanitize_id(session_id))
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
    secure_fallback_recovery_dir()
}

fn secure_fallback_recovery_dir() -> PathBuf {
    #[cfg(unix)]
    {
        if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(xdg).join("micropdf_recovery");
            if ensure_private_dir(&p).is_ok() {
                return p;
            }
        }
        let user_tag = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| format!("pid{}", std::process::id()));
        let safe_user: String = user_tag
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .take(32)
            .collect();
        let p = std::env::temp_dir().join(format!("micropdf_recovery_{safe_user}"));
        let _ = ensure_private_dir(&p);
        p
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("micropdf_recovery")
    }
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".micropdf_rec_probe_{}", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if opts.open(&probe).is_ok() {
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
#[cfg(test)]
pub fn save_recovery_snapshot(
    dir: &Path,
    id: &str,
    orig_path: &Path,
    doc_kind: &str,
    tab_title: &str,
    payload: &[u8],
) -> Result<()> {
    save_recovery_snapshot_with_flags(dir, id, orig_path, doc_kind, tab_title, payload, false, false)
}

/// Atomically writes a crash-recovery snapshot with `redacted` and `metadata_scrubbed` flags.
#[allow(clippy::too_many_arguments)]
pub fn save_recovery_snapshot_with_flags(
    dir: &Path,
    id: &str,
    orig_path: &Path,
    doc_kind: &str,
    tab_title: &str,
    payload: &[u8],
    redacted: bool,
    metadata_scrubbed: bool,
) -> Result<()> {
    ensure_private_dir(dir)
        .with_context(|| format!("Failed to create recovery dir '{}'", dir.display()))?;
    let safe_id = sanitize_id(id);
    let snap_path = dir.join(format!("{safe_id}.snap"));
    let meta_path = dir.join(format!("{safe_id}.meta"));

    crate::engine::PdfEngine::write_atomic_private(&snap_path, payload)
        .with_context(|| format!("Failed to write recovery snapshot '{}'", snap_path.display()))?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let meta = format!(
        "id={safe_id}\norig_path={}\ndoc_kind={}\ntab_title={}\nsaved_at={now_unix}\nredacted={redacted}\nmetadata_scrubbed={metadata_scrubbed}\n",
        orig_path.to_string_lossy().replace('\n', " "),
        doc_kind.replace('\n', " "),
        tab_title.replace('\n', " "),
    );
    crate::engine::PdfEngine::write_atomic_private(&meta_path, meta.as_bytes())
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

/// Removes a single [`RecoveryEntry`] from either its session subfolder or legacy root.
pub fn clear_recovery_entry(root: &Path, entry: &RecoveryEntry) {
    let target_dir = if entry.session_id.is_empty() {
        root.to_path_buf()
    } else {
        session_dir(root, &entry.session_id)
    };
    clear_recovery_snapshot(&target_dir, &entry.id);
    if !entry.session_id.is_empty() {
        remove_dir_if_empty(root);
    }
}

/// Removes ONLY the current session's recovery snapshots on clean exit, leaving any
/// unrecovered snapshots from prior crashed sessions intact until the user restores or dismisses them.
pub fn clear_session_recovery_snapshots(root: &Path, session_id: &str) {
    let sdir = session_dir(root, session_id);
    clear_flat_dir(&sdir);
    remove_dir_if_empty(root);
}

/// Removes all stale recovery snapshots (legacy flat files and session subfolders whose owning
/// process is no longer running). Live session folders belonging to other running MicroPDF
/// windows (and `exclude_session_id`, if provided) are never deleted.
pub fn dismiss_stale_recovery_snapshots(dir: &Path, exclude_session_id: Option<&str>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("session_") {
                        if exclude_session_id.is_some_and(|ex| ex == name)
                            || is_other_live_session_dir(name)
                        {
                            continue;
                        }
                        clear_flat_dir(&p);
                    }
                }
            } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if ext == "snap" || ext == "meta" {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    remove_dir_if_empty(dir);
}

/// Removes all stale recovery snapshots (both legacy flat files and dead-process session subfolders).
/// Skips session subfolders belonging to other still-running MicroPDF windows.
#[cfg(test)]
pub fn clear_all_recovery_snapshots(dir: &Path) {
    dismiss_stale_recovery_snapshots(dir, None);
}

fn clear_flat_dir(dir: &Path) {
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

fn scan_dir_entries(dir: &Path, session_id: &str, out: &mut Vec<RecoveryEntry>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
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
        let mut redacted = false;
        let mut metadata_scrubbed = false;
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "id" => id = v.trim().to_string(),
                    "orig_path" => orig_path = PathBuf::from(v.trim()),
                    "doc_kind" => doc_kind = v.trim().to_string(),
                    "tab_title" => tab_title = v.trim().to_string(),
                    "saved_at" => saved_at_unix = v.trim().parse().unwrap_or(0),
                    "redacted" => redacted = v.trim() == "true",
                    "metadata_scrubbed" => metadata_scrubbed = v.trim() == "true",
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
            session_id: session_id.to_string(),
            orig_path,
            doc_kind,
            tab_title,
            saved_at_unix,
            redacted,
            metadata_scrubbed,
            payload_path: snap_path,
        });
    }
}

/// Scans `dir` (and all `session_*` subfolders) for valid crash-recovery entries (sorted newest first).
pub fn list_recovery_entries(dir: &Path) -> Vec<RecoveryEntry> {
    let mut out = Vec::new();
    scan_dir_entries(dir, "", &mut out);
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("session_") && !is_other_live_session_dir(name) {
                        scan_dir_entries(&path, name, &mut out);
                    }
                }
            }
        }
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

#[cfg(test)]
mod v199_recovery_tests {
    use super::*;

    #[test]
    fn test_v199_session_isolation_and_redacted_flag() {
        let root = std::env::temp_dir().join(format!("micropdf_v199_rec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let sess_a = new_session_id();
        let sess_b = new_session_id();
        assert_ne!(sess_a, sess_b, "Two sessions must get distinct session IDs");

        // Session A crashes with a redacted PDF on tab_1
        let dir_a = session_dir(&root, &sess_a);
        save_recovery_snapshot_with_flags(
            &dir_a,
            "tab_1",
            Path::new("/tmp/secret.pdf"),
            "pdf",
            "secret.pdf",
            b"%PDF-1.4 redacted-session-a",
            true,
            true,
        )
        .unwrap();

        // Session B opens and autosaves its own tab_1, then exits cleanly
        let dir_b = session_dir(&root, &sess_b);
        save_recovery_snapshot_with_flags(
            &dir_b,
            "tab_1",
            Path::new("/tmp/other.pdf"),
            "pdf",
            "other.pdf",
            b"%PDF-1.4 session-b",
            false,
            false,
        )
        .unwrap();
        clear_session_recovery_snapshots(&root, &sess_b);

        // Session A's unrecovered redacted snapshot MUST survive Session B's clean exit!
        let remaining = list_recovery_entries(&root);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].session_id, sess_a);
        assert!(remaining[0].redacted, "redacted flag must persist in .meta");
        assert!(remaining[0].metadata_scrubbed, "metadata_scrubbed flag must persist in .meta");
        assert_eq!(std::fs::read(&remaining[0].payload_path).unwrap(), b"%PDF-1.4 redacted-session-a");

        clear_all_recovery_snapshots(&root);
        assert!(list_recovery_entries(&root).is_empty());
    }
}
