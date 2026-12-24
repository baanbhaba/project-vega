use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::config::VegaSettings;
use vega::core::entry::FileEntry;
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{scan_directory, ScanConfig, ScanEvent};
use vega::core::state_store::WorkspaceState;
use vega::ops::archive::{compress, extract, ArchiveFormat};
use vega::ops::fileops::{create_directory, create_file};
use vega::ops::queue::OperationQueue;

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b5_{}_{}_{}",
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
fn b5_archive_extract_readonly_and_existing_file_collision() {
    let sb = Sb::new("arch_b5");
    let src = sb.0.join("hello.txt");
    fs::write(&src, b"hi").unwrap();
    let z = sb.0.join("a.zip");
    compress(vec![src], &z, ArchiveFormat::Zip, None).unwrap();

    // Extract onto an existing regular file instead of directory -> must fail cleanly
    let existing_file = sb.0.join("not_a_dir");
    create_file(&existing_file).unwrap();
    assert!(extract(&z, &existing_file, ArchiveFormat::Zip, None).is_err());

    // Extract into read-only directory (non-root)
    if unsafe { libc::geteuid() } != 0 {
        let ro_dir = sb.0.join("ro_out");
        create_directory(&ro_dir).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(extract(&z, &ro_dir, ArchiveFormat::Zip, None).is_err());
    }
}

#[test]
fn b5_search_hidden_exact_and_inaccessible_dirs() {
    let sb = Sb::new("search_b5");
    let hdir = sb.0.join(".hidden_dir");
    create_directory(&hdir).unwrap();
    fs::write(hdir.join("ExactMatch.rs"), b"fn x(){}").unwrap();
    fs::write(sb.0.join("ExactMatch.rs"), b"fn y(){}").unwrap();

    let rx = scan_directory(
        sb.0.clone(),
        ScanConfig { show_hidden: true, ..Default::default() },
        Arc::new(AtomicBool::new(false)),
    );
    let mut entries: Vec<FileEntry> = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert!(entries.iter().any(|e| e.name == ".hidden_dir"));
    let exact = fuzzy_filter(&entries, "ExactMatch.rs");
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].name, "ExactMatch.rs");
}

#[test]
fn b5_corrupt_and_readonly_config_graceful_handling() {
    let sb = Sb::new("cfg_b5");
    let cfg_file = sb.0.join("ws.json");
    let ws = WorkspaceState::default();
    ws.save_to_file(&cfg_file).unwrap();

    if unsafe { libc::geteuid() } != 0 {
        fs::set_permissions(&cfg_file, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(ws.save_to_file(&cfg_file).is_err());
    }

    // Corrupt config & queue recovery
    let q_file = sb.0.join("q.json");
    fs::write(&q_file, b"\x00\xFFinvalid").unwrap();
    assert!(OperationQueue::load_or_recover(&q_file).jobs.is_empty());

    let parsed: VegaSettings = serde_json::from_str("null").unwrap_or_default();
    assert_eq!(parsed.theme, "obsidian");
}

#[test]
fn b5_malformed_image_and_misleading_extension_entry() {
    let sb = Sb::new("prev_b5");
    let fake_png = sb.0.join("not_really.png");
    fs::write(&fake_png, b"plain text pretending to be png").unwrap();
    let entry = FileEntry::from_path(fake_png.clone()).unwrap();
    assert_eq!(entry.extension, "png");
    // Ensure FileEntry::from_path on empty & disappearing file doesn't panic
    let empty = sb.0.join("empty.txt");
    create_file(&empty).unwrap();
    assert_eq!(FileEntry::from_path(empty.clone()).unwrap().size, 0);
    fs::remove_file(&empty).unwrap();
    assert!(FileEntry::from_path(empty).is_err());
}
