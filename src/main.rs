// src/main.rs
//
// Vega — Ultra-fast GPU-accelerated file manager for Linux
// Hardware-accelerated Slint UI wired to a multi-threaded Rust systems engine.

#![allow(unused_variables, dead_code)]

mod core;
mod ops;
mod utils;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use slint::{Color, ModelRc, SharedString, VecModel};

use crate::core::config::{load_pins, load_settings, save_pins, save_settings, PinnedPlace, VegaSettings};
use crate::core::entry::{FileCategory, FileEntry, GitStatus};
use crate::core::scanner::{scan_directory, sort_entries, ScanConfig, ScanEvent, SortBy, SortDir};
use crate::core::watcher::{watch_directory, WatchEvent};
use crate::utils::human::{format_bytes, format_modified};
use crate::utils::paths::{collapse_home, expand_tilde};

// Include the Slint generated bindings
slint::include_modules!();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardMode {
    Copy,
    Cut,
}

#[derive(Debug, Clone)]
struct ClipboardItem {
    paths: Vec<PathBuf>,
    mode: ClipboardMode,
}

struct WatcherHandle {
    dir: PathBuf,
    _watcher: notify::RecommendedWatcher,
}

/// Global application state
struct AppState {
    current_dir: PathBuf,
    history: Vec<PathBuf>,
    history_idx: usize,
    show_hidden: bool,
    sort_by: SortBy,
    sort_dir: SortDir,
    all_entries: Vec<FileEntry>,
    displayed_entries: Vec<FileEntry>,
    selected_idx: Option<usize>,
    anchor_idx: Option<usize>,
    filter_query: String,
    cancel_token: Arc<AtomicBool>,
    watcher: Option<WatcherHandle>,
    clipboard: Option<ClipboardItem>,
    settings: VegaSettings,
    pins: Vec<PinnedPlace>,
}

impl AppState {
    fn new(start_dir: PathBuf, settings: VegaSettings, pins: Vec<PinnedPlace>) -> Self {
        let show_hidden = settings.show_hidden;
        Self {
            current_dir: start_dir.clone(),
            history: vec![start_dir],
            history_idx: 0,
            show_hidden,
            sort_by: SortBy::Name,
            sort_dir: SortDir::Ascending,
            all_entries: Vec::new(),
            displayed_entries: Vec::new(),
            selected_idx: None,
            anchor_idx: None,
            filter_query: String::new(),
            cancel_token: Arc::new(AtomicBool::new(false)),
            watcher: None,
            clipboard: None,
            settings,
            pins,
        }
    }
}

fn main() -> anyhow::Result<()> {
    env_logger::init();
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = dirs_next::data_local_dir().map(|d| d.join("vega")) {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("crash.log"), format!("{}\n", info));
        }
        eprintln!("Vega panic: {}", info);
    }));

    let window = MainWindow::new()?;
    let _ = slint::set_xdg_app_id("Vega");
    let weak = window.as_weak();

    // Determine initial directory (safely filtering "%U" from desktop launchers)
    let settings = load_settings();
    let pins = load_pins();

    let start_dir: PathBuf = std::env::args()
        .nth(1)
        .filter(|s| !s.trim().is_empty() && s != "%U" && s != "%u")
        .map(|s| expand_tilde(&s))
        .or_else(|| {
            let d = settings.default_dir.trim();
            if d.is_empty() { None } else { Some(expand_tilde(d)) }
        })
        .unwrap_or_else(|| dirs_next::home_dir().unwrap_or_else(|| PathBuf::from("/")));

    let start_dir = if start_dir.is_dir() {
        start_dir
    } else {
        dirs_next::home_dir().unwrap_or_else(|| PathBuf::from("/"))
    };

    let state = Arc::new(Mutex::new(AppState::new(start_dir.clone(), settings.clone(), pins.clone())));

    // ── Populate sidebar places, pins & theme settings ───────────────────────
    if let Some(w) = weak.upgrade() {
        let theme = Theme::get(&w);
        theme.set_theme_id(settings.theme.clone().into());
        theme.set_density(settings.density.clone().into());
        theme.set_show_hidden(settings.show_hidden);
        theme.set_show_permissions(settings.show_permissions);
        theme.set_show_git(settings.show_git);
        theme.set_show_status_bar(settings.show_status_bar);
        theme.set_show_sidebar(settings.show_sidebar);
        theme.set_show_preview(settings.show_preview);
        theme.set_folders_first(settings.folders_first);
        theme.set_single_click_open(settings.single_click_open);
        theme.set_confirm_delete(settings.confirm_delete);
        theme.set_zoom_scale(settings.zoom_scale.clamp(0.75, 1.8));
        w.set_settings_terminal(settings.terminal_cmd.clone().into());
        w.set_settings_editor(settings.editor_cmd.clone().into());
        w.set_settings_default_dir(settings.default_dir.clone().into());

        let pinned_ui: Vec<PlaceData> = pins
            .iter()
            .map(|p| PlaceData {
                name: p.name.clone().into(),
                path: p.path.clone().into(),
                icon: "pin".into(),
            })
            .collect();
        w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));

        let places = build_places(&settings.hidden_places, &settings.places_order);
        w.set_places(ModelRc::new(VecModel::from(places)));
        w.set_sort_column("name".into());
        w.set_sort_direction("asc".into());
    }

    // ── Activation Handler with Strict 300ms Debounce ────────────────────────
    let last_activation = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
    let activate_entry = {
        let weak_a = weak.clone();
        let state_a = state.clone();
        let last_act = last_activation.clone();
        Arc::new(move |idx: usize| {
            let mut la = last_act.lock();
            if la.elapsed() < Duration::from_millis(300) {
                return; // Suppress duplicate triggers from rapid click + double-click events
            }
            *la = Instant::now();
            drop(la);

            let entry_opt = {
                let s = state_a.lock();
                s.displayed_entries.get(idx).cloned()
            };
            if let Some(entry) = entry_opt {
                if entry.is_dir {
                    let w_nav = weak_a.clone();
                    let s_nav = state_a.clone();
                    let path_nav = entry.path;
                    let _ = slint::invoke_from_event_loop(move || {
                        navigate_to(w_nav, s_nav, path_nav, true);
                    });
                } else if ops::archive::ArchiveFormat::from_path(&entry.path).is_some() {
                    let w_arch = weak_a.clone();
                    let path_arch = entry.path.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        open_archive_modal(w_arch, path_arch);
                    });
                } else {
                    let path_open = entry.path.clone();
                    let weak_open = weak_a.clone();
                    let (term, ed) = {
                        let s = state_a.lock();
                        (s.settings.terminal_cmd.clone(), s.settings.editor_cmd.clone())
                    };
                    std::thread::spawn(move || {
                        log::info!("Opening file: {}", path_open.display());
                        if let Err(err) = open::that(&path_open) {
                            let term = if term.trim().is_empty() { "kitty".to_string() } else { term };
                            let ed = if ed.trim().is_empty() { "nvim".to_string() } else { ed };
                            if let Err(e2) = std::process::Command::new(&term)
                                .arg("-e")
                                .arg(&ed)
                                .arg(&path_open)
                                .spawn()
                            {
                                let msg: SharedString = format!("Open failed: {} / {}", err, e2).into();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = weak_open.upgrade() {
                                        w.set_selected_info(msg);
                                    }
                                });
                            }
                        }
                    });
                }
            }
        })
    };

    // ── Initial Navigation ───────────────────────────────────────────────────
    navigate_to(weak.clone(), state.clone(), start_dir, false);

    // ── Toolbar & Navigation Callbacks ───────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_navigate_to(move |path_str| {
            let path_s = path_str.as_str().trim();
            if path_s.is_empty() {
                return;
            }
            let expanded = expand_tilde(path_s);
            let target = if expanded.is_dir() {
                Some(expanded)
            } else {
                let current = state_c.lock().current_dir.clone();
                let joined = current.join(path_s);
                if joined.is_dir() {
                    Some(joined)
                } else {
                    None
                }
            };

            if let Some(dir) = target {
                navigate_to(weak_c.clone(), state_c.clone(), dir, true);
            } else if let Some(w) = weak_c.upgrade() {
                let current = state_c.lock().current_dir.clone();
                w.set_current_path(collapse_home(&current).into());
                w.set_selected_info("Directory not found".into());
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_go_back(move || {
            let target = {
                let mut s = state_c.lock();
                if s.history_idx > 0 {
                    s.history_idx -= 1;
                    Some(s.history[s.history_idx].clone())
                } else {
                    None
                }
            };
            if let Some(dir) = target {
                navigate_to(weak_c.clone(), state_c.clone(), dir, false);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_go_forward(move || {
            let target = {
                let mut s = state_c.lock();
                if s.history_idx + 1 < s.history.len() {
                    s.history_idx += 1;
                    Some(s.history[s.history_idx].clone())
                } else {
                    None
                }
            };
            if let Some(dir) = target {
                navigate_to(weak_c.clone(), state_c.clone(), dir, false);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_go_up(move || {
            let parent = {
                let s = state_c.lock();
                s.current_dir.parent().map(|p| p.to_path_buf())
            };
            if let Some(p) = parent {
                navigate_to(weak_c.clone(), state_c.clone(), p, true);
            }
        });
    }

    // ── Click & Double Click Handling ────────────────────────────────────────
    let last_click_state = Arc::new(Mutex::new((None::<usize>, Instant::now())));

    // ── Click, Multi-Select & Dolphin-Style Keyboard Selection ──────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_entry_clicked(move |index, ctrl, shift| {
            let idx = index as usize;
            let mut s = state_c.lock();
            let len = s.displayed_entries.len();
            if idx >= len { return; }

            if shift {
                let anchor = s.anchor_idx.unwrap_or(idx).min(len - 1);
                let (lo, hi) = if anchor <= idx { (anchor, idx) } else { (idx, anchor) };
                for (i, e) in s.displayed_entries.iter_mut().enumerate() {
                    e.selected = i >= lo && i <= hi;
                }
                s.selected_idx = Some(idx);
            } else if ctrl {
                s.displayed_entries[idx].selected = !s.displayed_entries[idx].selected;
                s.selected_idx = Some(idx);
                s.anchor_idx = Some(idx);
            } else {
                for (i, e) in s.displayed_entries.iter_mut().enumerate() {
                    e.selected = i == idx;
                }
                s.selected_idx = Some(idx);
                s.anchor_idx = Some(idx);
            }
            sync_selection_ui(&s, &weak_c);
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_entry_right_clicked(move |index| {
            let idx = index as usize;
            let mut s = state_c.lock();
            if idx >= s.displayed_entries.len() { return; }
            if !s.displayed_entries[idx].selected {
                for (i, e) in s.displayed_entries.iter_mut().enumerate() {
                    e.selected = i == idx;
                }
                s.anchor_idx = Some(idx);
            }
            s.selected_idx = Some(idx);
            sync_selection_ui(&s, &weak_c);
        });
    }

    {
        let act = activate_entry.clone();
        window.on_entry_double_clicked(move |index| {
            if index >= 0 {
                act(index as usize);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_all(move || {
            let mut s = state_c.lock();
            for e in &mut s.displayed_entries {
                e.selected = true;
            }
            if !s.displayed_entries.is_empty() && s.selected_idx.is_none() {
                s.selected_idx = Some(0);
                s.anchor_idx = Some(0);
            }
            sync_selection_ui(&s, &weak_c);
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_clear_selection(move || {
            let mut s = state_c.lock();
            for e in &mut s.displayed_entries {
                e.selected = false;
            }
            s.selected_idx = None;
            s.anchor_idx = None;
            sync_selection_ui(&s, &weak_c);
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_range(move |min_r, max_r| {
            let mut s = state_c.lock();
            let len = s.displayed_entries.len();
            if len == 0 { return; }
            let lo = (min_r.max(0) as usize).min(len - 1);
            let hi = (max_r.max(0) as usize).min(len - 1);
            for (i, e) in s.displayed_entries.iter_mut().enumerate() {
                e.selected = i >= lo && i <= hi;
            }
            s.selected_idx = Some(hi);
            s.anchor_idx = Some(lo);
            sync_selection_ui(&s, &weak_c);
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_toggle_current_selection(move || {
            let mut s = state_c.lock();
            if let Some(idx) = s.selected_idx {
                if idx < s.displayed_entries.len() {
                    s.displayed_entries[idx].selected = !s.displayed_entries[idx].selected;
                    sync_selection_ui(&s, &weak_c);
                }
            }
        });
    }

    // ── Keyboard Selection & Activation ──────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_prev(move |shift| {
            let mut s = state_c.lock();
            let len = s.displayed_entries.len();
            if len == 0 { return; }
            let new_idx = match s.selected_idx {
                Some(i) if i > 0 => i - 1,
                _ => len - 1,
            };
            apply_cursor_move(&mut s, new_idx, shift);
            sync_selection_ui(&s, &weak_c);
            if let Some(w) = weak_c.upgrade() {
                w.invoke_ensure_visible(new_idx as i32);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_next(move |shift| {
            let mut s = state_c.lock();
            let len = s.displayed_entries.len();
            if len == 0 { return; }
            let new_idx = match s.selected_idx {
                Some(i) if i + 1 < len => i + 1,
                _ => 0,
            };
            apply_cursor_move(&mut s, new_idx, shift);
            sync_selection_ui(&s, &weak_c);
            if let Some(w) = weak_c.upgrade() {
                w.invoke_ensure_visible(new_idx as i32);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_home(move |shift| {
            let mut s = state_c.lock();
            if s.displayed_entries.is_empty() { return; }
            apply_cursor_move(&mut s, 0, shift);
            sync_selection_ui(&s, &weak_c);
            if let Some(w) = weak_c.upgrade() {
                w.invoke_ensure_visible(0);
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_select_end(move |shift| {
            let mut s = state_c.lock();
            let len = s.displayed_entries.len();
            if len == 0 { return; }
            let last = len - 1;
            apply_cursor_move(&mut s, last, shift);
            sync_selection_ui(&s, &weak_c);
            if let Some(w) = weak_c.upgrade() {
                w.invoke_ensure_visible(last as i32);
            }
        });
    }

    {
        let act = activate_entry.clone();
        let state_c = state.clone();
        window.on_activate_selected(move || {
            if let Some(idx) = state_c.lock().selected_idx {
                act(idx);
            }
        });
    }

    {
        let act = activate_entry.clone();
        let state_c = state.clone();
        window.on_activate_first(move || {
            if !state_c.lock().displayed_entries.is_empty() {
                act(0);
            }
        });
    }

    // ── Column Sorting ───────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_sort_by(move |col| {
            let mut s = state_c.lock();
            let col_name = col.as_str();
            let new_sort = match col_name {
                "size" => SortBy::Size,
                "modified" => SortBy::Modified,
                _ => SortBy::Name,
            };

            if s.sort_by == new_sort {
                s.sort_dir = match s.sort_dir {
                    SortDir::Ascending => SortDir::Descending,
                    SortDir::Descending => SortDir::Ascending,
                };
            } else {
                s.sort_by = new_sort;
                s.sort_dir = SortDir::Ascending;
            }

            let sort_by = s.sort_by;
            let sort_dir = s.sort_dir;
            let folders_first = s.settings.folders_first;
            sort_entries(&mut s.all_entries, sort_by, sort_dir, folders_first);

            let query = s.filter_query.clone();
            let displayed = if query.trim().is_empty() {
                s.all_entries.clone()
            } else {
                core::filter::fuzzy_filter(&s.all_entries, &query)
            };
            s.displayed_entries = displayed.clone();
            s.selected_idx = None;

            let ui_rows = entries_to_slint(&displayed);
            let dir_str = match s.sort_dir {
                SortDir::Ascending => "asc",
                SortDir::Descending => "desc",
            };

            if let Some(w) = weak_c.upgrade() {
                w.set_sort_column(col_name.into());
                w.set_sort_direction(dir_str.into());
                w.set_selected_index(-1);
                w.set_selected_name("".into());
                w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
            }
        });
    }

    // ── Filter & Search: Real-time fuzzy filtering ───────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_filter_changed(move |query_str| {
            let query = query_str.as_str().to_string();
            let mut s = state_c.lock();
            s.filter_query = query.clone();

            let filtered = if query.trim().is_empty() {
                s.all_entries.clone()
            } else {
                core::filter::fuzzy_filter(&s.all_entries, &query)
            };

            s.displayed_entries = filtered.clone();
            s.selected_idx = None;

            let total_all = s.all_entries.len();
            let count_str: SharedString = if query.trim().is_empty() {
                format!("{} item{}", total_all, if total_all == 1 { "" } else { "s" }).into()
            } else {
                format!("{} of {} item{}", filtered.len(), total_all, if total_all == 1 { "" } else { "s" }).into()
            };

            let ui_rows = entries_to_slint(&s.displayed_entries);
            if let Some(w) = weak_c.upgrade() {
                w.set_item_count(count_str);
                w.set_selected_index(-1);
                w.set_selected_name("".into());
                w.set_selected_info("".into());
                w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
            }
        });
    }

    // ── Toggle Hidden Files ──────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_toggle_hidden(move || {
            let (dir, hidden) = {
                let mut s = state_c.lock();
                s.show_hidden = !s.show_hidden;
                s.settings.show_hidden = s.show_hidden;
                save_settings(&s.settings);
                (s.current_dir.clone(), s.show_hidden)
            };
            if let Some(w) = weak_c.upgrade() {
                Theme::get(&w).set_show_hidden(hidden);
            }
            navigate_to(weak_c.clone(), state_c.clone(), dir, false);
        });
    }

    // ── Create Folder with Custom Name ───────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_create_folder(move |name_str| {
            let name = name_str.as_str().trim();
            if name.is_empty() {
                return;
            }
            let dir = { state_c.lock().current_dir.clone() };
            let new_dir = dir.join(name);

            match std::fs::create_dir(&new_dir) {
                Ok(_) => {
                    log::info!("Created directory: {}", new_dir.display());
                    reload_directory(weak_c.clone(), state_c.clone(), dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    if std::process::Command::new("pkexec").arg("mkdir").arg("-p").arg(&new_dir).status().map(|s| s.success()).unwrap_or(false) {
                        reload_directory(weak_c.clone(), state_c.clone(), dir);
                    }
                }
                Err(e) => {
                    log::error!("Failed to create directory {}: {}", new_dir.display(), e);
                    if let Some(w) = weak_c.upgrade() {
                        w.set_selected_info(format!("Error: {}", e).into());
                    }
                }
            }
        });
    }

    // ── Create File with Custom Name ─────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_create_file(move |name_str| {
            let name = name_str.as_str().trim();
            if name.is_empty() {
                return;
            }
            let dir = { state_c.lock().current_dir.clone() };
            let new_file = dir.join(name);

            match std::fs::File::create(&new_file) {
                Ok(_) => {
                    log::info!("Created file: {}", new_file.display());
                    reload_directory(weak_c.clone(), state_c.clone(), dir);
                }
                Err(e) => {
                    log::error!("Failed to create file {}: {}", new_file.display(), e);
                    if let Some(w) = weak_c.upgrade() {
                        w.set_selected_info(format!("Error: {}", e).into());
                    }
                }
            }
        });
    }

    // ── Rename Selected Item ─────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_rename_item(move |new_name_str| {
            let new_name = new_name_str.as_str().trim();
            if new_name.is_empty() {
                return;
            }
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned());
                (target, s.current_dir.clone())
            };

            if let Some(target) = target_opt {
                let new_path = current_dir.join(new_name);
                match std::fs::rename(&target.path, &new_path) {
                    Ok(_) => {
                        log::info!("Renamed {} -> {}", target.path.display(), new_path.display());
                        reload_directory(weak_c.clone(), state_c.clone(), current_dir);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                        if std::process::Command::new("pkexec").arg("mv").arg(&target.path).arg(&new_path).status().map(|s| s.success()).unwrap_or(false) {
                            reload_directory(weak_c.clone(), state_c.clone(), current_dir);
                        }
                    }
                    Err(e) => {
                        log::error!("Failed to rename {}: {}", target.path.display(), e);
                        if let Some(w) = weak_c.upgrade() {
                            w.set_selected_info(format!("Rename error: {}", e).into());
                        }
                    }
                }
            }
        });
    }

    // ── Create Symlink ───────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_create_symlink(move |link_name_str| {
            let link_name = link_name_str.as_str().trim();
            if link_name.is_empty() { return; }
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned());
                (target, s.current_dir.clone())
            };
            if let Some(target) = target_opt {
                let link_path = current_dir.join(link_name);
                match std::os::unix::fs::symlink(&target.path, &link_path) {
                    Ok(_) => {
                        reload_directory(weak_c.clone(), state_c.clone(), current_dir);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                        if std::process::Command::new("pkexec").arg("ln").arg("-s").arg(&target.path).arg(&link_path).status().map(|s| s.success()).unwrap_or(false) {
                            reload_directory(weak_c.clone(), state_c.clone(), current_dir);
                        }
                    }
                    Err(e) => {
                        if let Some(w) = weak_c.upgrade() {
                            w.set_selected_info(format!("Symlink error: {}", e).into());
                        }
                    }
                }
            }
        });
    }

    // ── Trash Selected (Multi-select aware) ──────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_trash_selected(move || {
            let (targets, current_dir) = {
                let s = state_c.lock();
                (selected_paths(&s), s.current_dir.clone())
            };
            if !targets.is_empty() {
                for p in &targets {
                    let _ = trash::delete(p);
                }
                reload_directory(weak_c.clone(), state_c.clone(), current_dir);
            }
        });
    }

    // ── Permanent Delete (Multi-select aware) ────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_permanent_delete(move || {
            let (targets, current_dir) = {
                let s = state_c.lock();
                let mut list: Vec<FileEntry> = s.displayed_entries.iter().filter(|e| e.selected).cloned().collect();
                if list.is_empty() {
                    if let Some(e) = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned()) {
                        list.push(e);
                    }
                }
                (list, s.current_dir.clone())
            };

            for entry in &targets {
                let res = if entry.is_dir {
                    std::fs::remove_dir_all(&entry.path)
                } else {
                    std::fs::remove_file(&entry.path)
                };
                if let Err(e) = res {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        let _ = std::process::Command::new("pkexec").arg("rm").arg("-rf").arg(&entry.path).status();
                    }
                }
            }
            if !targets.is_empty() {
                reload_directory(weak_c.clone(), state_c.clone(), current_dir);
            }
        });
    }

    // ── Duplicate Selected Item ──────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_duplicate_selected(move || {
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned());
                (target, s.current_dir.clone())
            };

            if let Some(entry) = target_opt {
                let stem = entry.path.file_stem().unwrap_or_default().to_string_lossy();
                let ext = entry.path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                let mut counter = 1;
                let mut new_path = current_dir.join(format!("{} (copy){}", stem, ext));
                while new_path.exists() {
                    counter += 1;
                    new_path = current_dir.join(format!("{} (copy {}){}", stem, counter, ext));
                }

                if entry.is_dir {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let _ = ops::fileops::copy_files(vec![entry.path], current_dir.clone(), cancel);
                } else {
                    let _ = std::fs::copy(&entry.path, &new_path);
                }
                reload_directory(weak_c.clone(), state_c.clone(), current_dir);
            }
        });
    }

    // ── Copy Path to System Clipboard (wl-copy / xclip) ──────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_copy_path(move || {
            let target_opt = {
                let s = state_c.lock();
                s.selected_idx.and_then(|i| s.displayed_entries.get(i).map(|e| e.path.display().to_string()))
            };

            if let Some(path_str) = target_opt {
                copy_to_system_clipboard(&path_str);
                if let Some(w) = weak_c.upgrade() {
                    w.set_selected_info(format!("Copied path: {}", path_str).into());
                }
            }
        });
    }

    // ── Archive: Extract Selected ────────────────────────────────────────────
    // ── Open Archive Viewer Modal ────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_open_archive_viewer(move || {
            let path_opt = {
                let s = state_c.lock();
                s.selected_idx.and_then(|i| s.displayed_entries.get(i).map(|e| e.path.clone()))
            };
            if let Some(p) = path_opt {
                open_archive_modal(weak_c.clone(), p);
            }
        });
    }

    // ── Extract Archive Here (directly into current_dir) ─────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_extract_archive_here(move || {
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned());
                (target, s.current_dir.clone())
            };
            if let Some(entry) = target_opt {
                if let Some(fmt) = ops::archive::ArchiveFormat::from_path(&entry.path) {
                    let w_ext = weak_c.clone();
                    let s_ext = state_c.clone();
                    let cur = current_dir.clone();
                    let name = entry.name.clone();
                    if let Some(w) = weak_c.upgrade() {
                        w.set_selected_info(format!("Extracting {}…", name).into());
                    }
                    std::thread::spawn(move || {
                        let res = ops::archive::extract(&entry.path, &cur, fmt, None);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = w_ext.upgrade() {
                                match res {
                                    Ok(_) => w.set_selected_info(format!("Extracted {}", name).into()),
                                    Err(e) => w.set_selected_info(format!("Extract error: {}", e).into()),
                                }
                            }
                            reload_directory(w_ext, s_ext, cur);
                        });
                    });
                }
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_extract_archive(move || {
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).map(|e| e.path.clone()));
                (target, s.current_dir.clone())
            };

            if let Some(src) = target_opt {
                if let Some(fmt) = ops::archive::ArchiveFormat::from_path(&src) {
                    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
                    let clean_stem = stem.trim_end_matches(".tar").to_string();
                    let dest = current_dir.join(&clean_stem);
                    let weak_a = weak_c.clone();
                    let state_a = state_c.clone();
                    let dir_a = current_dir.clone();

                    if let Some(w) = weak_c.upgrade() {
                        w.set_selected_info("Extracting archive…".into());
                    }

                    std::thread::spawn(move || {
                        match ops::archive::extract(&src, &dest, fmt, None) {
                            Ok(_) => {
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = weak_a.upgrade() {
                                        w.set_selected_info(format!("Extracted to {}", clean_stem).into());
                                    }
                                    reload_directory(weak_a, state_a, dir_a);
                                });
                            }
                            Err(e) => {
                                log::error!("Extraction error: {}", e);
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = weak_a.upgrade() {
                                        w.set_selected_info(format!("Extract error: {}", e).into());
                                    }
                                });
                            }
                        }
                    });
                }
            }
        });
    }

    // ── Archive: Compress Selected to ZIP ────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_compress_selected(move || {
            let (target_opt, current_dir) = {
                let s = state_c.lock();
                let target = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned());
                (target, s.current_dir.clone())
            };

            if let Some(entry) = target_opt {
                let zip_name = format!("{}.zip", entry.name);
                let dest = current_dir.join(&zip_name);
                let weak_a = weak_c.clone();
                let state_a = state_c.clone();
                let dir_a = current_dir.clone();

                if let Some(w) = weak_c.upgrade() {
                    w.set_selected_info("Compressing to ZIP…".into());
                }

                std::thread::spawn(move || {
                    match ops::archive::compress(vec![entry.path], &dest, ops::archive::ArchiveFormat::Zip, None) {
                        Ok(_) => {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w) = weak_a.upgrade() {
                                    w.set_selected_info(format!("Created {}", zip_name).into());
                                }
                                reload_directory(weak_a, state_a, dir_a);
                            });
                        }
                        Err(e) => {
                            log::error!("Compression error: {}", e);
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w) = weak_a.upgrade() {
                                    w.set_selected_info(format!("Compress error: {}", e).into());
                                }
                            });
                        }
                    }
                });
            }
        });
    }

    // ── Show Properties Inspector ────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_show_properties(move || {
            let target_opt = {
                let s = state_c.lock();
                s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned())
            };

            if let Some(entry) = target_opt {
                let symlink_str = if entry.is_symlink {
                    std::fs::read_link(&entry.path)
                        .map(|p| format!(" -> {}", p.display()))
                        .unwrap_or_default()
                } else {
                    String::new()
                };

                let type_str = if entry.is_dir {
                    "Directory".to_string()
                } else {
                    format!("{:?} (.{})", entry.category, entry.extension)
                };

                let size_str = if entry.is_dir {
                    "Calculating size & items…".to_string()
                } else {
                    format!("{} ({} bytes)", format_bytes(entry.size), entry.size)
                };

                let mod_str = format_modified(entry.modified);
                let full_path = format!("{}{}", entry.path.display(), symlink_str);
                let dir_path_for_calc = if entry.is_dir { Some(entry.path.clone()) } else { None };

                if let Some(w) = weak_c.upgrade() {
                    w.set_props_name(entry.name.into());
                    w.set_props_path(full_path.into());
                    w.set_props_type(type_str.into());
                    w.set_props_size(size_str.into());
                    w.set_props_modified(mod_str.into());
                    w.set_props_permissions(entry.permissions.into());
                    w.set_props_checksum("Click Calculate to compute".into());
                    w.set_props_visible(true);
                }

                if let Some(dir_path) = dir_path_for_calc {
                    let weak_sz = weak_c.clone();
                    std::thread::spawn(move || {
                        let mut total_bytes: u64 = 0;
                        let mut files: u64 = 0;
                        let mut folders: u64 = 0;
                        for e in walkdir::WalkDir::new(&dir_path).min_depth(1).into_iter().flatten() {
                            if e.file_type().is_dir() {
                                folders += 1;
                            } else {
                                files += 1;
                                if let Ok(m) = e.metadata() {
                                    total_bytes += m.len();
                                }
                            }
                        }
                        let msg: SharedString = format!("{} ({} files, {} folders)", format_bytes(total_bytes), files, folders).into();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak_sz.upgrade() {
                                w.set_props_size(msg);
                            }
                        });
                    });
                }
            }
        });
    }

    // ── Compute BLAKE3 Checksum ──────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_compute_checksum(move || {
            let target_opt = {
                let s = state_c.lock();
                s.selected_idx.and_then(|i| s.displayed_entries.get(i).map(|e| e.path.clone()))
            };

            if let Some(path) = target_opt {
                let weak_cs = weak_c.clone();
                if let Some(w) = weak_c.upgrade() {
                    w.set_props_checksum("Computing BLAKE3…".into());
                }

                std::thread::spawn(move || {
                    let hash = ops::checksum::checksum_file(&path, ops::checksum::ChecksumAlg::Blake3)
                        .unwrap_or_else(|e| format!("Error: {}", e));

                    let hash_s: SharedString = hash.into();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = weak_cs.upgrade() {
                            w.set_props_checksum(hash_s);
                        }
                    });
                });
            }
        });
    }

    // ── Clipboard (Copy / Cut / Paste — Multi-select aware) ──────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_copy_selected(move || {
            let mut s = state_c.lock();
            let paths = selected_paths(&s);
            if !paths.is_empty() {
                let count = paths.len();
                let label = if count == 1 {
                    format!("Copied: {}", paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                } else {
                    format!("Copied {} items", count)
                };
                s.clipboard = Some(ClipboardItem { paths, mode: ClipboardMode::Copy });
                if let Some(w) = weak_c.upgrade() {
                    w.set_has_clipboard(true);
                    w.set_selected_info(label.into());
                }
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_cut_selected(move || {
            let mut s = state_c.lock();
            let paths = selected_paths(&s);
            if !paths.is_empty() {
                let count = paths.len();
                let label = if count == 1 {
                    format!("Cut: {}", paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                } else {
                    format!("Cut {} items", count)
                };
                s.clipboard = Some(ClipboardItem { paths, mode: ClipboardMode::Cut });
                if let Some(w) = weak_c.upgrade() {
                    w.set_has_clipboard(true);
                    w.set_selected_info(label.into());
                }
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_paste_clipboard(move || {
            let (clipboard_item, current_dir) = {
                let s = state_c.lock();
                (s.clipboard.clone(), s.current_dir.clone())
            };

            if let Some(clip) = clipboard_item {
                for src in &clip.paths {
                    if let Some(file_name) = src.file_name() {
                        let mut dest = current_dir.join(file_name);
                        // If same destination in Copy mode, generate " (copy)"
                        if clip.mode == ClipboardMode::Copy && dest.exists() {
                            let stem = src.file_stem().unwrap_or_default().to_string_lossy();
                            let ext = src.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                            let mut counter = 1;
                            dest = current_dir.join(format!("{} (copy){}", stem, ext));
                            while dest.exists() {
                                counter += 1;
                                dest = current_dir.join(format!("{} (copy {}){}", stem, counter, ext));
                            }
                        }

                        match clip.mode {
                            ClipboardMode::Copy => {
                                if src.is_dir() {
                                    let cancel = Arc::new(AtomicBool::new(false));
                                    let _ = ops::fileops::copy_files(vec![src.clone()], current_dir.clone(), cancel);
                                } else {
                                    let _ = std::fs::copy(src, &dest);
                                }
                            }
                            ClipboardMode::Cut => {
                                let _ = std::fs::rename(src, &dest);
                            }
                        }
                    }
                }

                if clip.mode == ClipboardMode::Cut {
                    state_c.lock().clipboard = None;
                    if let Some(w) = weak_c.upgrade() {
                        w.set_has_clipboard(false);
                    }
                }
                reload_directory(weak_c.clone(), state_c.clone(), current_dir);
            }
        });
    }

    // ── Open Terminal ────────────────────────────────────────────────────────
    {
        let state_c = state.clone();
        window.on_open_terminal(move || {
            let (dir, term) = {
                let s = state_c.lock();
                (s.current_dir.clone(), s.settings.terminal_cmd.clone())
            };
            let term = if term.trim().is_empty() { "kitty".to_string() } else { term };
            let spawned = if term == "kitty" {
                std::process::Command::new("kitty")
                    .arg("--directory")
                    .arg(&dir)
                    .spawn()
            } else {
                std::process::Command::new(&term)
                    .current_dir(&dir)
                    .spawn()
            };
            let _ = spawned
                .or_else(|_| {
                    std::process::Command::new("x-terminal-emulator")
                        .current_dir(&dir)
                        .spawn()
                })
                .or_else(|_| {
                    std::process::Command::new("xterm")
                        .current_dir(&dir)
                        .spawn()
                });
        });
    }

    // ── System-Wide Fuzzy Search ─────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let search_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
        window.on_run_global_search(move |query_str| {
            let query = query_str.trim().to_string();
            let seq = search_seq.fetch_add(1, Ordering::SeqCst) + 1;
            if query.len() < 2 {
                if let Some(w) = weak_c.upgrade() {
                    w.set_global_search_status("Type at least 2 characters…".into());
                    w.set_global_search_results(ModelRc::new(VecModel::default()));
                }
                return;
            }
            if let Some(w) = weak_c.upgrade() {
                w.set_global_search_status("Searching…".into());
            }

            let weak_s = weak_c.clone();
            let seq_ref = search_seq.clone();
            std::thread::spawn(move || {
                use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
                use nucleo_matcher::{Config, Matcher, Utf32Str};

                let mut roots: Vec<PathBuf> = Vec::new();
                if let Some(h) = dirs_next::home_dir() { roots.push(h); }
                if let Ok(user) = std::env::var("USER") {
                    let media = PathBuf::from(format!("/run/media/{}", user));
                    if media.is_dir() { roots.push(media); }
                }
                let mnt = PathBuf::from("/mnt");
                if mnt.is_dir() { roots.push(mnt); }

                let mut matcher = Matcher::new(Config::DEFAULT);
                let pattern = Pattern::parse(&query, CaseMatching::Ignore, Normalization::Smart);
                let mut matches: Vec<(u32, String, String, bool)> = Vec::new();

                for root in roots {
                    let walker = walkdir::WalkDir::new(&root)
                        .max_depth(6)
                        .into_iter()
                        .filter_entry(|e| {
                            let n = e.file_name().to_string_lossy();
                            !matches!(n.as_ref(), ".git" | "node_modules" | "target" | ".cache" | ".cargo" | ".dart_tool" | "__pycache__")
                        });
                    for entry in walker.flatten() {
                        if seq_ref.load(Ordering::SeqCst) != seq {
                            return;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let mut buf = Vec::new();
                        let hay = Utf32Str::new(&name, &mut buf);
                        if let Some(score) = pattern.score(hay, &mut matcher) {
                            let path_s = entry.path().display().to_string();
                            let is_dir = entry.file_type().is_dir();
                            matches.push((score, name, path_s, is_dir));
                            if matches.len() >= 400 {
                                break;
                            }
                        }
                    }
                }

                if seq_ref.load(Ordering::SeqCst) != seq {
                    return;
                }
                matches.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                matches.truncate(80);
                let count = matches.len();
                let ui_results: Vec<SearchResultData> = matches
                    .into_iter()
                    .map(|(_, name, path, is_dir)| SearchResultData {
                        name: name.into(),
                        path: path.into(),
                        is_dir,
                    })
                    .collect();

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak_s.upgrade() {
                        w.set_global_search_status(format!("{} results", count).into());
                        w.set_global_search_results(ModelRc::new(VecModel::from(ui_results)));
                    }
                });
            });
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_open_search_result(move |path_str, is_dir| {
            let p = PathBuf::from(path_str.as_str());
            let target_dir = if is_dir { p } else { p.parent().map(|d| d.to_path_buf()).unwrap_or(p) };
            if target_dir.is_dir() {
                navigate_to(weak_c.clone(), state_c.clone(), target_dir, true);
            }
        });
    }

    // ── Save Preview Toggle ──────────────────────────────────────────────────
    {
        let state_c = state.clone();
        window.on_save_preview(move |show| {
            let mut s = state_c.lock();
            s.settings.show_preview = show;
            save_settings(&s.settings);
        });
    }

    // ── Set Folder Color ─────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_set_folder_color(move |color_id| {
            let mut s = state_c.lock();
            if let Some(entry) = s.selected_idx.and_then(|i| s.displayed_entries.get(i).cloned()) {
                if entry.is_dir {
                    let key = entry.path.display().to_string();
                    if color_id == "default" {
                        s.settings.folder_colors.remove(&key);
                    } else {
                        s.settings.folder_colors.insert(key, color_id.to_string());
                    }
                    save_settings(&s.settings);
                    sync_selection_ui(&s, &weak_c);
                }
            }
        });
    }

    // ── Save Zoom Scale ──────────────────────────────────────────────────────
    {
        let state_c = state.clone();
        window.on_save_zoom(move |zoom| {
            let mut s = state_c.lock();
            s.settings.zoom_scale = zoom.clamp(0.75, 1.8);
            save_settings(&s.settings);
        });
    }

    // ── Save Settings ────────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_save_settings(move |theme, density, show_hidden, show_perms, show_git, show_status_bar, show_sidebar, folders_first, single_click_open, confirm_delete, terminal, editor, default_dir| {
            let (resort_needed, dir) = {
                let mut s = state_c.lock();
                let resort = s.settings.folders_first != folders_first || s.settings.theme != theme.as_str();
                let hidden_places = s.settings.hidden_places.clone();
                let places_order = s.settings.places_order.clone();
                let folder_colors = s.settings.folder_colors.clone();
                let show_preview = s.settings.show_preview;
                let zoom_scale = s.settings.zoom_scale;
                s.settings = VegaSettings {
                    theme: theme.to_string(),
                    density: density.to_string(),
                    show_hidden,
                    show_permissions: show_perms,
                    show_git,
                    show_status_bar,
                    show_sidebar,
                    show_preview,
                    folders_first,
                    single_click_open,
                    confirm_delete,
                    zoom_scale,
                    terminal_cmd: terminal.to_string(),
                    editor_cmd: editor.to_string(),
                    default_dir: default_dir.to_string(),
                    hidden_places,
                    places_order,
                    folder_colors,
                };
                save_settings(&s.settings);
                (resort, s.current_dir.clone())
            };
            if resort_needed {
                reload_directory(weak_c.clone(), state_c.clone(), dir);
            }
        });
    }

    // ── Open Folder as Root (Polkit / pkexec) ────────────────────────────────
    {
        let state_c = state.clone();
        window.on_open_as_root(move || {
            let dir = { state_c.lock().current_dir.clone() };
            if let Ok(exe) = std::env::current_exe() {
                let mut cmd = std::process::Command::new("pkexec");
                cmd.arg("env");
                for var in &["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
                    if let Ok(val) = std::env::var(var) {
                        cmd.arg(format!("{}={}", var, val));
                    }
                }
                cmd.arg(exe).arg(dir);
                let _ = cmd.spawn();
            }
        });
    }

    // ── Open Terminal At Specific Path ───────────────────────────────────────
    {
        let state_c = state.clone();
        window.on_open_terminal_at(move |path| {
            let dir = PathBuf::from(path.as_str());
            let term = { state_c.lock().settings.terminal_cmd.clone() };
            let term = if term.trim().is_empty() { "kitty".to_string() } else { term };
            let spawned = if term == "kitty" {
                std::process::Command::new("kitty").arg("--directory").arg(&dir).spawn()
            } else {
                std::process::Command::new(&term).current_dir(&dir).spawn()
            };
            let _ = spawned
                .or_else(|_| std::process::Command::new("x-terminal-emulator").current_dir(&dir).spawn())
                .or_else(|_| std::process::Command::new("xterm").current_dir(&dir).spawn());
        });
    }

    // ── Pin Specific Path ────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_pin_path(move |name, path| {
            let path_str = path.to_string();
            let name_str = name.to_string();
            let pinned_ui = {
                let mut s = state_c.lock();
                if !s.pins.iter().any(|p| p.path == path_str) {
                    s.pins.push(PinnedPlace { name: name_str, path: path_str });
                    save_pins(&s.pins);
                }
                s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect::<Vec<_>>()
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
            }
        });
    }

    // ── Hide Place from Sidebar ──────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_hide_place(move |path| {
            let path_str = path.to_string();
            let places = {
                let mut s = state_c.lock();
                if !s.settings.hidden_places.contains(&path_str) {
                    s.settings.hidden_places.push(path_str);
                    save_settings(&s.settings);
                }
                build_places(&s.settings.hidden_places, &s.settings.places_order)
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_places(ModelRc::new(VecModel::from(places)));
            }
        });
    }

    // ── Reset Hidden Places & Order ──────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_reset_hidden_places(move || {
            let places = {
                let mut s = state_c.lock();
                s.settings.hidden_places.clear();
                s.settings.places_order.clear();
                save_settings(&s.settings);
                build_places(&s.settings.hidden_places, &s.settings.places_order)
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_places(ModelRc::new(VecModel::from(places)));
            }
        });
    }

    // ── Rearrange Sidebar Places / Pinned (Move Up / Move Down) ──────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_move_place_up(move |path, is_pinned| {
            let path_str = path.to_string();
            let (pinned_ui, places_ui) = {
                let mut s = state_c.lock();
                if is_pinned {
                    if let Some(idx) = s.pins.iter().position(|p| p.path == path_str) {
                        if idx > 0 {
                            s.pins.swap(idx, idx - 1);
                            save_pins(&s.pins);
                        }
                    }
                } else {
                    let current_places = build_places(&s.settings.hidden_places, &s.settings.places_order);
                    let mut order: Vec<String> = current_places.iter().map(|p| p.path.to_string()).collect();
                    if let Some(idx) = order.iter().position(|p| p == &path_str) {
                        if idx > 0 {
                            order.swap(idx, idx - 1);
                            s.settings.places_order = order;
                            save_settings(&s.settings);
                        }
                    }
                }
                let pinned_ui: Vec<PlaceData> = s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect();
                let places_ui = build_places(&s.settings.hidden_places, &s.settings.places_order);
                (pinned_ui, places_ui)
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
                w.set_places(ModelRc::new(VecModel::from(places_ui)));
            }
        });
    }

    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_move_place_down(move |path, is_pinned| {
            let path_str = path.to_string();
            let (pinned_ui, places_ui) = {
                let mut s = state_c.lock();
                if is_pinned {
                    if let Some(idx) = s.pins.iter().position(|p| p.path == path_str) {
                        if idx + 1 < s.pins.len() {
                            s.pins.swap(idx, idx + 1);
                            save_pins(&s.pins);
                        }
                    }
                } else {
                    let current_places = build_places(&s.settings.hidden_places, &s.settings.places_order);
                    let mut order: Vec<String> = current_places.iter().map(|p| p.path.to_string()).collect();
                    if let Some(idx) = order.iter().position(|p| p == &path_str) {
                        if idx + 1 < order.len() {
                            order.swap(idx, idx + 1);
                            s.settings.places_order = order;
                            save_settings(&s.settings);
                        }
                    }
                }
                let pinned_ui: Vec<PlaceData> = s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect();
                let places_ui = build_places(&s.settings.hidden_places, &s.settings.places_order);
                (pinned_ui, places_ui)
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
                w.set_places(ModelRc::new(VecModel::from(places_ui)));
            }
        });
    }

    // ── Pin Current Folder to Sidebar ────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_pin_current(move || {
            let pinned_ui = {
                let mut s = state_c.lock();
                let path_str = s.current_dir.display().to_string();
                if !s.pins.iter().any(|p| p.path == path_str) {
                    let name = s.current_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_string());
                    s.pins.push(PinnedPlace { name, path: path_str });
                    save_pins(&s.pins);
                }
                s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect::<Vec<_>>()
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
            }
        });
    }

    // ── Pin Entry Folder to Sidebar (from Drag & Drop or Context Menu) ───────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_pin_entry(move |idx| {
            if idx < 0 { return; }
            let pinned_ui = {
                let mut s = state_c.lock();
                if let Some(entry) = s.displayed_entries.get(idx as usize).cloned() {
                    if entry.is_dir {
                        let path_str = entry.path.display().to_string();
                        if !s.pins.iter().any(|p| p.path == path_str) {
                            s.pins.push(PinnedPlace { name: entry.name, path: path_str });
                            save_pins(&s.pins);
                        }
                    }
                }
                s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect::<Vec<_>>()
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
            }
        });
    }

    // ── Unpin Path from Sidebar ──────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_unpin_path(move |path| {
            let path_str = path.to_string();
            let pinned_ui = {
                let mut s = state_c.lock();
                s.pins.retain(|p| p.path != path_str);
                save_pins(&s.pins);
                s.pins.iter().map(|p| PlaceData {
                    name: p.name.clone().into(),
                    path: p.path.clone().into(),
                    icon: "pin".into(),
                }).collect::<Vec<_>>()
            };
            if let Some(w) = weak_c.upgrade() {
                w.set_pinned(ModelRc::new(VecModel::from(pinned_ui)));
            }
        });
    }

    // ── Drag & Drop: Move Entry into Target Folder ───────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_move_entry_to(move |src_idx, dst_idx| {
            if src_idx < 0 || dst_idx < 0 || src_idx == dst_idx { return; }
            let (src_path, dst_dir, current_dir) = {
                let s = state_c.lock();
                let src = s.displayed_entries.get(src_idx as usize).map(|e| e.path.clone());
                let dst = s.displayed_entries.get(dst_idx as usize).filter(|e| e.is_dir).map(|e| e.path.clone());
                (src, dst, s.current_dir.clone())
            };
            if let (Some(src), Some(dst)) = (src_path, dst_dir) {
                if let Some(file_name) = src.file_name() {
                    let target = dst.join(file_name);
                    if !target.exists() {
                        if let Err(e) = std::fs::rename(&src, &target) {
                            if e.kind() == std::io::ErrorKind::PermissionDenied {
                                let _ = std::process::Command::new("pkexec")
                                    .arg("mv")
                                    .arg(&src)
                                    .arg(&target)
                                    .status();
                            }
                        }
                        reload_directory(weak_c.clone(), state_c.clone(), current_dir);
                    }
                }
            }
        });
    }

    // ── Refresh ──────────────────────────────────────────────────────────────
    {
        let weak_c = weak.clone();
        let state_c = state.clone();
        window.on_refresh(move || {
            let dir = { state_c.lock().current_dir.clone() };
            reload_directory(weak_c.clone(), state_c.clone(), dir);
        });
    }

    // ── Run Slint Event Loop ─────────────────────────────────────────────────
    window.run()?;
    Ok(())
}

/// Navigate to a directory: updates history, cancels any in-flight scan,
/// sets up real-time inotify watcher, and streams entries into Slint.
fn navigate_to(
    weak: slint::Weak<MainWindow>,
    state: Arc<Mutex<AppState>>,
    dir: PathBuf,
    push_history: bool,
) {
    let (cancel_token, show_hidden, folders_first, sort_by, sort_dir) = {
        let mut s = state.lock();

        s.cancel_token.store(true, Ordering::Relaxed);
        let new_token = Arc::new(AtomicBool::new(false));
        s.cancel_token = new_token.clone();

        s.current_dir = dir.clone();
        s.selected_idx = None;
        s.filter_query.clear();

        if push_history {
            if s.history.get(s.history_idx) != Some(&dir) {
                let keep_len = s.history_idx + 1;
                s.history.truncate(keep_len);
                s.history.push(dir.clone());
                s.history_idx = s.history.len() - 1;
            }
        }

        (new_token, s.show_hidden, s.settings.folders_first, s.sort_by, s.sort_dir)
    };

    // Update UI headers immediately
    if let Some(w) = weak.upgrade() {
        w.set_current_path(collapse_home(&dir).into());
        w.set_raw_current_path(dir.display().to_string().into());
        w.set_item_count("Loading…".into());
        w.set_selected_index(-1);
        w.set_selected_name("".into());
        w.set_is_selected_archive(false);
        w.set_selected_info("".into());
        w.set_git_branch("".into());

        if let Some(disk) = get_disk_free(&dir) {
            w.set_disk_info(disk.into());
        }
    }

    // Setup Real-Time inotify Watcher
    setup_watcher(&dir, weak.clone(), state.clone());

    // Background Directory Scan Pipeline
    scan_and_render(weak, state, dir, show_hidden, sort_by, sort_dir, cancel_token);
}

/// Reload current directory without resetting history or recreating the inotify watcher
fn reload_directory(
    weak: slint::Weak<MainWindow>,
    state: Arc<Mutex<AppState>>,
    dir: PathBuf,
) {
    let (cancel_token, show_hidden, sort_by, sort_dir) = {
        let mut s = state.lock();
        if s.current_dir != dir {
            return;
        }
        s.cancel_token.store(true, Ordering::Relaxed);
        let new_token = Arc::new(AtomicBool::new(false));
        s.cancel_token = new_token.clone();
        (new_token, s.show_hidden, s.sort_by, s.sort_dir)
    };

    scan_and_render(weak, state, dir, show_hidden, sort_by, sort_dir, cancel_token);
}

/// Core scanner and renderer used by both navigation and inotify reloads
fn scan_and_render(
    weak: slint::Weak<MainWindow>,
    state: Arc<Mutex<AppState>>,
    dir: PathBuf,
    show_hidden: bool,
    sort_by: SortBy,
    sort_dir: SortDir,
    cancel_token: Arc<AtomicBool>,
) {
    let dir_scan = dir.clone();
    let state_scan = state.clone();
    let weak_scan = weak.clone();
    let folders_first = state.lock().settings.folders_first;

    std::thread::spawn(move || {
        let config = ScanConfig {
            show_hidden,
            folders_first,
            sort_by,
            sort_dir,
            ..ScanConfig::default()
        };
        let rx = scan_directory(dir_scan.clone(), config, cancel_token);
        let mut collected: Vec<FileEntry> = Vec::new();

        loop {
            match rx.recv() {
                Ok(ScanEvent::Entries(batch)) => {
                    collected.extend(batch);
                }
                Ok(ScanEvent::Done { total }) => {
                    let mut s = state_scan.lock();
                    if s.current_dir != dir_scan {
                        return;
                    }
                    s.all_entries = collected.clone();

                    let query = s.filter_query.clone();
                    let displayed = if query.trim().is_empty() {
                        collected
                    } else {
                        core::filter::fuzzy_filter(&collected, &query)
                    };
                    s.displayed_entries = displayed.clone();

                    let folders_count = s.displayed_entries.iter().filter(|e| e.is_dir).count();
                    let files_count = s.displayed_entries.len().saturating_sub(folders_count);
                    let files_bytes: u64 = s.displayed_entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();

                    let folder_colors = s.settings.folder_colors.clone();
                    let count_str: SharedString = if query.trim().is_empty() {
                        format!("{} item{} ({} folder{}, {} file{} • {})",
                            total, if total == 1 { "" } else { "s" },
                            folders_count, if folders_count == 1 { "" } else { "s" },
                            files_count, if files_count == 1 { "" } else { "s" },
                            format_bytes(files_bytes)
                        ).into()
                    } else {
                        format!("{} of {} item{}", displayed.len(), total, if total == 1 { "" } else { "s" }).into()
                    };

                    let displayed_for_ui = displayed.clone();
                    let w_ref = weak_scan.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = w_ref.upgrade() {
                            let ui_rows = entries_to_slint_with_colors(&displayed_for_ui, &folder_colors);
                            w.set_item_count(count_str);
                            w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
                        }
                    });

                    spawn_thumbnail_loader(dir_scan.clone(), displayed, weak_scan.clone(), state_scan.clone());

                    // Asynchronously check Git status so large repos never block UI render
                    let weak_git = weak_scan.clone();
                    let state_git = state_scan.clone();
                    let dir_git = dir_scan.clone();
                    std::thread::spawn(move || {
                        if let Some(root) = core::git::find_repo_root(&dir_git) {
                            core::git::invalidate_cache(&root);
                            if let Some((branch, statuses)) = core::git::get_repo_status(&root) {
                                let branch_s: SharedString = branch.into();
                                let w_b = weak_git.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = w_b.upgrade() {
                                        w.set_git_branch(branch_s);
                                    }
                                });

                                let status_for = |entry: &FileEntry| -> GitStatus {
                                    if !entry.is_dir {
                                        return statuses.get(&entry.path).cloned().unwrap_or(GitStatus::None);
                                    }
                                    let mut best = GitStatus::None;
                                    for (p, gs) in &statuses {
                                        if p.starts_with(&entry.path) {
                                            best = match (&best, gs) {
                                                (GitStatus::Conflict, _) | (_, GitStatus::Conflict) => GitStatus::Conflict,
                                                (GitStatus::Modified, _) | (_, GitStatus::Modified) => GitStatus::Modified,
                                                (GitStatus::Staged, _) | (_, GitStatus::Staged) => GitStatus::Staged,
                                                (GitStatus::Untracked, _) | (_, GitStatus::Untracked) => GitStatus::Untracked,
                                                _ => gs.clone(),
                                            };
                                        }
                                    }
                                    best
                                };

                                let mut s = state_git.lock();
                                if s.current_dir == dir_git {
                                    for entry in &mut s.all_entries {
                                        entry.git_status = status_for(entry);
                                    }
                                    for entry in &mut s.displayed_entries {
                                        entry.git_status = status_for(entry);
                                    }
                                    let displayed_git = s.displayed_entries.clone();
                                    let folder_colors_git = s.settings.folder_colors.clone();
                                    let w_e = weak_git.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w) = w_e.upgrade() {
                                            let ui_rows = entries_to_slint_with_colors(&displayed_git, &folder_colors_git);
                                            w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
                                        }
                                    });
                                }
                            }
                        }
                    });
                    break;
                }
                Ok(ScanEvent::Error(err_msg)) => {
                    log::error!("Scan error: {}", err_msg);
                    let err_s: SharedString = format!("Error: {}", err_msg).into();
                    let w_ref = weak_scan.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = w_ref.upgrade() {
                            w.set_item_count(err_s);
                        }
                    });
                    break;
                }
                Err(_) => break,
            }
        }
    });
}

/// Setup real-time watcher on a directory with strict debouncing and recursion guards
fn setup_watcher(
    dir: &Path,
    weak: slint::Weak<MainWindow>,
    state: Arc<Mutex<AppState>>,
) {
    let mut s = state.lock();
    if let Some(ref handle) = s.watcher {
        if handle.dir == dir {
            return;
        }
    }

    s.watcher = None;

    match watch_directory(dir) {
        Ok((watcher, rx)) => {
            s.watcher = Some(WatcherHandle {
                dir: dir.to_path_buf(),
                _watcher: watcher,
            });
            drop(s);

            let weak_c = weak.clone();
            let state_c = state.clone();
            let dir_c = dir.to_path_buf();

            std::thread::spawn(move || {
                let mut last_event = Instant::now();
                while let Ok(event) = rx.recv() {
                    match event {
                        WatchEvent::Created(_) | WatchEvent::Removed(_) | WatchEvent::Renamed { .. } => {}
                        WatchEvent::Modified(_) => continue,
                    }

                    if last_event.elapsed() < Duration::from_millis(300) {
                        continue;
                    }
                    last_event = Instant::now();

                    let is_current = {
                        state_c.lock().current_dir == dir_c
                    };
                    if !is_current {
                        break;
                    }

                    let w_ref = weak_c.clone();
                    let s_ref = state_c.clone();
                    let d_ref = dir_c.clone();

                    let _ = slint::invoke_from_event_loop(move || {
                        reload_directory(w_ref, s_ref, d_ref);
                    });
                }
            });
        }
        Err(e) => {
            log::warn!("Could not watch directory {}: {}", dir.display(), e);
        }
    }
}

/// Copy string to the Wayland/X11 system clipboard using wl-copy / xclip
fn copy_to_system_clipboard(text: &str) {
    use std::io::Write;
    let _ = std::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            child.wait()
        })
        .or_else(|_| {
            std::process::Command::new("xclip")
                .arg("-selection")
                .arg("clipboard")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    child.wait()
                })
        });
}

/// Query free and total disk space using libc statvfs
fn get_disk_free(path: &Path) -> Option<String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
        let free_bytes = stat.f_bavail as u64 * stat.f_frsize as u64;
        let total_bytes = stat.f_blocks as u64 * stat.f_frsize as u64;
        Some(format!("Disk: {} free / {} total", format_bytes(free_bytes), format_bytes(total_bytes)))
    } else {
        None
    }
}

/// Build sidebar places with vector icon names, including mounted drives, respecting hidden & custom order
fn build_places(hidden: &[String], order: &[String]) -> Vec<PlaceData> {
    let mut places = Vec::new();

    if let Some(ref h) = dirs_next::home_dir() {
        places.push(PlaceData {
            name: "Home".into(),
            path: h.display().to_string().into(),
            icon: "home".into(),
        });
    }

    if let Some(p) = dirs_next::desktop_dir() {
        places.push(PlaceData {
            name: "Desktop".into(),
            path: p.display().to_string().into(),
            icon: "desktop".into(),
        });
    }

    if let Some(p) = dirs_next::document_dir() {
        places.push(PlaceData {
            name: "Documents".into(),
            path: p.display().to_string().into(),
            icon: "document".into(),
        });
    }

    if let Some(p) = dirs_next::download_dir() {
        places.push(PlaceData {
            name: "Downloads".into(),
            path: p.display().to_string().into(),
            icon: "download".into(),
        });
    }

    if let Some(p) = dirs_next::picture_dir() {
        places.push(PlaceData {
            name: "Pictures".into(),
            path: p.display().to_string().into(),
            icon: "image".into(),
        });
    }

    if let Some(p) = dirs_next::audio_dir() {
        places.push(PlaceData {
            name: "Music".into(),
            path: p.display().to_string().into(),
            icon: "audio".into(),
        });
    }

    if let Some(p) = dirs_next::video_dir() {
        places.push(PlaceData {
            name: "Videos".into(),
            path: p.display().to_string().into(),
            icon: "video".into(),
        });
    }

    // Mounted removable drives in /run/media/$USER, /media/$USER, and /mnt
    let user = std::env::var("USER").unwrap_or_default();
    let mut scan_bases: Vec<String> = vec!["/mnt".to_string()];
    if !user.is_empty() {
        scan_bases.push(format!("/run/media/{}", user));
        scan_bases.push(format!("/media/{}", user));
    }
    for base in &scan_bases {
        let p = Path::new(base);
        if p.is_dir() {
            if let Ok(entries) = std::fs::read_dir(p) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        places.push(PlaceData {
                            name: name.into(),
                            path: path.display().to_string().into(),
                            icon: "drive".into(),
                        });
                    }
                }
            }
        }
    }

    if let Some(data) = dirs_next::data_local_dir() {
        let trash_dir = data.join("Trash/files");
        places.push(PlaceData {
            name: "Trash".into(),
            path: trash_dir.display().to_string().into(),
            icon: "trash".into(),
        });
    }

    places.push(PlaceData {
        name: "File System".into(),
        path: "/".into(),
        icon: "drive".into(),
    });

    let mut visible: Vec<PlaceData> = places
        .into_iter()
        .filter(|p| !hidden.contains(&p.path.to_string()))
        .collect();

    if !order.is_empty() {
        visible.sort_by_key(|p| {
            order
                .iter()
                .position(|o| o == p.path.as_str())
                .unwrap_or(usize::MAX)
        });
    }
    visible
}

/// Choose a vector icon name for a file entry based on category, directory, or symlink
fn category_icon(cat: &FileCategory, is_dir: bool, is_symlink: bool) -> &'static str {
    if is_symlink {
        "symlink"
    } else if is_dir {
        "folder"
    } else {
        match cat {
            FileCategory::Code => "code",
            FileCategory::Document => "document",
            FileCategory::Image => "image",
            FileCategory::Video => "video",
            FileCategory::Audio => "audio",
            FileCategory::Archive => "archive",
            FileCategory::Executable => "executable",
            FileCategory::Data => "data",
            FileCategory::Directory => "folder",
            FileCategory::Unknown => "file",
        }
    }
}

/// Map FileCategory to its accent Color.
fn category_color(cat: &FileCategory) -> Color {
    match cat {
        FileCategory::Directory  => Color::from_rgb_u8(240, 240, 240),
        FileCategory::Code       => Color::from_rgb_u8(97,  210, 240),
        FileCategory::Document   => Color::from_rgb_u8(240, 210, 97),
        FileCategory::Image      => Color::from_rgb_u8(192, 97,  240),
        FileCategory::Video      => Color::from_rgb_u8(160, 97,  240),
        FileCategory::Audio      => Color::from_rgb_u8(97,  240, 180),
        FileCategory::Archive    => Color::from_rgb_u8(240, 160, 97),
        FileCategory::Executable => Color::from_rgb_u8(97,  240, 112),
        FileCategory::Data       => Color::from_rgb_u8(240, 126, 97),
        FileCategory::Unknown    => Color::from_rgb_u8(112, 112, 112),
    }
}

/// Map GitStatus to a short label string.
fn git_label(gs: &GitStatus) -> &'static str {
    match gs {
        GitStatus::None | GitStatus::Clean => "",
        GitStatus::Untracked => "U",
        GitStatus::Modified  => "M",
        GitStatus::Staged    => "S",
        GitStatus::Conflict  => "!",
    }
}

/// Map GitStatus to its Color.
fn git_color(gs: &GitStatus) -> Color {
    match gs {
        GitStatus::Untracked => Color::from_rgb_u8(97,  240, 112),
        GitStatus::Modified  => Color::from_rgb_u8(240, 210, 97),
        GitStatus::Staged    => Color::from_rgb_u8(97,  210, 240),
        GitStatus::Conflict  => Color::from_rgb_u8(240, 97,  97),
        _                    => Color::from_rgb_u8(85,  85,  85),
    }
}

fn folder_color_from_id(id: &str) -> Option<Color> {
    match id {
        "blue"    => Some(Color::from_rgb_u8(96, 165, 250)),
        "emerald" => Some(Color::from_rgb_u8(52, 211, 153)),
        "amber"   => Some(Color::from_rgb_u8(251, 191, 36)),
        "rose"    => Some(Color::from_rgb_u8(251, 113, 133)),
        "violet"  => Some(Color::from_rgb_u8(167, 139, 250)),
        "cyan"    => Some(Color::from_rgb_u8(34, 211, 238)),
        _         => None,
    }
}

/// Convert FileEntry slice into Slint EntryData structs.
fn entries_to_slint(entries: &[FileEntry]) -> Vec<EntryData> {
    entries_to_slint_with_colors(entries, &HashMap::new())
}

fn entries_to_slint_with_colors(entries: &[FileEntry], folder_colors: &HashMap<String, String>) -> Vec<EntryData> {
    entries
        .iter()
        .map(|e| {
            let custom = if e.is_dir {
                folder_colors
                    .get(&e.path.display().to_string())
                    .and_then(|id| folder_color_from_id(id))
            } else {
                None
            };
            EntryData {
                name:             e.name.clone().into(),
                icon:             category_icon(&e.category, e.is_dir, e.is_symlink).into(),
                size:             if e.is_dir { "—".into() } else { format_bytes(e.size).into() },
                modified:         format_modified(e.modified).into(),
                permissions:      e.permissions.clone().into(),
                git_label:        git_label(&e.git_status).into(),
                name_color:       custom.unwrap_or_else(|| category_color(&e.category)),
                git_color:        git_color(&e.git_status),
                is_dir:           e.is_dir,
                selected:         e.selected,
                has_custom_color: custom.is_some(),
                has_thumbnail:    false,
                thumbnail:        slint::Image::default(),
            }
        })
        .collect()
}

fn is_previewable_image(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
}

fn is_previewable_text(cat: &FileCategory, ext: &str) -> bool {
    matches!(cat, FileCategory::Code | FileCategory::Data)
        || matches!(ext, "txt" | "md" | "log" | "conf" | "ini" | "env" | "gitignore" | "slint" | "lua" | "css" | "rasi")
}

fn spawn_thumbnail_loader(
    dir: PathBuf,
    entries: Vec<FileEntry>,
    weak: slint::Weak<MainWindow>,
    state: Arc<Mutex<AppState>>,
) {
    let image_indices: Vec<(usize, PathBuf)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_dir && e.size > 0 && e.size < 15 * 1024 * 1024 && is_previewable_image(&e.extension))
        .map(|(i, e)| (i, e.path.clone()))
        .collect();

    if image_indices.is_empty() {
        return;
    }

    std::thread::spawn(move || {
        use slint::Model;
        for (idx, path) in image_indices {
            if state.lock().current_dir != dir {
                break;
            }
            if std::fs::metadata(&path).map(|m| m.is_file() && m.len() < 5 * 1024 * 1024).unwrap_or(false) {
                let weak_c = weak.clone();
                let state_c = state.clone();
                let dir_c = dir.clone();
                let path_c = path.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if state_c.lock().current_dir != dir_c {
                        return;
                    }
                    if let Some(win) = weak_c.upgrade() {
                        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            slint::Image::load_from_path(&path_c)
                        }));
                        if let Ok(Ok(slint_img)) = loaded {
                            let model = win.get_entries();
                            if let Some(vec_model) = model.as_any().downcast_ref::<VecModel<EntryData>>() {
                                if let Some(mut row) = vec_model.row_data(idx) {
                                    row.thumbnail = slint_img;
                                    row.has_thumbnail = true;
                                    vec_model.set_row_data(idx, row);
                                }
                            }
                        }
                    }
                });
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        }
    });
}

fn update_preview_pane(entry_opt: Option<FileEntry>, weak: &slint::Weak<MainWindow>) {
    let Some(w) = weak.upgrade() else { return; };
    let Some(entry) = entry_opt else {
        w.set_preview_title("No selection".into());
        w.set_preview_kind("".into());
        w.set_preview_meta("".into());
        w.set_preview_text("".into());
        w.set_preview_has_image(false);
        return;
    };

    let meta_str = format!(
        "{} • {}\nModified: {}\nPerms: {}",
        if entry.is_dir { "Folder".to_string() } else { format_bytes(entry.size) },
        if entry.is_dir { "Directory".to_string() } else { format!("{:?}", entry.category) },
        format_modified(entry.modified),
        entry.permissions
    );

    w.set_preview_title(entry.name.clone().into());
    w.set_preview_kind(if entry.is_dir { "Folder".into() } else { "File".into() });
    w.set_preview_meta(meta_str.into());
    w.set_preview_has_image(false);
    w.set_preview_text("".into());

    if entry.is_dir {
        let count = std::fs::read_dir(&entry.path).map(|d| d.count()).unwrap_or(0);
        w.set_preview_meta(format!("Folder • {} items\nModified: {}\nPerms: {}", count, format_modified(entry.modified), entry.permissions).into());
    } else if is_previewable_image(&entry.extension) && entry.size < 12 * 1024 * 1024 {
        let path_p = entry.path.clone();
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slint::Image::load_from_path(&path_p)
        }));
        match loaded {
            Ok(Ok(slint_img)) => {
                w.set_preview_image(slint_img);
                w.set_preview_has_image(true);
            }
            Ok(Err(e)) => {
                w.set_preview_text(format!("Image preview error: {}", e).into());
            }
            Err(_) => {
                w.set_preview_text("Image preview failed (corrupt or unsupported image)".into());
            }
        }
    } else if is_previewable_text(&entry.category, &entry.extension) {
        let path = entry.path.clone();
        let weak_p = weak.clone();
        std::thread::spawn(move || {
            if let Ok(bytes) = std::fs::read(&path) {
                let slice = &bytes[..bytes.len().min(4096)];
                let text = String::from_utf8_lossy(slice).lines().take(30).collect::<Vec<_>>().join("\n");
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = weak_p.upgrade() {
                        win.set_preview_text(text.into());
                    }
                });
            }
        });
    }
}

fn open_archive_modal(weak: slint::Weak<MainWindow>, path: PathBuf) {
    let Some(fmt) = ops::archive::ArchiveFormat::from_path(&path) else { return; };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(w) = weak.upgrade() {
        w.set_archive_name(name.into());
        w.set_archive_status("Reading archive…".into());
        w.set_archive_entries(ModelRc::new(VecModel::default()));
        w.set_archive_visible(true);
    }
    std::thread::spawn(move || {
        let res = ops::archive::list_contents(&path, fmt);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                match res {
                    Ok(items) => {
                        let count = items.len();
                        let ui_items: Vec<ArchiveEntryData> = items
                            .into_iter()
                            .map(|it| ArchiveEntryData {
                                name: it.name.into(),
                                size: if it.is_dir { "—".into() } else { format_bytes(it.size).into() },
                                is_dir: it.is_dir,
                            })
                            .collect();
                        w.set_archive_status(format!("{} items", count).into());
                        w.set_archive_entries(ModelRc::new(VecModel::from(ui_items)));
                    }
                    Err(e) => {
                        w.set_archive_status(format!("Error: {}", e).into());
                    }
                }
            }
        });
    });
}

fn selected_paths(s: &AppState) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = s.displayed_entries.iter().filter(|e| e.selected).map(|e| e.path.clone()).collect();
    if paths.is_empty() {
        if let Some(e) = s.selected_idx.and_then(|i| s.displayed_entries.get(i)) {
            paths.push(e.path.clone());
        }
    }
    paths
}

fn apply_cursor_move(s: &mut AppState, new_idx: usize, shift: bool) {
    let len = s.displayed_entries.len();
    if new_idx >= len { return; }
    if shift {
        let anchor = s.anchor_idx.unwrap_or(new_idx).min(len - 1);
        let (lo, hi) = if anchor <= new_idx { (anchor, new_idx) } else { (new_idx, anchor) };
        for (i, e) in s.displayed_entries.iter_mut().enumerate() {
            e.selected = i >= lo && i <= hi;
        }
    } else {
        for (i, e) in s.displayed_entries.iter_mut().enumerate() {
            e.selected = i == new_idx;
        }
        s.anchor_idx = Some(new_idx);
    }
    s.selected_idx = Some(new_idx);
}

fn sync_selection_ui(s: &AppState, weak: &slint::Weak<MainWindow>) {
    use slint::Model;
    let ui_rows = entries_to_slint_with_colors(&s.displayed_entries, &s.settings.folder_colors);
    let selected_count = s.displayed_entries.iter().filter(|e| e.selected).count();
    let total_bytes: u64 = s.displayed_entries.iter().filter(|e| e.selected && !e.is_dir).map(|e| e.size).sum();

    let (sel_idx, sel_name, is_archive, info) = if selected_count > 1 {
        let idx = s.selected_idx.map(|i| i as i32).unwrap_or(-1);
        let name = s.selected_idx.and_then(|i| s.displayed_entries.get(i)).map(|e| e.name.clone()).unwrap_or_default();
        (idx, name, false, format!("{} items selected ({})", selected_count, format_bytes(total_bytes)))
    } else if let Some(idx) = s.selected_idx.and_then(|i| if i < s.displayed_entries.len() && s.displayed_entries[i].selected { Some(i) } else { s.displayed_entries.iter().position(|e| e.selected) }) {
        let e = &s.displayed_entries[idx];
        let is_arch = !e.is_dir && ops::archive::ArchiveFormat::from_path(&e.path).is_some();
        let info = format!(
            "{} ({} • {} • {})",
            e.name,
            if e.is_dir { "Folder".into() } else { format_bytes(e.size) },
            e.permissions,
            format_modified(e.modified)
        );
        (idx as i32, e.name.clone(), is_arch, info)
    } else {
        (-1, String::new(), false, String::new())
    };

    if let Some(w) = weak.upgrade() {
        let existing = w.get_entries();
        if let Some(vec_model) = existing.as_any().downcast_ref::<VecModel<EntryData>>() {
            if vec_model.row_count() == ui_rows.len() {
                for (i, row) in ui_rows.into_iter().enumerate() {
                    vec_model.set_row_data(i, row);
                }
            } else {
                w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
            }
        } else {
            w.set_entries(ModelRc::new(VecModel::from(ui_rows)));
        }
        w.set_selected_index(sel_idx);
        w.set_selected_name(sel_name.into());
        w.set_is_selected_archive(is_archive);
        w.set_selected_info(info.into());
    }

    let preview_entry = if selected_count == 1 || sel_idx >= 0 {
        s.displayed_entries.get(sel_idx.max(0) as usize).cloned()
    } else {
        None
    };
    update_preview_pane(preview_entry, weak);
}
