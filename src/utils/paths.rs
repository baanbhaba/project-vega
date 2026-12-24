// src/utils/paths.rs
//
// Path utilities: home directory resolution, breadcrumb decomposition,
// and safe path joining.

use std::path::{Path, PathBuf};

/// Reject null bytes and safely join a relative path within `base`,
/// preventing `..` traversal or symlink escapes outside `base`.
pub fn safe_join_within(base: &Path, rel: &Path) -> anyhow::Result<PathBuf> {
    let rel_str = rel.to_string_lossy();
    if rel_str.contains('\0') {
        anyhow::bail!("Path contains null byte");
    }
    if rel.is_absolute() {
        anyhow::bail!("Absolute path not allowed inside restricted root");
    }

    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(p) => clean.push(p),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !clean.pop() {
                    anyhow::bail!("Path traversal escapes base directory");
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                anyhow::bail!("Invalid path component");
            }
        }
    }

    let joined = base.join(&clean);
    if base.exists() {
        let canon_base = std::fs::canonicalize(base)?;
        if joined.exists() {
            let canon_joined = std::fs::canonicalize(&joined)?;
            if !canon_joined.starts_with(&canon_base) {
                anyhow::bail!("Symlink escapes base directory");
            }
        } else if let Some(parent) = joined.parent() {
            if parent.exists() {
                let canon_parent = std::fs::canonicalize(parent)?;
                if !canon_parent.starts_with(&canon_base) {
                    anyhow::bail!("Parent symlink escapes base directory");
                }
            }
        }
    }
    Ok(joined)
}

/// Expand `~` to the user's home directory.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path.contains('\0') {
        return PathBuf::new();
    }
    let trimmed = path.trim();
    if trimmed == "~" || trimmed == "~/" {
        if let Some(home) = dirs_next::home_dir() {
            return home;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs_next::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Replace the home directory prefix with `~` for display.
pub fn collapse_home(path: &Path) -> String {
    if let Some(home) = dirs_next::home_dir() {
        if path == home {
            return "~".to_string();
        }
        if let Ok(rel) = path.strip_prefix(&home) {
            let rel_s = rel.display().to_string();
            if rel_s.is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rel_s);
        }
    }
    path.display().to_string()
}

/// Decompose a path into breadcrumb segments for the toolbar.
/// Returns a list of (display_name, full_path) pairs.
pub fn breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut crumbs = Vec::new();
    let mut components = Vec::new();

    for component in path.components() {
        components.push(component);
        let full: PathBuf = components.iter().collect();
        let name = match component {
            std::path::Component::RootDir => "/".to_string(),
            std::path::Component::Normal(n) => n.to_string_lossy().into_owned(),
            _ => continue,
        };
        crumbs.push((name, full));
    }

    crumbs
}

/// Return the standard XDG user directories as (name, path) pairs
/// for the sidebar's quick-access bookmarks.
pub fn xdg_places() -> Vec<(String, PathBuf)> {
    let mut places = Vec::new();
    let dirs = [
        ("Home", dirs_next::home_dir()),
        ("Desktop", dirs_next::desktop_dir()),
        ("Documents", dirs_next::document_dir()),
        ("Downloads", dirs_next::download_dir()),
        ("Pictures", dirs_next::picture_dir()),
        ("Music", dirs_next::audio_dir()),
        ("Videos", dirs_next::video_dir()),
    ];
    for (name, maybe_path) in dirs {
        if let Some(p) = maybe_path {
            places.push((name.to_string(), p));
        }
    }
    // Add Trash path
    if let Some(data) = dirs_next::data_local_dir() {
        places.push(("Trash".to_string(), data.join("Trash/files")));
    }
    places
}
