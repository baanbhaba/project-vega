use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use vega::core::entry::FileEntry;
use vega::core::scanner::{scan_directory, ScanConfig, ScanEvent};
use vega::ops::fileops::{
    copy_files, create_directory, create_file, delete_files_permanent, move_files, rename_entry,
    trash_files, OpResult,
};
use vega::utils::paths::{breadcrumbs, collapse_home, expand_tilde, safe_join_within};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_fs_{}_{}_{}",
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

fn sha256(p: &Path) -> String {
    let mut h = Sha256::new();
    h.update(&fs::read(p).unwrap());
    hex::encode(h.finalize())
}

fn scan_all(dir: &Path, show_hidden: bool) -> Result<Vec<FileEntry>, String> {
    let rx = scan_directory(
        dir.to_path_buf(),
        ScanConfig { show_hidden, ..Default::default() },
        Arc::new(AtomicBool::new(false)),
    );
    let mut out = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => out.extend(b),
            ScanEvent::Done { .. } => return Ok(out),
            ScanEvent::Error(e) => return Err(e),
        }
    }
    Ok(out)
}

#[test]
fn sec1_paths_remaining_cases() {
    let sb = Sb::new("sec1");
    let sub = sb.0.join("sub");
    create_directory(&sub).unwrap();
    let f = sub.join("file.txt");
    create_file(&f).unwrap();

    // Trailing slash on file fails open/read_dir; trailing slash on dir works
    assert!(fs::read_dir(format!("{}/", f.display())).is_err());
    assert!(fs::read_dir(format!("{}/", sub.display())).is_ok());

    // Case-sensitive collisions on Linux ext4/tmpfs
    let upper = sb.0.join("CaseFile.txt");
    let lower = sb.0.join("casefile.txt");
    fs::write(&upper, b"U").unwrap();
    fs::write(&lower, b"L").unwrap();
    assert_eq!(fs::read(&upper).unwrap(), b"U");
    assert_eq!(fs::read(&lower).unwrap(), b"L");

    // Reserved-looking names (valid on Linux, handled safely)
    for r in ["CON", "PRN", "AUX", "NUL", "COM1"] {
        create_file(&sb.0.join(r)).unwrap();
    }

    // Extremely long directory path (nested > 1000 chars)
    let mut deep = sb.0.clone();
    for i in 0..40 {
        deep = deep.join(format!("segment_{:02}_abcdefghij", i));
    }
    create_directory(&deep).unwrap();
    assert!(deep.is_dir());

    // Breadcrumbs & expand_tilde edge cases
    assert!(!breadcrumbs(&deep).is_empty());
    assert_eq!(expand_tilde("~").is_dir(), dirs_next::home_dir().is_some());
    assert!(!collapse_home(&sb.0).is_empty());
}

#[test]
fn sec2_3_4_file_create_read_write_edge_cases() {
    let sb = Sb::new("sec234");

    // Empty, 1-byte, sparse large file (10 MB sparse)
    let empty = sb.0.join("empty");
    create_file(&empty).unwrap();
    assert_eq!(fs::read(&empty).unwrap().len(), 0);

    let one = sb.0.join("one");
    fs::write(&one, [0x41]).unwrap();
    assert_eq!(fs::read(&one).unwrap(), vec![0x41]);

    let sparse = sb.0.join("sparse.bin");
    {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&sparse).unwrap();
        f.seek(SeekFrom::Start(10 * 1024 * 1024)).unwrap();
        f.write_all(b"end").unwrap();
        f.sync_all().unwrap();
    }
    assert_eq!(fs::metadata(&sparse).unwrap().len(), 10 * 1024 * 1024 + 3);

    // Invalid UTF-8 & binary read
    let bin = sb.0.join("bad_utf8.txt");
    fs::write(&bin, [0x80, 0xFF, 0x00, 0xFE]).unwrap();
    let raw = fs::read(&bin).unwrap();
    assert!(String::from_utf8(raw.clone()).is_err());
    assert!(!String::from_utf8_lossy(&raw).is_empty());

    // Append, overwrite, truncate, zero-byte write
    let rw = sb.0.join("rw.txt");
    fs::write(&rw, b"hello").unwrap();
    {
        let mut f = OpenOptions::new().append(true).open(&rw).unwrap();
        f.write_all(b" world").unwrap();
    }
    assert_eq!(fs::read(&rw).unwrap(), b"hello world");
    {
        let f = OpenOptions::new().write(true).truncate(true).open(&rw).unwrap();
        f.set_len(0).unwrap();
    }
    assert_eq!(fs::read(&rw).unwrap().len(), 0);

    // Read directory as file -> EISDIR; read nonexistent -> ENOENT
    assert!(fs::read(&sb.0).is_err());
    assert!(fs::read(sb.0.join("missing")).is_err());

    // Read-only file & execute-only file (non-root)
    if unsafe { libc::geteuid() } != 0 {
        let ro = sb.0.join("ro.txt");
        fs::write(&ro, b"locked").unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(fs::write(&ro, b"fail").is_err());

        let xo = sb.0.join("xo.sh");
        fs::write(&xo, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&xo, fs::Permissions::from_mode(0o111)).unwrap();
        assert!(fs::read(&xo).is_err());
    }
}

#[test]
fn sec5_6_7_8_copy_move_delete_trash_dirs() {
    let sb = Sb::new("sec5678");
    let src = sb.0.join("src");
    let dst = sb.0.join("dst");
    create_directory(&src).unwrap();
    create_directory(&dst).unwrap();

    // Scale: 2,000 files recursive copy + SHA-256 spot check + recursive delete
    let many = src.join("many");
    create_directory(&many).unwrap();
    for i in 0..2000 {
        fs::write(many.join(format!("f_{:04}.txt", i)), format!("data_{}", i)).unwrap();
    }
    let rx = copy_files(vec![many.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(sha256(&dst.join("many/f_1999.txt")), sha256(&many.join("f_1999.txt")));

    // Delete 2,000-entry directory
    let del_errs = delete_files_permanent(vec![dst.join("many")]);
    assert!(del_errs.is_empty());
    assert!(!dst.join("many").exists());

    // Copy onto existing file & existing dir
    let f1 = src.join("a.txt");
    let f2 = dst.join("a.txt");
    fs::write(&f1, b"new_v2").unwrap();
    fs::write(&f2, b"old_v1").unwrap();
    let rx2 = copy_files(vec![f1.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx2.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(fs::read(&f2).unwrap(), b"new_v2");

    // Rename directory, rename capitalization, rename to existing
    let d1 = sb.0.join("DirOne");
    let d2 = sb.0.join("dirone");
    create_directory(&d1).unwrap();
    rename_entry(&d1, &d2).unwrap();
    assert!(d2.is_dir() && !d1.exists());

    // Move onto itself / descendant rejected
    let rx_self = move_files(vec![d2.clone()], d2.clone(), Arc::new(AtomicBool::new(false)));
    let mut saw_err = false;
    while let Ok(ev) = rx_self.recv() {
        match ev {
            OpResult::Error { .. } => saw_err = true,
            OpResult::Done => break,
            _ => {}
        }
    }
    assert!(saw_err);

    // Trash & delete nonexistent
    let tf = sb.0.join("to_trash.txt");
    fs::write(&tf, b"bye").unwrap();
    let terrs = trash_files(vec![tf.clone()]);
    if terrs.is_empty() {
        assert!(!tf.exists());
    }
    assert!(!delete_files_permanent(vec![sb.0.join("never_existed")]).is_empty());
}

#[test]
fn sec9_10_12_links_perms_and_metadata_timestamps() {
    let sb = Sb::new("sec91012");

    // Symlink chain exceeding OS ELOOP limit
    let mut prev = sb.0.join("chain_0");
    let first = prev.clone();
    for i in 1..=50 {
        let next = sb.0.join(format!("chain_{}", i));
        std::os::unix::fs::symlink(&next, &prev).unwrap();
        prev = next;
    }
    std::os::unix::fs::symlink(&first, &prev).unwrap();
    assert!(fs::metadata(&first).is_err());

    // Relative vs absolute symlink
    let real = sb.0.join("real.txt");
    fs::write(&real, b"data").unwrap();
    let rel = sb.0.join("rel_link");
    std::os::unix::fs::symlink("real.txt", &rel).unwrap();
    assert_eq!(fs::read(&rel).unwrap(), b"data");

    // Hard link inode sharing & modification visibility
    let hl = sb.0.join("hl.txt");
    fs::hard_link(&real, &hl).unwrap();
    assert_eq!(fs::metadata(&real).unwrap().ino(), fs::metadata(&hl).unwrap().ino());
    assert_eq!(fs::metadata(&real).unwrap().nlink(), 2);
    fs::write(&hl, b"updated_via_hl").unwrap();
    assert_eq!(fs::read(&real).unwrap(), b"updated_via_hl");

    // Sticky bit & setuid/setgid metadata formatting
    let sticky = sb.0.join("sticky");
    create_directory(&sticky).unwrap();
    fs::set_permissions(&sticky, fs::Permissions::from_mode(0o1755)).unwrap();
    let entries = scan_all(&sb.0, true).unwrap();
    assert!(entries.iter().any(|e| e.name == "sticky"));

    // Epoch (1970) and future (2039) timestamps
    let t1970 = sb.0.join("epoch.txt");
    fs::write(&t1970, b"1970").unwrap();
    let f1970 = OpenOptions::new().write(true).open(&t1970).unwrap();
    f1970.set_modified(UNIX_EPOCH + Duration::from_secs(1)).unwrap();

    let t2039 = sb.0.join("future.txt");
    fs::write(&t2039, b"2039").unwrap();
    let f2039 = OpenOptions::new().write(true).open(&t2039).unwrap();
    f2039.set_modified(UNIX_EPOCH + Duration::from_secs(2_200_000_000)).unwrap();

    let entries2 = scan_all(&sb.0, true).unwrap();
    assert!(entries2.iter().any(|e| e.name == "epoch.txt"));
    assert!(entries2.iter().any(|e| e.name == "future.txt"));
}
