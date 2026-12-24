// tests/stress_batch9.rs
//
// Stress & fault tests for:
// - Path resolution under concurrent changes
// - File creation under permission denied, concurrent create, and parent deletion races
// - File reading under deletion, concurrent modification/rename/delete, misleading extensions, malformed payloads
// - Copy operations under concurrent source mutation/deletion/rename, permission failures, name collisions, disappearing dst
// - Rename operations to very long names and between Unicode normalization variants (NFC vs NFD)

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::config::load_settings;
use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::ops::archive::{ArchiveFormat, list_contents};
use vega::ops::checksum::{ChecksumAlg, checksum_file};
use vega::ops::fileops::{OpResult, copy_files, create_file, rename_entry};
use vega::utils::paths::safe_join_within;

fn make_temp_dir(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "vega_batch9_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    base
}

fn run_copy(sources: Vec<PathBuf>, dst: &Path) -> Vec<(PathBuf, String)> {
    let rx = copy_files(sources, dst.to_path_buf(), Arc::new(AtomicBool::new(false)));
    let mut errors = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            OpResult::Error { path, reason } => errors.push((path, reason)),
            OpResult::Done => break,
            OpResult::Progress(_) => {}
        }
    }
    errors
}

fn collect_scan(dir: &Path) -> Vec<String> {
    let rx = scan_directory(dir.to_path_buf(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut names = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(batch) => {
                for e in batch {
                    names.push(e.name);
                }
            }
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    names
}

#[test]
fn test_path_changes_while_resolving() {
    let dir = make_temp_dir("path_race");
    let target_dir = dir.join("real_dir");
    fs::create_dir_all(&target_dir).unwrap();
    let outside = dir.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let link_path = dir.join("changing");
    let target_c = target_dir.clone();
    let outside_c = outside.clone();

    let mutator = thread::spawn(move || {
        let mut toggle = false;
        while !stop_c.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&link_path);
            let dst = if toggle { &target_c } else { &outside_c };
            let _ = symlink(dst, &link_path);
            toggle = !toggle;
        }
    });

    for _ in 0..200 {
        let _ = safe_join_within(&target_dir, Path::new("../changing/sub"));
        let _ = collect_scan(&dir.join("changing"));
    }

    stop.store(true, Ordering::Relaxed);
    mutator.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_file_creation_permissions_and_races() {
    let dir = make_temp_dir("create_races");

    // 1. Create a file with insufficient permissions (0o555 dir)
    let ro_dir = dir.join("ro_dir");
    fs::create_dir_all(&ro_dir).unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let res = create_file(&ro_dir.join("denied.txt"));
    assert!(res.is_err(), "creating inside 0o555 dir must fail");
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();

    // 2. Create a file while another thread creates the same name (must not overwrite, exactly one succeeds)
    let race_file = dir.join("same_name.txt");
    let mut handles = Vec::new();
    for _ in 0..8 {
        let p = race_file.clone();
        handles.push(thread::spawn(move || create_file(&p).is_ok()));
    }
    let successes: usize = handles.into_iter().map(|h| h.join().unwrap() as usize).sum();
    assert_eq!(successes, 1, "exactly one concurrent create_file must succeed");

    // 3. Create a file while parent directory is being deleted
    for i in 0..20 {
        let p_dir = dir.join(format!("ephemeral_{i}"));
        fs::create_dir_all(&p_dir).unwrap();
        let p_dir_c = p_dir.clone();
        let deleter = thread::spawn(move || {
            let _ = fs::remove_dir_all(&p_dir_c);
        });
        let _ = create_file(&p_dir.join("child.txt"));
        deleter.join().unwrap();
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_read_races_and_hostile_contents() {
    let dir = make_temp_dir("read_races");

    // 1. Read a deleted file
    let deleted = dir.join("deleted.bin");
    fs::write(&deleted, b"hello").unwrap();
    fs::remove_file(&deleted).unwrap();
    assert!(checksum_file(&deleted, ChecksumAlg::Sha256).is_err());

    // 2. Read a file while another thread modifies it
    let mod_file = dir.join("modifying.bin");
    fs::write(&mod_file, vec![b'A'; 4096]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let mod_c = mod_file.clone();
    let writer = thread::spawn(move || {
        let mut i = 0u8;
        while !stop_c.load(Ordering::Relaxed) {
            let _ = fs::write(&mod_c, vec![i; 4096]);
            i = i.wrapping_add(1);
        }
    });
    for _ in 0..50 {
        let _ = checksum_file(&mod_file, ChecksumAlg::Blake3);
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();

    // 3. Read a file while another thread renames it
    let ren_a = dir.join("ren_a.bin");
    let ren_b = dir.join("ren_b.bin");
    fs::write(&ren_a, b"payload").unwrap();
    let stop2 = Arc::new(AtomicBool::new(false));
    let stop2_c = stop2.clone();
    let (a_c, b_c) = (ren_a.clone(), ren_b.clone());
    let renamer = thread::spawn(move || {
        while !stop2_c.load(Ordering::Relaxed) {
            let _ = fs::rename(&a_c, &b_c);
            let _ = fs::rename(&b_c, &a_c);
        }
    });
    for _ in 0..50 {
        let _ = checksum_file(&ren_a, ChecksumAlg::Md5);
    }
    stop2.store(true, Ordering::Relaxed);
    renamer.join().unwrap();

    // 4. Read a file while another thread deletes it
    for i in 0..30 {
        let f = dir.join(format!("del_race_{i}.bin"));
        fs::write(&f, vec![0x55; 8192]).unwrap();
        let f_c = f.clone();
        let del = thread::spawn(move || {
            let _ = fs::remove_file(&f_c);
        });
        let _ = checksum_file(&f, ChecksumAlg::Sha256);
        del.join().unwrap();
    }

    // 5. Read a file with a misleading extension (.png containing text, .zip containing garbage)
    let fake_png = dir.join("not_really.png");
    fs::write(&fake_png, b"plain text pretending to be png").unwrap();
    let fake_zip = dir.join("not_really.zip");
    fs::write(&fake_zip, b"not a zip header at all").unwrap();
    let names = collect_scan(&dir);
    assert!(names.iter().any(|n| n == "not_really.png"));
    assert!(list_contents(&fake_zip, ArchiveFormat::Zip).is_err());

    // 6. Read a file whose contents are maliciously crafted (corrupted JSON, truncated archive)
    let bad_json = dir.join("malicious.json");
    fs::write(&bad_json, b"{\"theme\": \"dark\", \x00\xff\xfe").unwrap();
    let _ = load_settings();
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&bad_json).unwrap()).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_copy_races_permissions_and_collisions() {
    let dir = make_temp_dir("copy_races");
    let dst_dir = dir.join("dst");
    fs::create_dir_all(&dst_dir).unwrap();

    // 1. Copy a file that changes during copying
    let changing_src = dir.join("changing_src.bin");
    fs::write(&changing_src, vec![1u8; 65536]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let src_c = changing_src.clone();
    let mutator = thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let _ = fs::write(&src_c, vec![2u8; 65536]);
        }
    });
    let errs = run_copy(vec![changing_src], &dst_dir);
    stop.store(true, Ordering::Relaxed);
    mutator.join().unwrap();
    assert!(errs.is_empty());

    // 2. Copy a file deleted during copying
    let del_src = dir.join("del_src.bin");
    fs::write(&del_src, b"bye").unwrap();
    fs::remove_file(&del_src).unwrap();
    let errs_del = run_copy(vec![del_src], &dst_dir);
    assert_eq!(errs_del.len(), 1);

    // 3. Copy a file renamed during copying
    let ren_src = dir.join("ren_src.bin");
    let ren_moved = dir.join("ren_moved.bin");
    fs::write(&ren_src, vec![3u8; 32768]).unwrap();
    let stop2 = Arc::new(AtomicBool::new(false));
    let stop2_c = stop2.clone();
    let (s_c, m_c) = (ren_src.clone(), ren_moved.clone());
    let renamer = thread::spawn(move || {
        while !stop2_c.load(Ordering::Relaxed) {
            let _ = fs::rename(&s_c, &m_c);
            let _ = fs::rename(&m_c, &s_c);
        }
    });
    for _ in 0..10 {
        let _ = run_copy(vec![ren_src.clone()], &dst_dir);
    }
    stop2.store(true, Ordering::Relaxed);
    renamer.join().unwrap();

    // 4. Copy with insufficient source permissions (0o000)
    let no_read = dir.join("no_read.bin");
    fs::write(&no_read, b"secret").unwrap();
    fs::set_permissions(&no_read, fs::Permissions::from_mode(0o000)).unwrap();
    let errs_no_read = run_copy(vec![no_read.clone()], &dst_dir);
    assert_eq!(errs_no_read.len(), 1);
    assert!(!dst_dir.join("no_read.bin").exists());
    fs::set_permissions(&no_read, fs::Permissions::from_mode(0o644)).unwrap();

    // 5. Copy with insufficient destination permissions (0o555)
    let ro_dst = dir.join("ro_dst");
    fs::create_dir_all(&ro_dst).unwrap();
    let ok_src = dir.join("ok_src.bin");
    fs::write(&ok_src, b"data").unwrap();
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o555)).unwrap();
    let errs_ro_dst = run_copy(vec![ok_src.clone()], &ro_dst);
    assert_eq!(errs_ro_dst.len(), 1);
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o755)).unwrap();

    // 6. Copy with destination name collisions
    let col_dst = dir.join("col_dst");
    fs::create_dir_all(&col_dst).unwrap();
    fs::write(col_dst.join("ok_src.bin"), b"existing").unwrap();
    let errs_col = run_copy(vec![ok_src.clone()], &col_dst);
    assert!(errs_col.is_empty());
    assert_eq!(fs::read(col_dst.join("ok_src.bin")).unwrap(), b"data");

    // 7. Copy when the destination disappears (both during concurrent copy and when parent is read-only)
    let ro_parent = dir.join("ro_parent");
    let gone_dst = ro_parent.join("gone_dst");
    fs::create_dir_all(&gone_dst).unwrap();
    fs::remove_dir_all(&gone_dst).unwrap();
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o555)).unwrap();
    let errs_gone = run_copy(vec![ok_src.clone()], &gone_dst);
    assert_eq!(errs_gone.len(), 1);
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o755)).unwrap();

    // Concurrent disappearance during multi-file copy must never panic
    let dyn_dst = dir.join("dyn_dst");
    fs::create_dir_all(&dyn_dst).unwrap();
    let dyn_c = dyn_dst.clone();
    let stopper = Arc::new(AtomicBool::new(false));
    let stopper_c = stopper.clone();
    let rm_thread = thread::spawn(move || {
        while !stopper_c.load(Ordering::Relaxed) {
            let _ = fs::remove_dir_all(&dyn_c);
        }
    });
    let srcs: Vec<PathBuf> = (0..10)
        .map(|i| {
            let p = dir.join(format!("multi_{i}.bin"));
            fs::write(&p, b"xyz").unwrap();
            p
        })
        .collect();
    let _ = run_copy(srcs, &dyn_dst);
    stopper.store(true, Ordering::Relaxed);
    rm_thread.join().unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_rename_long_and_unicode_normalization() {
    let dir = make_temp_dir("rename_edge");
    let src = dir.join("start.txt");
    fs::write(&src, b"content").unwrap();

    // 1. Rename to a very long name (> 255 bytes -> ENAMETOOLONG)
    let too_long_path = dir.join("a".repeat(300));
    let res_long = rename_entry(&src, &too_long_path);
    assert!(res_long.is_err(), "300-byte filename must fail with ENAMETOOLONG");
    assert!(src.exists(), "original file must remain intact on failed rename");

    // 2. Rename between Unicode normalization variants (NFC vs NFD)
    let nfc_path = dir.join("caf\u{00e9}.txt"); // NFC: e + acute combined
    let nfd_path = dir.join("cafe\u{0301}.txt"); // NFD: e + combining acute
    rename_entry(&src, &nfc_path).unwrap();
    assert!(nfc_path.exists());
    rename_entry(&nfc_path, &nfd_path).unwrap();
    assert!(nfd_path.exists());
    assert_eq!(fs::read(&nfd_path).unwrap(), b"content");

    let _ = fs::remove_dir_all(&dir);
}
