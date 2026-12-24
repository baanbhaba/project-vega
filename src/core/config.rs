// src/core/config.rs
// Persistent user settings and pinned sidebar folders stored in ~/.config/vega/.

use std::collections::HashMap;
use std::path::PathBuf;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedPlace {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VegaSettings {
    pub theme: String,
    pub density: String,
    pub show_hidden: bool,
    pub show_permissions: bool,
    pub show_git: bool,
    pub show_status_bar: bool,
    pub show_sidebar: bool,
    pub show_preview: bool,
    pub folders_first: bool,
    pub single_click_open: bool,
    pub confirm_delete: bool,
    pub zoom_scale: f32,
    pub terminal_cmd: String,
    pub editor_cmd: String,
    pub default_dir: String,
    pub hidden_places: Vec<String>,
    pub places_order: Vec<String>,
    pub folder_colors: HashMap<String, String>,
}

impl Default for VegaSettings {
    fn default() -> Self {
        Self {
            theme: "obsidian".to_string(),
            density: "comfortable".to_string(),
            show_hidden: false,
            show_permissions: true,
            show_git: true,
            show_status_bar: true,
            show_sidebar: true,
            show_preview: true,
            folders_first: true,
            single_click_open: false,
            confirm_delete: true,
            zoom_scale: 1.0,
            terminal_cmd: std::env::var("TERMINAL").unwrap_or_else(|_| "kitty".to_string()),
            editor_cmd: std::env::var("EDITOR").unwrap_or_else(|_| "nvim".to_string()),
            default_dir: String::new(),
            hidden_places: Vec::new(),
            places_order: Vec::new(),
            folder_colors: HashMap::new(),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    dirs_next::config_dir().map(|d| d.join("vega"))
}

pub fn load_settings() -> VegaSettings {
    let Some(path) = config_dir().map(|d| d.join("settings.json")) else {
        return VegaSettings::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &VegaSettings) {
    let Some(dir) = config_dir() else { return };
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(json) = serde_json::to_string_pretty(settings) {
            let _ = std::fs::write(dir.join("settings.json"), json);
        }
    }
}

pub fn load_pins() -> Vec<PinnedPlace> {
    let Some(path) = config_dir().map(|d| d.join("pins.json")) else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_pins(pins: &[PinnedPlace]) {
    let Some(dir) = config_dir() else { return };
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(json) = serde_json::to_string_pretty(pins) {
            let _ = std::fs::write(dir.join("pins.json"), json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_settings_json_falls_back_to_defaults() {
        let parsed: VegaSettings = serde_json::from_str("{not valid json").unwrap_or_default();
        assert_eq!(parsed.theme, "obsidian");
        assert!(parsed.folders_first);
        assert_eq!(parsed.zoom_scale, 1.0);
    }

    #[test]
    fn settings_round_trip_preserves_folder_colors_and_places() {
        let mut s = VegaSettings::default();
        s.theme = "nord".into();
        s.folders_first = false;
        s.zoom_scale = 1.4;
        s.hidden_places.push("/tmp".into());
        s.places_order.push("/home".into());
        s.folder_colors.insert("/home/user/docs".into(), "emerald".into());

        let json = serde_json::to_string(&s).unwrap();
        let decoded: VegaSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.theme, "nord");
        assert!(!decoded.folders_first);
        assert_eq!(decoded.zoom_scale, 1.4);
        assert_eq!(decoded.hidden_places, vec!["/tmp"]);
        assert_eq!(decoded.places_order, vec!["/home"]);
        assert_eq!(decoded.folder_colors.get("/home/user/docs").map(String::as_str), Some("emerald"));
    }

    #[test]
    fn corrupt_pins_json_falls_back_to_empty() {
        let pins: Vec<PinnedPlace> = serde_json::from_str("corrupt").unwrap_or_default();
        assert!(pins.is_empty());
    }
}
