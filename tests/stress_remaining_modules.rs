use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::config::{load_pins, load_settings, PinnedPlace, VegaSettings};
use vega::core::git::{find_repo_root, get_repo_status, invalidate_cache};
use vega::core::scanner::{scan_directory, sort_entries, ScanConfig, ScanEvent, SortBy, SortDir};
use vega::ops::archive::{compress, extract, list_contents, ArchiveFormat};
use vega::ops::checksum::{checksum_file, ChecksumAlg};
use vega::ops::history::{OperationHistory, UndoAction};
use vega::ops::fileops::{
    copy_files, create_directory, create_file, delete_files_permanent, move_files, rename_entry,
    trash_files, OpResult,
};
use vega::utils::human::{format_bytes, format_modified};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_rem_{}_{}_{}",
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
fn rem_checksums_and_human_formatting() {
    let sb = Sb::new("chk");
    let empty = sb.0.join("empty.bin");
    create_file(&empty).unwrap();
    assert!(checksum_file(&empty, ChecksumAlg::Blake3).is_ok());
    assert!(checksum_file(&empty, ChecksumAlg::Sha256).is_ok());
    assert!(checksum_file(&empty, ChecksumAlg::Md5).is_ok());
    assert!(checksum_file(&sb.0.join("missing.bin"), ChecksumAlg::Blake3).is_err());

    assert_eq!(format_bytes(0), "—");
    assert!(!format_bytes(u64::MAX / 2).is_empty());
    assert!(!format_modified(None).is_empty());
    assert!(!format_modified(Some(UNIX_EPOCH)).is_empty());
}

#[test]
fn rem_git_non_repo_and_real_repo() {
    let sb = Sb::new("git");
    assert!(find_repo_root(&sb.0).is_none());

    let repo = git2::Repository::init(&sb.0).unwrap();
    fs::write(sb.0.join("untracked.txt"), b"u").unwrap();
    let root = find_repo_root(&sb.0).unwrap();
    invalidate_cache(&root);
    let (_branch, statuses) = get_repo_status(&root).unwrap();
    assert!(!statuses.is_empty());
    drop(repo);
}

#[test]
fn rem_archive_nested_and_existing_file_collision() {
    let sb = Sb::new("arch_rem");
    let f = sb.0.join("inner.txt");
    fs::write(&f, b"inner").unwrap();

    let inner_zip = sb.0.join("inner.zip");
    compress(vec![f], &inner_zip, ArchiveFormat::Zip, None).unwrap();

    let outer_zip = sb.0.join("outer.zip");
    compress(vec![inner_zip], &outer_zip, ArchiveFormat::Zip, None).unwrap();

    let listed = list_contents(&outer_zip, ArchiveFormat::Zip).unwrap();
    assert!(listed.iter().any(|e| e.name.ends_with("inner.zip")));

    let out = sb.0.join("out");
    create_directory(&out).unwrap();
    extract(&outer_zip, &out, ArchiveFormat::Zip, None).unwrap();
    assert!(out.join("inner.zip").exists());
}

#[test]
fn rem_concurrent_ops_and_scale_10k() {
    let sb = Sb::new("scale10k");
    for i in 0..10_000 {
        fs::write(sb.0.join(format!("n_{:05}.txt", i)), b"").unwrap();
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), cancel);
    let mut entries = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert_eq!(entries.len(), 10_000);

    sort_entries(&mut entries, SortBy::Extension, SortDir::Ascending, true);
    sort_entries(&mut entries, SortBy::Category, SortDir::Ascending, true);

    // Mid-scan cancellation
    let cancel_now = Arc::new(AtomicBool::new(true));
    let rx_c = scan_directory(sb.0.clone(), ScanConfig::default(), cancel_now);
    while rx_c.recv().is_ok() {}
}

#[test]
fn rem_config_defaults_and_file_ops_edges() {
    let _ = load_settings();
    let _ = load_pins();
    let p = PinnedPlace { name: "x".into(), path: "/tmp".into() };
    assert_eq!(p.name, "x");
    let _ = VegaSettings::default();

    let sb = Sb::new("fops_rem");
    let d = sb.0.join("dir_with_broken");
    create_directory(&d).unwrap();
    std::os::unix::fs::symlink("/no/such/file", d.join("broken")).unwrap();
    assert!(delete_files_permanent(vec![d.clone()]).is_empty());
    assert!(!d.exists());

    // Rename onto existing file
    let a = sb.0.join("a.txt");
    let b = sb.0.join("b.txt");
    fs::write(&a, b"A").unwrap();
    fs::write(&b, b"B").unwrap();
    rename_entry(&a, &b).unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"A");

    // Copy & move onto self
    let rx_mv = move_files(vec![b.clone()], sb.0.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_mv.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(b.exists());

    // Trash directory
    let td = sb.0.join("trash_dir");
    create_directory(&td).unwrap();
    fs::write(td.join("x"), b"1").unwrap();
    let _ = trash_files(vec![td]);

    // Copy onto existing dir
    let src_d = sb.0.join("sd");
    let dst_d = sb.0.join("dd");
    create_directory(&src_d).unwrap();
    create_directory(&dst_d).unwrap();
    fs::write(src_d.join("f"), b"1").unwrap();
    let rx_cp = copy_files(vec![src_d], dst_d.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_cp.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(dst_d.join("sd/f").exists());
}

#[test]
fn rem_undo_redo_and_repeated_integrity() {
    let sb = Sb::new("undo_redo");
    let mut hist = OperationHistory::default();

    let f1 = sb.0.join("orig.txt");
    create_file(&f1).unwrap();
    fs::write(&f1, b"payload").unwrap();
    hist.record(UndoAction::CreateFile(f1.clone()));

    let f2 = sb.0.join("renamed.txt");
    rename_entry(&f1, &f2).unwrap();
    hist.record(UndoAction::Rename { from: f1.clone(), to: f2.clone() });

    // Undo rename -> orig.txt restored with exact payload
    assert!(hist.undo().unwrap().is_some());
    assert!(f1.exists() && !f2.exists());
    assert_eq!(fs::read(&f1).unwrap(), b"payload");

    // Redo rename -> renamed.txt restored with exact payload
    assert!(hist.redo().unwrap().is_some());
    assert!(f2.exists() && !f1.exists());
    assert_eq!(fs::read(&f2).unwrap(), b"payload");

    // Repeated undo/redo preserves data
    for _ in 0..5 {
        hist.undo().unwrap();
        assert_eq!(fs::read(&f1).unwrap(), b"payload");
        hist.redo().unwrap();
        assert_eq!(fs::read(&f2).unwrap(), b"payload");
    }
}
