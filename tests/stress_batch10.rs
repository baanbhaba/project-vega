// tests/stress_batch10.rs
//
// Stress & fault tests for:
// - Copy retry & idempotent re-copy
// - Move races (open file, being read, being written, concurrent move, concurrent delete)
// - Delete races & edge cases (open file, being written, being copied, unreadable entries, concurrent create, unusual names, insufficient perms)
// - Directory operations (recursive create, permission/rename races during listing)
// - Symlinks & hard links (chains, copy/move/rename symlink, absolute/inaccessible symlinks, target/dir swap races, hard link to dir)
// - Permissions (no traversal +x, write-only, parent/dest denied, permission changed mid-operation)

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::ops::checksum::{ChecksumAlg, checksum_file};
use vega::ops::fileops::{
    OpResult, copy_files, create_directory, create_file, delete_files_permanent, move_files,
    rename_entry,
};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b10_{}_{}_{}",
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

fn drain_op(rx: flume::Receiver<OpResult>) -> Vec<(PathBuf, String)> {
    let mut errs = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            OpResult::Error { path, reason } => errs.push((path, reason)),
            OpResult::Done => break,
            OpResult::Progress(_) => {}
        }
    }
    errs
}

fn drain_scan(dir: &Path) -> Result<usize, String> {
    let rx = scan_directory(dir.to_path_buf(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut count = 0;
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => count += b.len(),
            ScanEvent::Done { .. } => return Ok(count),
            ScanEvent::Error(e) => return Err(e),
        }
    }
    Ok(count)
}

#[test]
fn b10_copy_retry_and_idempotent() {
    let sb = Sb::new("copy_retry");
    let src = sb.0.join("src.bin");
    let dst_dir = sb.0.join("dst");
    fs::write(&src, b"important-data-12345").unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    // Fail first due to 0o000 permissions
    fs::set_permissions(&src, fs::Permissions::from_mode(0o000)).unwrap();
    let errs = drain_op(copy_files(vec![src.clone()], dst_dir.clone(), Arc::new(AtomicBool::new(false))));
    assert_eq!(errs.len(), 1);

    // Fix permissions and retry failed copy
    fs::set_permissions(&src, fs::Permissions::from_mode(0o644)).unwrap();
    let errs2 = drain_op(copy_files(vec![src.clone()], dst_dir.clone(), Arc::new(AtomicBool::new(false))));
    assert!(errs2.is_empty());
    let h1 = checksum_file(&src, ChecksumAlg::Sha256).unwrap();
    let h2 = checksum_file(&dst_dir.join("src.bin"), ChecksumAlg::Sha256).unwrap();
    assert_eq!(h1, h2);

    // Retry an already completed copy
    let errs3 = drain_op(copy_files(vec![src], dst_dir.clone(), Arc::new(AtomicBool::new(false))));
    assert!(errs3.is_empty());
    assert_eq!(checksum_file(&dst_dir.join("src.bin"), ChecksumAlg::Sha256).unwrap(), h1);
}

#[test]
fn b10_move_races() {
    let sb = Sb::new("move_races");
    let dst = sb.0.join("dst");
    fs::create_dir_all(&dst).unwrap();

    // 1. Move an open file
    let open_src = sb.0.join("open.txt");
    fs::write(&open_src, b"open-payload").unwrap();
    let _held = fs::File::open(&open_src).unwrap();
    let errs = drain_op(move_files(vec![open_src.clone()], dst.clone(), Arc::new(AtomicBool::new(false))));
    assert!(errs.is_empty());
    assert!(!open_src.exists() && dst.join("open.txt").exists());

    // 2. Move a file being read
    let read_src = sb.0.join("being_read.bin");
    fs::write(&read_src, vec![7u8; 32768]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let r_c = read_src.clone();
    let reader = thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let _ = fs::read(&r_c);
        }
    });
    let errs_r = drain_op(move_files(vec![read_src], dst.clone(), Arc::new(AtomicBool::new(false))));
    stop.store(true, Ordering::Relaxed);
    reader.join().unwrap();
    assert!(errs_r.is_empty());

    // 3. Move a file being written
    let write_src = sb.0.join("being_written.bin");
    fs::write(&write_src, b"init").unwrap();
    let stop_w = Arc::new(AtomicBool::new(false));
    let stop_wc = stop_w.clone();
    let w_c = write_src.clone();
    let writer = thread::spawn(move || {
        while !stop_wc.load(Ordering::Relaxed) {
            let _ = fs::write(&w_c, b"updated");
        }
    });
    let _ = drain_op(move_files(vec![write_src], dst.clone(), Arc::new(AtomicBool::new(false))));
    stop_w.store(true, Ordering::Relaxed);
    writer.join().unwrap();

    // 4. Move a file while another thread moves it
    let race_src = sb.0.join("race_mv.bin");
    fs::write(&race_src, b"race").unwrap();
    let dst_a = sb.0.join("dst_a");
    let dst_b = sb.0.join("dst_b");
    fs::create_dir_all(&dst_a).unwrap();
    fs::create_dir_all(&dst_b).unwrap();
    let s1 = race_src.clone();
    let s2 = race_src.clone();
    let da = dst_a.clone();
    let db = dst_b.clone();
    let t1 = thread::spawn(move || drain_op(move_files(vec![s1], da, Arc::new(AtomicBool::new(false)))));
    let t2 = thread::spawn(move || drain_op(move_files(vec![s2], db, Arc::new(AtomicBool::new(false)))));
    let e1 = t1.join().unwrap();
    let e2 = t2.join().unwrap();
    // Exactly one must succeed, and the file must exist in one of the destinations
    assert_eq!(e1.is_empty() as u8 + e2.is_empty() as u8, 1);
    assert!(dst_a.join("race_mv.bin").exists() ^ dst_b.join("race_mv.bin").exists());

    // 5. Move a file while another thread deletes it
    for i in 0..15 {
        let f = sb.0.join(format!("mv_del_{i}.bin"));
        fs::write(&f, b"x").unwrap();
        let f_c = f.clone();
        let del = thread::spawn(move || { let _ = fs::remove_file(&f_c); });
        let _ = drain_op(move_files(vec![f], dst.clone(), Arc::new(AtomicBool::new(false))));
        del.join().unwrap();
    }
}

#[test]
fn b10_delete_races_and_edge_cases() {
    let sb = Sb::new("del_edge");

    // 1. Delete an open file
    let open_f = sb.0.join("open_del.txt");
    fs::write(&open_f, b"open").unwrap();
    let _fh = fs::File::open(&open_f).unwrap();
    assert!(delete_files_permanent(vec![open_f.clone()]).is_empty());
    assert!(!open_f.exists());

    // 2. Delete a file being written & 3. Delete a file being copied
    let wb_f = sb.0.join("write_del.bin");
    fs::write(&wb_f, vec![1u8; 4096]).unwrap();
    let wb_c = wb_f.clone();
    let writer = thread::spawn(move || {
        for _ in 0..20 {
            let _ = fs::write(&wb_c, vec![2u8; 4096]);
        }
    });
    let _ = delete_files_permanent(vec![wb_f]);
    writer.join().unwrap();

    let cp_f = sb.0.join("copy_del.bin");
    let cp_dst = sb.0.join("cp_dst");
    fs::create_dir_all(&cp_dst).unwrap();
    fs::write(&cp_f, vec![3u8; 65536]).unwrap();
    let cp_fc = cp_f.clone();
    let copier = thread::spawn(move || {
        let _ = drain_op(copy_files(vec![cp_fc], cp_dst, Arc::new(AtomicBool::new(false))));
    });
    let _ = delete_files_permanent(vec![cp_f]);
    copier.join().unwrap();

    // 4. Delete a directory containing unreadable entries
    let unread_dir = sb.0.join("unread_dir");
    fs::create_dir_all(&unread_dir).unwrap();
    let inner = unread_dir.join("secret.txt");
    fs::write(&inner, b"x").unwrap();
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(delete_files_permanent(vec![unread_dir.clone()]).is_empty());
    assert!(!unread_dir.exists());

    // 5. Delete a directory while another thread creates files inside it
    let race_dir = sb.0.join("race_del_dir");
    fs::create_dir_all(&race_dir).unwrap();
    let rd_c = race_dir.clone();
    let creator = thread::spawn(move || {
        for i in 0..30 {
            let _ = fs::write(rd_c.join(format!("f_{i}")), b"1");
        }
    });
    let _ = delete_files_permanent(vec![race_dir]);
    creator.join().unwrap();

    // 6. Delete files with unusual names
    let unusual = vec!["-rf", "with spaces.txt", "quote'\"here", "semi;colon", "uni_\u{1f980}"];
    let mut paths = Vec::new();
    for name in unusual {
        let p = sb.0.join(name);
        fs::write(&p, b"u").unwrap();
        paths.push(p);
    }
    assert!(delete_files_permanent(paths.clone()).is_empty());
    for p in paths {
        assert!(!p.exists());
    }

    // 7. Delete files with insufficient permissions (inside 0o555 dir)
    let ro_dir = sb.0.join("ro_del_parent");
    fs::create_dir_all(&ro_dir).unwrap();
    let protected = ro_dir.join("cant_delete.txt");
    fs::write(&protected, b"p").unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let del_errs = delete_files_permanent(vec![protected.clone()]);
    assert_eq!(del_errs.len(), 1);
    assert!(protected.exists());
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn b10_directory_symlinks_and_permissions() {
    let sb = Sb::new("dir_sym_perm");

    // 1. Create directories recursively
    let deep = sb.0.join("a/b/c/d");
    create_directory(&deep).unwrap();
    assert!(deep.is_dir());

    // 2. List a directory whose permissions change during listing
    let perm_dir = sb.0.join("perm_dir");
    fs::create_dir_all(&perm_dir).unwrap();
    fs::write(perm_dir.join("f.txt"), b"1").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let pd_c = perm_dir.clone();
    let toggler = thread::spawn(move || {
        let mut lock = false;
        while !stop_c.load(Ordering::Relaxed) {
            let mode = if lock { 0o000 } else { 0o755 };
            let _ = fs::set_permissions(&pd_c, fs::Permissions::from_mode(mode));
            lock = !lock;
        }
    });
    for _ in 0..30 {
        let _ = drain_scan(&perm_dir);
    }
    stop.store(true, Ordering::Relaxed);
    toggler.join().unwrap();
    fs::set_permissions(&perm_dir, fs::Permissions::from_mode(0o755)).unwrap();

    // 3. List a directory while it is renamed
    let ren_a = sb.0.join("scan_ren_a");
    let ren_b = sb.0.join("scan_ren_b");
    fs::create_dir_all(&ren_a).unwrap();
    let stop2 = Arc::new(AtomicBool::new(false));
    let stop2_c = stop2.clone();
    let (ra, rb) = (ren_a.clone(), ren_b.clone());
    let renamer = thread::spawn(move || {
        while !stop2_c.load(Ordering::Relaxed) {
            let _ = fs::rename(&ra, &rb);
            let _ = fs::rename(&rb, &ra);
        }
    });
    for _ in 0..30 {
        let _ = drain_scan(&ren_a);
    }
    stop2.store(true, Ordering::Relaxed);
    renamer.join().unwrap();

    // 4. Symlink chain, copy symlink itself, move symlink, rename symlink, absolute & inaccessible symlinks
    let target = sb.0.join("real_target.txt");
    fs::write(&target, b"chain-ok").unwrap();
    let l1 = sb.0.join("l1");
    let l2 = sb.0.join("l2");
    let l3 = sb.0.join("l3");
    symlink(&target, &l1).unwrap();
    symlink(&l1, &l2).unwrap();
    symlink(&l2, &l3).unwrap();
    assert_eq!(fs::read(&l3).unwrap(), b"chain-ok");

    let sym_dst = sb.0.join("sym_dst");
    fs::create_dir_all(&sym_dst).unwrap();
    assert!(drain_op(copy_files(vec![l1.clone()], sym_dst.clone(), Arc::new(AtomicBool::new(false)))).is_empty());
    let copied_l1 = sym_dst.join("l1");
    assert!(fs::symlink_metadata(&copied_l1).unwrap().file_type().is_symlink());

    let sym_mv_dst = sb.0.join("sym_mv_dst");
    fs::create_dir_all(&sym_mv_dst).unwrap();
    assert!(drain_op(move_files(vec![copied_l1.clone()], sym_mv_dst.clone(), Arc::new(AtomicBool::new(false)))).is_empty());
    assert!(!copied_l1.exists());
    let moved_l1 = sym_mv_dst.join("l1");
    assert!(fs::symlink_metadata(&moved_l1).unwrap().file_type().is_symlink());

    let renamed_l1 = sym_mv_dst.join("l1_renamed");
    rename_entry(&moved_l1, &renamed_l1).unwrap();
    assert!(fs::symlink_metadata(&renamed_l1).unwrap().file_type().is_symlink());

    // Symlink with inaccessible target
    let locked_dir = sb.0.join("locked_target_dir");
    fs::create_dir_all(&locked_dir).unwrap();
    let secret = locked_dir.join("secret.txt");
    fs::write(&secret, b"hidden").unwrap();
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let inacc_sym = sb.0.join("inacc_sym");
    symlink(&secret, &inacc_sym).unwrap();
    assert!(drain_scan(&sb.0).is_ok());
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();

    // 5. Replace symlink target & replace directory with symlink while browsing
    let swap_sym = sb.0.join("swap_sym");
    let d_one = sb.0.join("d_one");
    let d_two = sb.0.join("d_two");
    fs::create_dir_all(&d_one).unwrap();
    fs::create_dir_all(&d_two).unwrap();
    let stop3 = Arc::new(AtomicBool::new(false));
    let stop3_c = stop3.clone();
    let ss_c = swap_sym.clone();
    let d_one_c = d_one.clone();
    let swapper = thread::spawn(move || {
        let mut t = false;
        while !stop3_c.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&ss_c);
            let _ = fs::remove_dir_all(&ss_c);
            if t {
                let _ = symlink(&d_one_c, &ss_c);
            } else {
                let _ = fs::create_dir_all(&ss_c);
            }
            t = !t;
        }
    });
    for _ in 0..40 {
        let _ = drain_scan(&sb.0);
    }
    stop3.store(true, Ordering::Relaxed);
    swapper.join().unwrap();

    // 6. Hard link to directory must fail cleanly (EPERM)
    assert!(fs::hard_link(&d_one, sb.0.join("hl_dir")).is_err());

    // 7. No directory traversal (+x) permission (0o666), write-only file (0o200), parent/dest denied
    let no_x = sb.0.join("no_x");
    fs::create_dir_all(&no_x).unwrap();
    fs::set_permissions(&no_x, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(create_file(&no_x.join("cant_traverse.txt")).is_err());
    fs::set_permissions(&no_x, fs::Permissions::from_mode(0o755)).unwrap();

    let wo = sb.0.join("write_only.txt");
    fs::write(&wo, b"initial").unwrap();
    fs::set_permissions(&wo, fs::Permissions::from_mode(0o200)).unwrap();
    assert!(checksum_file(&wo, ChecksumAlg::Blake3).is_err());
    assert!(fs::write(&wo, b"overwritten").is_ok());
    fs::set_permissions(&wo, fs::Permissions::from_mode(0o644)).unwrap();

    let ro_dst = sb.0.join("ro_mv_dst");
    fs::create_dir_all(&ro_dst).unwrap();
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o555)).unwrap();
    let mv_src = sb.0.join("mv_src.txt");
    fs::write(&mv_src, b"mv").unwrap();
    let mv_errs = drain_op(move_files(vec![mv_src], ro_dst.clone(), Arc::new(AtomicBool::new(false))));
    assert_eq!(mv_errs.len(), 1);
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o755)).unwrap();

    // 8. Permission changed during operation
    let perm_f = sb.0.join("perm_toggle.bin");
    fs::write(&perm_f, vec![9u8; 8192]).unwrap();
    let pf_c = perm_f.clone();
    let stop4 = Arc::new(AtomicBool::new(false));
    let stop4_c = stop4.clone();
    let perm_toggler = thread::spawn(move || {
        let mut lock = false;
        while !stop4_c.load(Ordering::Relaxed) {
            let _ = fs::set_permissions(&pf_c, fs::Permissions::from_mode(if lock { 0o000 } else { 0o644 }));
            lock = !lock;
        }
    });
    for _ in 0..10 {
        let _ = drain_op(copy_files(vec![perm_f.clone()], sym_dst.clone(), Arc::new(AtomicBool::new(false))));
    }
    stop4.store(true, Ordering::Relaxed);
    perm_toggler.join().unwrap();
    fs::set_permissions(&perm_f, fs::Permissions::from_mode(0o644)).unwrap();
}
