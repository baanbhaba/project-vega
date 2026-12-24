use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::scanner::{scan_directory, ScanConfig, ScanEvent};
use vega::ops::archive::{extract, list_contents, ArchiveFormat};
use vega::ops::checksum::{checksum_file, ChecksumAlg};
use vega::ops::fileops::{copy_files, create_directory, create_file, delete_files_permanent, OpResult};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_end_{}_{}_{}",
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
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sec11_tmpfs_operations_on_dev_shm() {
    let shm = PathBuf::from("/dev/shm");
    if !shm.is_dir() {
        return;
    }
    let dir = shm.join(format!("vega_tmpfs_{}", std::process::id()));
    create_directory(&dir).unwrap();
    let f = dir.join("t.txt");
    create_file(&f).unwrap();
    fs::write(&f, b"tmpfs ok").unwrap();
    let dst = dir.join("sub");
    create_directory(&dst).unwrap();
    let rx = copy_files(vec![f.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(fs::read(dst.join("t.txt")).unwrap(), b"tmpfs ok");
    assert!(delete_files_permanent(vec![dir]).is_empty());
}

#[test]
fn sec13_archive_bomb_duplicates_and_unsupported() {
    let sb = Sb::new("arch_sec");

    // Duplicate filenames in ZIP rejected by zip writer/reader safely
    let dup_zip = sb.0.join("dup.zip");
    {
        let f = fs::File::create(&dup_zip).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("same.txt", opts).unwrap();
        w.write_all(b"first").unwrap();
        assert!(w.start_file("same.txt", opts).is_err());
        w.finish().unwrap();
    }
    assert_eq!(list_contents(&dup_zip, ArchiveFormat::Zip).unwrap().len(), 1);

    // Unsupported format returns None
    assert!(ArchiveFormat::from_path(&sb.0.join("file.7z")).is_none());

    // Archive bomb (> 512 MB compressed zeros) must be rejected
    let bomb_zip = sb.0.join("bomb.zip");
    {
        let f = fs::File::create(&bomb_zip).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        w.start_file("zeros.bin", opts).unwrap();
        let chunk = vec![0u8; 1024 * 1024];
        for _ in 0..520 {
            w.write_all(&chunk).unwrap();
        }
        w.finish().unwrap();
    }
    let out = sb.0.join("bomb_out");
    create_directory(&out).unwrap();
    assert!(extract(&bomb_zip, &out, ArchiveFormat::Zip, None).is_err());
}

#[test]
fn sec18_no_fd_leaks_across_repeated_scans_and_checksums() {
    let sb = Sb::new("fd_leak");
    for i in 0..20 {
        fs::write(sb.0.join(format!("f_{}.txt", i)), b"hello").unwrap();
    }

    let fd_count = || fs::read_dir("/proc/self/fd").map(|d| d.count()).unwrap_or(0);
    let before = fd_count();

    for _ in 0..50 {
        let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
        while let Ok(ev) = rx.recv() {
            if matches!(ev, ScanEvent::Done { .. } | ScanEvent::Error(_)) { break; }
        }
        let _ = checksum_file(&sb.0.join("f_0.txt"), ChecksumAlg::Sha256);
    }

    let after = fd_count();
    assert!(after <= before + 4, "FD leak detected: before={}, after={}", before, after);
}
