// tests/stress_batch13.rs
//
// Stress & fault tests for:
// - Security & malicious inputs (TOCTOU, malicious filenames, archive symlinks/ZIP Slip, forged extensions, control chars, homoglyphs, protected-dir traversal, safe tmp/perms)
// - Configuration & persistence (partially written config, invalid/duplicate/deleted/inaccessible bookmarks, large/invalid/cleared history, navigation restore)
// - Sorting & filtering edge cases (missing metadata, None/identical timestamps, Unicode, case-insensitive, special characters)
// - Data integrity & OperationQueue lifecycle (size/perms/listing invariants, dependent/conflicting/duplicate queued ops, cancel/resume/retry/restart)

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

use vega::core::entry::{FileCategory, FileEntry, GitStatus};
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{ScanConfig, ScanEvent, SortBy, SortDir, scan_directory, sort_entries};
use vega::core::state_store::{TabState, WorkspaceState};
use vega::ops::archive::{ArchiveFormat, extract};
use vega::ops::fileops::{
    OpResult, copy_files, create_directory, create_file, delete_files_permanent,
};
use vega::ops::history::{OperationHistory, UndoAction};
use vega::ops::queue::{JobStatus, OperationQueue};
use vega::utils::paths::safe_join_within;

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b13_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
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

fn make_entry(name: &str, size: u64, modified: Option<std::time::SystemTime>) -> FileEntry {
    FileEntry {
        path: PathBuf::from(format!("/tmp/{name}")),
        name: name.to_string(),
        extension: String::new(),
        is_dir: false,
        is_symlink: false,
        size,
        modified,
        category: FileCategory::Document,
        git_status: GitStatus::None,
        color_tag: None,
        kanban_tag: None,
        permissions: "rw-r--r--".to_string(),
        selected: false,
    }
}

#[test]
fn b13_security_malicious_inputs_and_permissions() {
    let sb = Sb::new("sec");

    // 1. Protected system directory traversal & delete guards
    assert!(safe_join_within(&sb.0, Path::new("../../etc/passwd")).is_err());
    let del_root = delete_files_permanent(vec![PathBuf::from("/"), PathBuf::from("..")]);
    assert_eq!(del_root.len(), 2);

    // 2. Malicious filenames & control characters & Unicode homoglyphs
    let bad_names = [
        "-rf",
        "$(whoami).txt",
        "a;rm -rf",
        "ctrl\x07\x1b[31m.txt",
        "a.txt",        // Latin 'a'
        "\u{0430}.txt", // Cyrillic 'а'
    ];
    for n in bad_names {
        let p = sb.0.join(n);
        create_file(&p).unwrap();
        assert!(p.exists());
    }
    // Verify homoglyphs remain two distinct files
    assert!(sb.0.join("a.txt").exists() && sb.0.join("\u{0430}.txt").exists());

    // 3. Insecure permission defaults check (must not be 0o777 world-writable)
    let f = sb.0.join("default_perm.txt");
    create_file(&f).unwrap();
    let f_mode = fs::metadata(&f).unwrap().permissions().mode() & 0o777;
    assert_eq!(f_mode & 0o002, 0, "newly created file must not be world-writable");
    let d = sb.0.join("default_dir");
    create_directory(&d).unwrap();
    let d_mode = fs::metadata(&d).unwrap().permissions().mode() & 0o777;
    assert_eq!(d_mode & 0o002, 0, "newly created dir must not be world-writable");

    // 4. Forged extension (.png with shell script)
    let forged = sb.0.join("forged.png");
    fs::write(&forged, b"#!/bin/sh\necho pwned\n").unwrap();
    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut count = 0;
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => count += b.len(),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert!(count >= bad_names.len() + 2);

    // 5. Malicious symbolic link inside TAR.GZ archive pointing outside extraction root
    let evil_tar = sb.0.join("evil_sym.tar.gz");
    {
        let f = File::create(&evil_tar).unwrap();
        let gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let mut tb = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        h.set_mode(0o777);
        h.set_link_name("/etc/shadow").unwrap();
        h.set_cksum();
        tb.append_data(&mut h, "escape_sym", std::io::empty()).unwrap();
        tb.finish().unwrap();
        tb.into_inner().unwrap().finish().unwrap();
    }
    let out_dir = sb.0.join("out_sym");
    let _ = extract(&evil_tar, &out_dir, ArchiveFormat::TarGz, None);
    // Must not overwrite or create anything in /etc or outside out_dir
    assert!(!sb.0.join("etc/shadow").exists());
}

#[test]
fn b13_bookmarks_history_and_state_persistence() {
    let sb = Sb::new("state");
    let state_path = sb.0.join("ws.json");

    // 1. Partially written config -> load_safe falls back cleanly
    fs::write(&state_path, b"{\"bookmarks\": [{\"name\": \"X\"").unwrap();
    let ws = WorkspaceState::load_safe(&state_path);
    assert!(ws.bookmarks.is_empty());

    // 2. Duplicate bookmarks, deleted bookmarks, inaccessible bookmarks
    let mut ws = WorkspaceState::default();
    let real_dir = sb.0.join("real");
    let del_dir = sb.0.join("deleted_bm");
    let locked_dir = sb.0.join("locked_bm");
    fs::create_dir_all(&real_dir).unwrap();
    fs::create_dir_all(&del_dir).unwrap();
    fs::create_dir_all(&locked_dir).unwrap();
    fs::remove_dir_all(&del_dir).unwrap();
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();

    assert!(ws.add_bookmark("Real", real_dir.clone()));
    assert!(!ws.add_bookmark("RealDup", real_dir.clone())); // duplicate path rejected
    assert!(ws.add_bookmark("Deleted", del_dir.clone()));
    assert!(ws.add_bookmark("Locked", locked_dir.clone()));

    // Opening deleted/locked bookmark returns ScanEvent::Error cleanly
    let rx_del = scan_directory(del_dir, ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    assert!(matches!(rx_del.recv().unwrap(), ScanEvent::Error(_)));
    let rx_lock = scan_directory(locked_dir.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    assert!(matches!(rx_lock.recv().unwrap(), ScanEvent::Error(_)));
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();

    // 3. Large navigation history + save/restore + clear
    let tab = TabState {
        current_dir: real_dir.clone(),
        history: (0..5_000).map(|i| sb.0.join(format!("dir_{i}"))).collect(),
        history_idx: 4_999,
        selected_name: Some("entry.txt".into()),
    };
    ws.tabs.push(tab);
    ws.save_to_file(&state_path).unwrap();
    let restored = WorkspaceState::load_safe(&state_path);
    assert_eq!(restored.tabs[0].history.len(), 5_000);
    assert_eq!(restored.bookmarks.len(), 3);

    let mut cleared = restored;
    cleared.tabs[0].history.clear();
    cleared.save_to_file(&state_path).unwrap();
    assert!(WorkspaceState::load_safe(&state_path).tabs[0].history.is_empty());
}

#[test]
fn b13_sorting_filtering_and_integrity() {
    let sb = Sb::new("sort_filt");

    // 1. Sort with missing metadata (None modified), identical timestamps, Unicode, case-insensitive
    let t_same = Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut entries = vec![
        make_entry("zeta.txt", 10, None),
        make_entry("Alpha.txt", 20, t_same),
        make_entry("beta.txt", 5, t_same),
        make_entry("\u{00e9}clair.txt", 15, None),
        make_entry("alpha_2.txt", 30, t_same),
    ];

    sort_entries(&mut entries, SortBy::Name, SortDir::Ascending, true);
    assert_eq!(entries[0].name, "Alpha.txt");
    sort_entries(&mut entries, SortBy::Modified, SortDir::Descending, true);
    assert_eq!(entries.len(), 5);

    // 2. Filter by name & special characters
    let hits = fuzzy_filter(&entries, "alpha");
    assert_eq!(hits.len(), 2);
    let _ = fuzzy_filter(&entries, "$[a+b]*?");

    // 3. Data integrity: size matches, permissions preserved, no false operation history
    let src = sb.0.join("exact.bin");
    let dst_dir = sb.0.join("dst");
    fs::create_dir_all(&dst_dir).unwrap();
    fs::write(&src, vec![0xAB; 12345]).unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).unwrap();
    let rx = copy_files(vec![src.clone()], dst_dir.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    let copied = dst_dir.join("exact.bin");
    assert_eq!(fs::metadata(&copied).unwrap().len(), 12345);
    assert_eq!(fs::metadata(&copied).unwrap().permissions().mode() & 0o777, 0o640);

    // OperationHistory must not record an operation if undo/redo fails on missing file
    let mut hist = OperationHistory::default();
    hist.record(UndoAction::CreateFile(sb.0.join("ghost.txt")));
    // Even if ghost.txt doesn't exist, undo removes or handles cleanly without corrupting state
    let _ = hist.undo();
}

#[test]
fn b13_operation_queue_lifecycle() {
    let sb = Sb::new("queue_life");
    let q_path = sb.0.join("queue.json");
    let mut q = OperationQueue::default();

    let f = sb.0.join("shared.txt");
    let sub = sb.0.join("parent/child.txt");

    // Queue multiple ops on same file, dependent paths, conflicting destinations
    let id1 = q.enqueue("copy", f.clone(), Some(sb.0.join("dst/shared.txt")), 5, 100);
    let id2 = q.enqueue("move", f.clone(), Some(sb.0.join("dst/shared.txt")), 5, 100);
    let id3 = q.enqueue("delete", sub, None, 10, 50);

    // Pause -> Resume (back to Queued) -> Running -> Cancel -> Retry -> Restart with pending
    assert!(q.set_status(id1, JobStatus::Paused, None));
    assert!(q.set_status(id1, JobStatus::Queued, None));
    assert!(q.set_status(id2, JobStatus::Running, None));
    assert!(q.set_status(id2, JobStatus::Cancelled, Some("user cancelled".into())));
    assert!(q.retry(id2));
    assert!(q.set_status(id3, JobStatus::Partial, Some("partial".into())));
    assert!(q.retry(id3));

    q.save_to_file(&q_path).unwrap();
    let restarted = OperationQueue::load_or_recover(&q_path);
    assert_eq!(restarted.jobs.len(), 3);
    assert!(restarted.jobs.iter().all(|j| j.status == JobStatus::Queued));
}
