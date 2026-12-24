use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::config::VegaSettings;
use vega::core::tags::{load_tags_for, FileTags};
use vega::ops::fileops::{copy_files, create_directory, create_file, move_files, OpResult};
use vega::ops::history::{OperationHistory, UndoAction};
use vega::ops::rename::{apply_rename, preview_rename, BulkRenameConfig};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_dt_{}_{}_{}",
            tag,
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Sb {
    fn drop(&mut self) {
        for e in walkdir::WalkDir::new(&self.0).into_iter().flatten() {
            if let Ok(m) = e.metadata() {
                let mut perms = m.permissions();
                perms.set_mode(perms.mode() | 0o700);
                let _ = fs::set_permissions(e.path(), perms);
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sec20_desktop_entry_and_headless_launch_safety() {
    if let Some(home) = dirs_next::home_dir() {
        let desktop = home.join(".local/share/applications/vega.desktop");
        if desktop.exists() {
            let content = fs::read_to_string(&desktop).unwrap();
            assert!(content.contains("[Desktop Entry]"));
            assert!(content.contains("Exec="));
        }
    }

    // Launching without graphical session (DISPLAY/WAYLAND_DISPLAY unset) must not hang or segfault
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/vega");
    if bin.exists() {
        let out = Command::new(&bin)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .arg("/nonexistent/vega/start/dir")
            .output()
            .unwrap();
        // Should exit cleanly with non-zero error status (no graphical display), not crash with signal
        assert!(!out.status.success());
    }
}

#[test]
fn sec24_tags_invalid_config_values_and_readonly_parent() {
    let sb = Sb::new("cfg_tags");
    load_tags_for(&sb.0);
    let t = FileTags { color: Some("blue".into()), kanban: Some("Doing".into()), labels: vec!["urgent".into()] };
    assert_eq!(t.labels.len(), 1);

    // Invalid configuration values (e.g. negative zoom, unknown theme)
    let bad: VegaSettings = serde_json::from_str(r#"{"zoom_scale": -5.0, "theme": "unknown_xyz"}"#).unwrap();
    assert_eq!(bad.zoom_scale.clamp(0.75, 1.8), 0.75);

    // Create directory without parent permissions (non-root)
    if unsafe { libc::geteuid() } != 0 {
        let ro_parent = sb.0.join("ro_parent");
        create_directory(&ro_parent).unwrap();
        fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(create_directory(&ro_parent.join("nested/sub")).is_err());
    }
}

#[test]
fn sec8_16_history_move_dir_and_empty_queues() {
    let sb = Sb::new("hist_move");
    let mut hist = OperationHistory::default();

    let d = sb.0.join("created_dir");
    create_directory(&d).unwrap();
    hist.record(UndoAction::CreateDir(d.clone()));
    assert!(hist.undo().unwrap().is_some());
    assert!(!d.exists());
    assert!(hist.redo().unwrap().is_some());
    assert!(d.is_dir());

    // Move undo & redo
    let src = sb.0.join("m1.txt");
    let dst = sb.0.join("m2.txt");
    create_file(&src).unwrap();
    fs::rename(&src, &dst).unwrap();
    hist.record(UndoAction::Move { pairs: vec![(src.clone(), dst.clone())] });
    assert!(hist.undo().unwrap().is_some());
    assert!(src.exists() && !dst.exists());

    // Empty copy/move list completes cleanly
    let rx_cp = copy_files(vec![], sb.0.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_cp.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    let rx_mv = move_files(vec![], sb.0.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_mv.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }

    // Bulk rename case-insensitive capture groups
    let r1 = sb.0.join("DOC_Alpha.txt");
    create_file(&r1).unwrap();
    let ops = preview_rename(
        &[r1],
        &BulkRenameConfig {
            pattern: r"doc_(\w+)".into(),
            replacement: "file_$1".into(),
            case_insensitive: true,
            name_only: true,
        },
    ).unwrap();
    assert!(apply_rename(&ops).is_empty());
    assert!(sb.0.join("file_Alpha.txt").exists());
}
