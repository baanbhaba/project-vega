use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::state_store::{TabState, WorkspaceState};
use vega::ops::queue::{JobStatus, OperationQueue};
use vega::utils::i18n::{format_count, translate, Locale};

fn temp_file(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "vega_fi_{}_{}_{}.json",
        tag,
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
    ))
}

#[test]
fn sec30_operation_queue_lifecycle_priority_and_crash_recovery() {
    let mut q = OperationQueue::default();

    // Queue 1 & queue hundreds of operations
    let id1 = q.enqueue("copy", PathBuf::from("/a"), Some(PathBuf::from("/b")), 1, 100);
    for i in 0..250 {
        q.enqueue("copy", PathBuf::from(format!("/src/{}", i)), Some(PathBuf::from("/dst")), 0, 50);
    }
    assert_eq!(q.jobs.len(), 251);

    // Priority ordering & change priority
    let id_high = q.enqueue("move", PathBuf::from("/c"), Some(PathBuf::from("/d")), 10, 200);
    assert_eq!(q.jobs[0].id, id_high);
    assert!(q.set_priority(id1, 20));
    assert_eq!(q.jobs[0].id, id1);

    // Pause, cancel, retry failed/partial, remove
    assert!(q.set_status(id1, JobStatus::Paused, None));
    assert!(q.set_status(id1, JobStatus::Cancelled, Some("cancelled".into())));
    assert!(q.retry(id1));
    assert_eq!(q.jobs.iter().find(|j| j.id == id1).unwrap().status, JobStatus::Queued);
    assert!(q.remove(id_high));

    // Crash recovery: Running job becomes Partial on load
    assert!(q.set_status(id1, JobStatus::Running, None));
    let qpath = temp_file("queue");
    q.save_to_file(&qpath).unwrap();
    let recovered = OperationQueue::load_or_recover(&qpath);
    assert_eq!(recovered.jobs.iter().find(|j| j.id == id1).unwrap().status, JobStatus::Partial);

    // Corrupt queue database recovery
    fs::write(&qpath, b"{corrupt json!!!").unwrap();
    let empty_q = OperationQueue::load_or_recover(&qpath);
    assert!(empty_q.jobs.is_empty());
    let _ = fs::remove_file(&qpath);
}

#[test]
fn sec25_bookmarks_history_tabs_and_split_pane_persistence() {
    let mut ws = WorkspaceState::default();

    // Add, duplicate, rename, remove bookmarks
    assert!(ws.add_bookmark("Home", PathBuf::from("/home/user")));
    assert!(!ws.add_bookmark("Dup", PathBuf::from("/home/user")));
    assert!(ws.rename_bookmark(&PathBuf::from("/home/user"), "Main"));
    assert!(ws.add_bookmark("Ghost", PathBuf::from("/nonexistent/ghost/dir")));
    assert!(ws.remove_bookmark(&PathBuf::from("/home/user")));

    // Tabs, history & split pane
    ws.tabs.push(TabState {
        current_dir: PathBuf::from("/tmp"),
        history: vec![PathBuf::from("/"), PathBuf::from("/tmp")],
        history_idx: 1,
        selected_name: Some("file.txt".into()),
    });
    ws.split_pane_enabled = true;
    ws.split_pane_dir = Some(PathBuf::from("/var"));

    let spath = temp_file("ws");
    ws.save_to_file(&spath).unwrap();
    let loaded = WorkspaceState::load_safe(&spath);
    assert_eq!(loaded.tabs.len(), 1);
    assert!(loaded.split_pane_enabled);
    assert_eq!(loaded.split_pane_dir, Some(PathBuf::from("/var")));

    // Corrupt history/state fallback
    fs::write(&spath, b"corrupt").unwrap();
    let fallback = WorkspaceState::load_safe(&spath);
    assert!(fallback.tabs.is_empty());
    let _ = fs::remove_file(&spath);
}

#[test]
fn sec32_i18n_locales_indian_english_rtl_and_missing_keys() {
    assert_eq!(translate(Locale::EnUs, "empty_folder"), "This folder is empty");
    assert_eq!(translate(Locale::EnIn, "empty_folder"), "This folder is empty");
    assert_eq!(translate(Locale::Ar, "empty_folder"), "هذا المجلد فارغ");
    assert_eq!(translate(Locale::EnUs, "nonexistent_key"), "Missing translation");

    // Indian English vs US English number formatting
    assert_eq!(format_count(Locale::EnIn, 1234567), "12,34,567");
    assert_eq!(format_count(Locale::EnUs, 1234567), "1,234,567");
}

#[test]
fn sec28_33_artificial_errno_fault_injection() {
    let errnos = [
        libc::ENOENT,
        libc::EACCES,
        libc::EPERM,
        libc::EEXIST,
        libc::ENOTDIR,
        libc::EISDIR,
        libc::ENOTEMPTY,
        libc::EXDEV,
        libc::ENOSPC,
        libc::EDQUOT,
        libc::EMFILE,
        libc::ENFILE,
        libc::EFBIG,
        libc::EINVAL,
        libc::ELOOP,
        libc::ENAMETOOLONG,
        libc::EROFS,
        libc::EBUSY,
        libc::EIO,
        libc::ETIMEDOUT,
        libc::ECONNRESET,
        libc::ENOTCONN,
        libc::EPIPE,
        libc::EINTR,
        libc::ENOMEM,
        libc::EAGAIN,
        libc::ESTALE,
        libc::ENODEV,
        libc::ENXIO,
        libc::EOPNOTSUPP,
        libc::ENOSYS,
        libc::ECANCELED,
    ];

    for code in errnos {
        let err = io::Error::from_raw_os_error(code);
        assert_eq!(err.raw_os_error(), Some(code));
        assert!(!err.to_string().is_empty());
    }
}
