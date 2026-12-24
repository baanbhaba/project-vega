// tests/stress_batch16.rs
//
// Stress & fault tests for:
// - Filter by type (FileCategory / filter_by_extension)
// - Selection persistence across restart (TabState.selected_name)
// - Default restoration & invalid sorting preferences in VegaSettings
// - Command injection resistance through file/symlink metadata
// - Fault injection (corrupted metadata + concurrent filesystem modifications)

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::config::VegaSettings;
use vega::core::entry::FileCategory;
use vega::core::filter::filter_by_extension;
use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::core::state_store::{TabState, WorkspaceState};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b16_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Sb {
    fn drop(&mut self) {
        for e in walkdir::WalkDir::new(&self.0).into_iter().flatten() {
            if let Ok(m) = fs::symlink_metadata(e.path()) {
                if !m.file_type().is_symlink() {
                    let mut perms = m.permissions();
                    perms.set_mode(perms.mode() | 0o700);
                    let _ = fs::set_permissions(e.path(), perms);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn b16_filter_by_type_selection_restore_and_settings_defaults() {
    let sb = Sb::new("filt_state");

    // 1. Filter by type / extension
    fs::write(sb.0.join("a.rs"), b"fn main() {}").unwrap();
    fs::write(sb.0.join("b.png"), b"png").unwrap();
    fs::create_dir_all(sb.0.join("sub")).unwrap();

    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut entries = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    let code_entries: Vec<_> = entries.iter().filter(|e| e.category == FileCategory::Code).collect();
    assert_eq!(code_entries.len(), 1);
    assert_eq!(filter_by_extension(&entries, "png").len(), 1);

    // 2. Restore selection after restart
    let state_path = sb.0.join("ws.json");
    let ws = WorkspaceState {
        tabs: vec![TabState {
            current_dir: sb.0.clone(),
            history: vec![sb.0.clone()],
            history_idx: 0,
            selected_name: Some("a.rs".to_string()),
        }],
        ..WorkspaceState::default()
    };
    ws.save_to_file(&state_path).unwrap();
    let restored = WorkspaceState::load_safe(&state_path);
    assert_eq!(restored.tabs[0].selected_name.as_deref(), Some("a.rs"));

    // 3. Reinstallation defaults & invalid sorting preferences fallback
    let defaults = VegaSettings::default();
    assert!(!defaults.theme.is_empty());
    let bad_cfg = r#"{"sort_by": "nonexistent_sort_key_999", "theme": "obsidian"}"#;
    let parsed: VegaSettings = serde_json::from_str(bad_cfg).unwrap_or_default();
    assert_eq!(parsed.theme, "obsidian");
}

#[test]
fn b16_command_injection_metadata_and_concurrent_faults() {
    let sb = Sb::new("cmd_inj");
    let marker = sb.0.join("pwned_marker");

    // Symlink target & filename containing shell command injection payloads
    let payload_target = format!("$(touch {})", marker.display());
    let sym = sb.0.join("meta_sym");
    symlink(&payload_target, &sym).unwrap();
    fs::write(sb.0.join("`id`;touch pwned.txt"), b"x").unwrap();

    // Concurrent filesystem modifications while scanning
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let d_c = sb.0.clone();
    let mutator = thread::spawn(move || {
        let mut i = 0usize;
        while !stop_c.load(Ordering::Relaxed) {
            let p = d_c.join(format!("churn_{i}.tmp"));
            let _ = fs::write(&p, b"1");
            let _ = fs::remove_file(&p);
            i += 1;
        }
    });
    for _ in 0..20 {
        let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
        while let Ok(ev) = rx.recv() {
            if matches!(ev, ScanEvent::Done { .. } | ScanEvent::Error(_)) { break; }
        }
    }
    stop.store(true, Ordering::Relaxed);
    mutator.join().unwrap();

    assert!(!marker.exists(), "command injection in metadata must never execute");
}
