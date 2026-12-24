// src/core/state_store.rs
// Persistent bookmarks, navigation history, tabs, and split-pane state.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabState {
    pub current_dir: PathBuf,
    pub history: Vec<PathBuf>,
    pub history_idx: usize,
    pub selected_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    pub bookmarks: Vec<Bookmark>,
    pub tabs: Vec<TabState>,
    pub active_tab: usize,
    pub split_pane_enabled: bool,
    pub split_pane_dir: Option<PathBuf>,
}

impl WorkspaceState {
    pub fn add_bookmark(&mut self, name: &str, path: PathBuf) -> bool {
        if self.bookmarks.iter().any(|b| b.path == path) {
            return false;
        }
        self.bookmarks.push(Bookmark { name: name.to_string(), path });
        true
    }

    pub fn remove_bookmark(&mut self, path: &Path) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.path != path);
        self.bookmarks.len() < before
    }

    pub fn rename_bookmark(&mut self, path: &Path, new_name: &str) -> bool {
        if let Some(b) = self.bookmarks.iter_mut().find(|b| b.path == path) {
            b.name = new_name.to_string();
            return true;
        }
        false
    }

    pub fn save_to_file(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn load_safe(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }
}
