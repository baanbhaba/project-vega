use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::scanner::{scan_directory, ScanConfig, ScanEvent};
use vega::ops::fileops::{copy_files, create_directory, create_file, delete_files_permanent, OpResult};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b8_{}_{}_{}",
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
fn b8_create_dangling_long_and_broken_paths() {
    let sb = Sb::new("b8_create");
    let too_long = sb.0.join("x".repeat(400));
    assert!(create_file(&too_long).is_err());

    let dangling = sb.0.join("dangling_dest");
    std::os::unix::fs::symlink("/nonexistent/vega/target", &dangling).unwrap();
    // create_file uses create_new(true), which refuses to clobber a dangling symlink
    assert!(create_file(&dangling).is_err());

    let broken = sb.0.join("no_such_parent/child.txt");
    assert!(create_file(&broken).is_err());
}

#[test]
fn b8_delete_large_hidden_readonly_and_symlink_dir() {
    let sb = Sb::new("b8_del");
    let big = sb.0.join("big_10mb.bin");
    fs::write(&big, vec![1u8; 10 * 1024 * 1024]).unwrap();
    let hid = sb.0.join(".hidden_del");
    create_file(&hid).unwrap();
    let ro = sb.0.join("ro_del.txt");
    fs::write(&ro, b"ro").unwrap();
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o444)).unwrap();

    let sdir = sb.0.join("dir_with_syms");
    create_directory(&sdir).unwrap();
    std::os::unix::fs::symlink(&big, sdir.join("sym")).unwrap();

    assert!(delete_files_permanent(vec![big.clone(), hid.clone(), ro.clone(), sdir.clone()]).is_empty());
    assert!(!big.exists() && !hid.exists() && !ro.exists() && !sdir.exists());
}

#[test]
fn b8_copy_preserves_permissions_and_nav_deleted_dir_errors() {
    let sb = Sb::new("b8_perm_nav");
    let exe = sb.0.join("script.sh");
    fs::write(&exe, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();

    let dst = sb.0.join("dst");
    create_directory(&dst).unwrap();
    let rx = copy_files(vec![exe], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    let mode = fs::metadata(dst.join("script.sh")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);

    // Navigating to a deleted directory emits ScanEvent::Error
    let gone = sb.0.join("gone");
    create_directory(&gone).unwrap();
    fs::remove_dir(&gone).unwrap();
    let srx = scan_directory(gone, ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    assert!(matches!(srx.recv().unwrap(), ScanEvent::Error(_)));
}
