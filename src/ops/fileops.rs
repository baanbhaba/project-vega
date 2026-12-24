// src/ops/fileops.rs
//
// High-speed parallel file operations with progress reporting.
// Copy/Move uses a multi-threaded pipeline with a per-file progress channel.
// Trash uses the Freedesktop trash specification via the `trash` crate.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;

/// Progress event emitted during a file operation.
#[derive(Debug, Clone)]
pub struct Progress {
    pub current_file: PathBuf,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// Result of a file operation (per-file).
#[derive(Debug, Clone)]
pub enum OpResult {
    Progress(Progress),
    Done,
    Error { path: PathBuf, reason: String },
}

/// Copy a list of source paths to a destination directory.
/// Streams progress events through the returned receiver.
/// Set `cancel.store(true, Ordering::Relaxed)` to abort.
pub fn copy_files(
    sources: Vec<PathBuf>,
    dest_dir: PathBuf,
    cancel: Arc<AtomicBool>,
) -> flume::Receiver<OpResult> {
    let (tx, rx) = flume::bounded(64);

    std::thread::spawn(move || {
        let total_bytes = compute_total_size(&sources);
        let bytes_done = Arc::new(AtomicU64::new(0));
        let files_total = sources.len();

        for (i, src) in sources.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }

            let Some(fname) = src.file_name() else {
                let _ = tx.send(OpResult::Error {
                    path: src.clone(),
                    reason: "Source has no filename".into(),
                });
                continue;
            };
            let dest = dest_dir.join(fname);

            if is_same_or_descendant(src, &dest) {
                let _ = tx.send(OpResult::Error {
                    path: src.clone(),
                    reason: "Cannot copy a directory into itself or its descendant".into(),
                });
                continue;
            }

            let meta = match std::fs::symlink_metadata(src) {
                Ok(m) => m,
                Err(e) => {
                    let _ = tx.send(OpResult::Error { path: src.clone(), reason: e.to_string() });
                    continue;
                }
            };

            let result = if meta.file_type().is_symlink() {
                copy_symlink(src, &dest).map(|_| 0)
            } else if meta.is_dir() {
                copy_dir_recursive(src, &dest, &cancel)
            } else {
                copy_single_file(src, &dest, &cancel)
            };

            match result {
                Ok(size) => {
                    bytes_done.fetch_add(size, Ordering::Relaxed);
                    let _ = tx.send(OpResult::Progress(Progress {
                        current_file: src.clone(),
                        files_done: i + 1,
                        files_total,
                        bytes_done: bytes_done.load(Ordering::Relaxed),
                        bytes_total: total_bytes,
                    }));
                }
                Err(e) => {
                    let _ = tx.send(OpResult::Error {
                        path: src.clone(),
                        reason: e.to_string(),
                    });
                }
            }
        }

        let _ = tx.send(OpResult::Done);
    });

    rx
}

/// Move a list of source paths to a destination directory.
/// Attempts rename first (same filesystem, O(1)), falls back to copy+delete.
pub fn move_files(
    sources: Vec<PathBuf>,
    dest_dir: PathBuf,
    cancel: Arc<AtomicBool>,
) -> flume::Receiver<OpResult> {
    let (tx, rx) = flume::bounded(64);

    std::thread::spawn(move || {
        let files_total = sources.len();

        for (i, src) in sources.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }

            let Some(fname) = src.file_name() else {
                let _ = tx.send(OpResult::Error {
                    path: src.clone(),
                    reason: "Source has no filename".into(),
                });
                continue;
            };
            let dest = dest_dir.join(fname);

            if is_same_or_descendant(src, &dest) {
                let _ = tx.send(OpResult::Error {
                    path: src.clone(),
                    reason: "Cannot move a directory into itself or its descendant".into(),
                });
                continue;
            }

            // Try atomic rename first (same filesystem); only fall back on EXDEV
            let result: anyhow::Result<()> = match std::fs::rename(src, &dest) {
                Ok(_) => Ok(()),
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => (|| -> anyhow::Result<()> {
                    let meta = std::fs::symlink_metadata(src)?;
                    if meta.file_type().is_symlink() {
                        copy_symlink(src, &dest)?;
                        std::fs::remove_file(src)?;
                    } else if meta.is_dir() {
                        copy_dir_recursive(src, &dest, &cancel)?;
                        if cancel.load(Ordering::Relaxed) {
                            anyhow::bail!("Move cancelled before source removal");
                        }
                        std::fs::remove_dir_all(src)?;
                    } else {
                        copy_single_file(src, &dest, &cancel)?;
                        if cancel.load(Ordering::Relaxed) {
                            anyhow::bail!("Move cancelled before source removal");
                        }
                        std::fs::remove_file(src)?;
                    }
                    Ok(())
                })(),
                Err(e) => Err(anyhow::Error::from(e)),
            };

            match result {
                Ok(_) => {
                    let _ = tx.send(OpResult::Progress(Progress {
                        current_file: src.clone(),
                        files_done: i + 1,
                        files_total,
                        bytes_done: (i + 1) as u64,
                        bytes_total: files_total as u64,
                    }));
                }
                Err(e) => {
                    let _ = tx.send(OpResult::Error {
                        path: src.clone(),
                        reason: e.to_string(),
                    });
                }
            }
        }

        let _ = tx.send(OpResult::Done);
    });

    rx
}

/// Send files to Freedesktop Trash (recoverable delete).
pub fn trash_files(paths: Vec<PathBuf>) -> Vec<anyhow::Error> {
    paths
        .into_par_iter()
        .filter_map(|p| trash::delete(&p).err().map(|e| anyhow::anyhow!("{}: {}", p.display(), e)))
        .collect()
}

/// Permanently delete files (irreversible). Refuses critical paths (`/`, `.`, `..`).
pub fn delete_files_permanent(paths: Vec<PathBuf>) -> Vec<anyhow::Error> {
    paths
        .into_par_iter()
        .filter_map(|p| {
            if is_critical_path(&p) {
                return Some(anyhow::anyhow!("Refusing to delete critical path: {}", p.display()));
            }
            let meta = match std::fs::symlink_metadata(&p) {
                Ok(m) => m,
                Err(e) => return Some(anyhow::anyhow!("{}: {}", p.display(), e)),
            };
            let result = if meta.file_type().is_symlink() || !meta.is_dir() {
                std::fs::remove_file(&p)
            } else {
                std::fs::remove_dir_all(&p)
            };
            result.err().map(|e| anyhow::anyhow!("{}: {}", p.display(), e))
        })
        .collect()
}

/// Create a new directory.
pub fn create_directory(path: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(path).map_err(|e| anyhow::anyhow!("mkdir failed: {}", e))
}

/// Create a new empty file without clobbering an existing file or directory.
pub fn create_file(path: &Path) -> anyhow::Result<()> {
    if path.to_string_lossy().contains('\0') {
        anyhow::bail!("Filename contains null byte");
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    Ok(())
}

/// Rename a single file/directory without clobbering an empty/invalid target.
pub fn rename_entry(from: &Path, to: &Path) -> anyhow::Result<()> {
    if to.file_name().is_none() || to.to_string_lossy().contains('\0') {
        anyhow::bail!("Invalid target name");
    }
    if is_same_or_descendant(from, to) && from != to {
        anyhow::bail!("Cannot move a directory into its own descendant");
    }
    std::fs::rename(from, to).map_err(|e| anyhow::anyhow!("rename failed: {}", e))
}

// ── Internals ──────────────────────────────────────────────────────────────

fn is_critical_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s == "/" || s == "." || s == ".." || p.components().count() <= 1 && p.has_root()
}

fn is_same_or_descendant(src: &Path, dest: &Path) -> bool {
    let Ok(c_src) = std::fs::canonicalize(src) else {
        return src == dest || dest.starts_with(src);
    };
    if let Ok(c_dest) = std::fs::canonicalize(dest) {
        return c_dest == c_src || c_dest.starts_with(&c_src);
    }
    if let Some(parent) = dest.parent() {
        if let Ok(c_parent) = std::fs::canonicalize(parent) {
            return c_parent == c_src || c_parent.starts_with(&c_src);
        }
    }
    dest == src || dest.starts_with(src)
}

fn copy_symlink(src: &Path, dest: &Path) -> anyhow::Result<()> {
    let target = std::fs::read_link(src)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, dest)?;
    Ok(())
}

/// Atomic file copy: writes to a sibling temp file, syncs, and renames into place.
/// On cancellation or I/O error, removes the partial temp file.
fn copy_single_file(src: &Path, dest: &Path, cancel: &Arc<AtomicBool>) -> anyhow::Result<u64> {
    use std::io::{Read, Write};
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.vega.tmp.{}",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    );
    let tmp_path = dest.with_file_name(tmp_name);

    let res: anyhow::Result<u64> = (|| {
        let mut reader = std::fs::File::open(src)?;
        let mut writer = std::fs::File::create(&tmp_path)?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("Copy cancelled");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
        }
        writer.flush()?;
        writer.sync_all()?;
        if let Ok(meta) = std::fs::metadata(src) {
            let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
        }
        std::fs::rename(&tmp_path, dest)?;
        Ok(total)
    })();

    if res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    res
}

fn copy_dir_recursive(
    src: &Path,
    dest: &Path,
    cancel: &Arc<AtomicBool>,
) -> anyhow::Result<u64> {
    std::fs::create_dir_all(dest)?;
    let mut total = 0u64;
    for entry in std::fs::read_dir(src)? {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Copy cancelled");
        }
        let entry = entry?;
        let src_child = entry.path();
        let dest_child = dest.join(entry.file_name());
        let meta = std::fs::symlink_metadata(&src_child)?;
        if meta.file_type().is_symlink() {
            copy_symlink(&src_child, &dest_child)?;
        } else if meta.is_dir() {
            total += copy_dir_recursive(&src_child, &dest_child, cancel)?;
        } else {
            total += copy_single_file(&src_child, &dest_child, cancel)?;
        }
    }
    Ok(total)
}

fn compute_total_size(paths: &[PathBuf]) -> u64 {
    paths
        .par_iter()
        .map(|p| {
            if p.is_dir() {
                dir_size(p)
            } else {
                p.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

fn dir_size(path: &Path) -> u64 {
    walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .sum()
}
