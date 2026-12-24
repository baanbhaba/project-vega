// tests/stress_batch14.rs
//
// Stress & fault tests for:
// - Reading malformed text, truncated streams (unexpected EOF), concurrent truncation & changing size
// - Writing to read-only dirs/files, deleted file handles, and concurrent write/read/delete/rename races
// - Cross-filesystem copy & move (/tmp <-> /dev/shm tmpfs), metadata preservation, permission revocation, and interrupted cross-fs move

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::ops::archive::{ArchiveFormat, extract};
use vega::ops::checksum::{ChecksumAlg, checksum_file};
use vega::ops::fileops::{OpResult, copy_files, move_files};

struct Sb(PathBuf);
impl Sb {
    fn new_in(base: PathBuf, tag: &str) -> Self {
        let p = base.join(format!(
            "vega_b14_{}_{}_{}",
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
    fn new(tag: &str) -> Self {
        Self::new_in(std::env::temp_dir(), tag)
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

#[test]
fn b14_read_malformed_eof_truncate_and_size_races() {
    let sb = Sb::new("read_edge");

    // 1. Read malformed text (invalid UTF-8 + NUL bytes)
    let bad_txt = sb.0.join("malformed.txt");
    fs::write(&bad_txt, b"hello\xff\xfe\x00world\x80\x81").unwrap();
    let raw = fs::read(&bad_txt).unwrap();
    let lossy = String::from_utf8_lossy(&raw);
    assert!(lossy.contains("hello"));
    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, ScanEvent::Done { .. } | ScanEvent::Error(_)) { break; }
    }

    // 2. Read a file with an unexpected EOF (truncated gzip archive)
    let trunc_gz = sb.0.join("trunc.tar.gz");
    fs::write(&trunc_gz, b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\x03").unwrap();
    assert!(extract(&trunc_gz, &sb.0.join("out_eof"), ArchiveFormat::TarGz, None).is_err());

    // 3. Read while another thread truncates & changes size
    let dyn_f = sb.0.join("trunc_race.bin");
    fs::write(&dyn_f, vec![0x42; 65536]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let df_c = dyn_f.clone();
    let truncator = thread::spawn(move || {
        let mut grow = false;
        while !stop_c.load(Ordering::Relaxed) {
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&df_c) {
                let _ = f.set_len(if grow { 65536 } else { 0 });
            }
            grow = !grow;
        }
    });
    for _ in 0..40 {
        let _ = checksum_file(&dyn_f, ChecksumAlg::Sha256);
    }
    stop.store(true, Ordering::Relaxed);
    truncator.join().unwrap();
}

#[test]
fn b14_write_permissions_deleted_handle_and_races() {
    let sb = Sb::new("write_edge");

    // 1. Write to a read-only directory & write with insufficient permissions
    let ro_dir = sb.0.join("ro_dir");
    fs::create_dir_all(&ro_dir).unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(fs::write(ro_dir.join("new.txt"), b"x").is_err());
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();

    let ro_file = sb.0.join("ro.txt");
    fs::write(&ro_file, b"init").unwrap();
    fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o444)).unwrap();
    assert!(fs::write(&ro_file, b"overwrite").is_err());
    fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o644)).unwrap();

    // 2. Write to a deleted file handle
    let del_h = sb.0.join("del_handle.txt");
    let mut fh = File::create(&del_h).unwrap();
    fs::remove_file(&del_h).unwrap();
    assert!(fh.write_all(b"still-writes-to-inode").is_ok());
    assert!(!del_h.exists());

    // 3. Write while another thread writes, reads, deletes, renames
    let race_f = sb.0.join("w_race.bin");
    let race_alt = sb.0.join("w_race_alt.bin");
    fs::write(&race_f, b"start").unwrap();
    let stop = Arc::new(AtomicBool::new(false));

    let s1 = stop.clone();
    let p1 = race_f.clone();
    let t_w1 = thread::spawn(move || {
        while !s1.load(Ordering::Relaxed) { let _ = fs::write(&p1, b"writer1"); }
    });
    let s2 = stop.clone();
    let p2 = race_f.clone();
    let t_w2 = thread::spawn(move || {
        while !s2.load(Ordering::Relaxed) { let _ = fs::write(&p2, b"writer2"); }
    });
    let s3 = stop.clone();
    let p3 = race_f.clone();
    let t_r = thread::spawn(move || {
        while !s3.load(Ordering::Relaxed) { let _ = fs::read(&p3); }
    });
    let s4 = stop.clone();
    let p4 = race_f.clone();
    let t_d = thread::spawn(move || {
        while !s4.load(Ordering::Relaxed) { let _ = fs::remove_file(&p4); }
    });
    let s5 = stop.clone();
    let (p5a, p5b) = (race_f.clone(), race_alt.clone());
    let t_rn = thread::spawn(move || {
        while !s5.load(Ordering::Relaxed) {
            let _ = fs::rename(&p5a, &p5b);
            let _ = fs::rename(&p5b, &p5a);
        }
    });
    thread::sleep(std::time::Duration::from_millis(30));
    stop.store(true, Ordering::Relaxed);
    t_w1.join().unwrap();
    t_w2.join().unwrap();
    t_r.join().unwrap();
    t_d.join().unwrap();
    t_rn.join().unwrap();
}

#[test]
fn b14_cross_fs_copy_move_perms_and_interrupt() {
    let tmp_sb = Sb::new("xfs_src");
    let shm_base = PathBuf::from("/dev/shm");
    if !shm_base.exists() {
        return;
    }
    let shm_sb = Sb::new_in(shm_base, "xfs_dst");

    // 1. Copy across filesystems (/tmp -> /dev/shm) + metadata preservation
    let src = tmp_sb.0.join("cross.bin");
    fs::write(&src, vec![0x5A; 65536]).unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o750)).unwrap();
    let h_src = checksum_file(&src, ChecksumAlg::Sha256).unwrap();

    assert!(drain_op(copy_files(vec![src.clone()], shm_sb.0.clone(), Arc::new(AtomicBool::new(false)))).is_empty());
    let copied = shm_sb.0.join("cross.bin");
    assert_eq!(checksum_file(&copied, ChecksumAlg::Sha256).unwrap(), h_src);
    assert_eq!(fs::metadata(&copied).unwrap().permissions().mode() & 0o777, 0o750);

    // 2. Copy when source & destination permissions change concurrently
    let p_src = tmp_sb.0.join("perm_src.bin");
    fs::write(&p_src, vec![1u8; 4096]).unwrap();
    let p_dst = tmp_sb.0.join("perm_dst");
    fs::create_dir_all(&p_dst).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let s_c = stop.clone();
    let ps_c = p_src.clone();
    let pd_c = p_dst.clone();
    let perm_t = thread::spawn(move || {
        let mut lock = false;
        while !s_c.load(Ordering::Relaxed) {
            let _ = fs::set_permissions(&ps_c, fs::Permissions::from_mode(if lock { 0o000 } else { 0o644 }));
            let _ = fs::set_permissions(&pd_c, fs::Permissions::from_mode(if lock { 0o555 } else { 0o755 }));
            lock = !lock;
        }
    });
    for _ in 0..10 {
        let _ = drain_op(copy_files(vec![p_src.clone()], p_dst.clone(), Arc::new(AtomicBool::new(false))));
    }
    stop.store(true, Ordering::Relaxed);
    perm_t.join().unwrap();
    fs::set_permissions(&p_src, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&p_dst, fs::Permissions::from_mode(0o755)).unwrap();

    // 3. Move a file across filesystems (/tmp -> /dev/shm)
    let mv_src = tmp_sb.0.join("xfs_move.bin");
    fs::write(&mv_src, b"cross-fs-move-payload").unwrap();
    let h_mv = checksum_file(&mv_src, ChecksumAlg::Sha256).unwrap();
    assert!(drain_op(move_files(vec![mv_src.clone()], shm_sb.0.clone(), Arc::new(AtomicBool::new(false)))).is_empty());
    assert!(!mv_src.exists());
    assert_eq!(checksum_file(&shm_sb.0.join("xfs_move.bin"), ChecksumAlg::Sha256).unwrap(), h_mv);

    // 4. Move when source permissions are revoked (0o000 across fs) & destination permissions revoked (0o555)
    let rev_src = tmp_sb.0.join("rev_src.bin");
    fs::write(&rev_src, b"keep-me").unwrap();
    fs::set_permissions(&rev_src, fs::Permissions::from_mode(0o000)).unwrap();
    let errs_rev_src = drain_op(move_files(vec![rev_src.clone()], shm_sb.0.clone(), Arc::new(AtomicBool::new(false))));
    assert_eq!(errs_rev_src.len(), 1);
    assert!(rev_src.exists(), "source must not be deleted on failed cross-fs move");
    fs::set_permissions(&rev_src, fs::Permissions::from_mode(0o644)).unwrap();

    let ro_dst = shm_sb.0.join("ro_mv_dst");
    fs::create_dir_all(&ro_dst).unwrap();
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o555)).unwrap();
    let errs_rev_dst = drain_op(move_files(vec![rev_src.clone()], ro_dst.clone(), Arc::new(AtomicBool::new(false))));
    assert_eq!(errs_rev_dst.len(), 1);
    assert!(rev_src.exists());
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o755)).unwrap();

    // 5. Interrupt a cross-filesystem move (pre-cancelled) -> source remains intact
    let cancel = Arc::new(AtomicBool::new(true));
    let _ = drain_op(move_files(vec![rev_src.clone()], shm_sb.0.clone(), cancel));
    assert!(rev_src.exists());
    assert!(!shm_sb.0.join("rev_src.bin").exists());
}
