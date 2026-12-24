// tests/stress_batch11.rs
//
// Stress & fault tests for:
// - Metadata & timestamps (negative timestamps, 2038 boundary, sparse files, unknown MIME, misleading extensions, move metadata preservation)
// - Archive edge cases (empty archive, unsupported compression method, invalid filenames, hard links, device nodes, FIFOs, bad checksums, file/dir conflicts)
// - Search & filter robustness (malformed regex, concurrent create/delete/rename, symlinks, inaccessible dirs, cancel/restart, no duplicates, invalidated results)

use std::collections::HashSet;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::entry::FileEntry;
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::ops::archive::{ArchiveFormat, extract, list_contents};
use vega::ops::checksum::{ChecksumAlg, checksum_file};
use vega::ops::fileops::{OpResult, copy_files, move_files};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b11_{}_{}_{}",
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

fn set_mtime_sec(path: &Path, sec: libc::time_t) {
    let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let times = [
        libc::timespec { tv_sec: sec, tv_nsec: 0 },
        libc::timespec { tv_sec: sec, tv_nsec: 0 },
    ];
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(rc, 0, "utimensat failed");
}

fn collect_entries(dir: &Path, cancel: Arc<AtomicBool>) -> Vec<FileEntry> {
    let rx = scan_directory(dir.to_path_buf(), ScanConfig::default(), cancel);
    let mut out = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => out.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    out
}

#[test]
fn b11_metadata_timestamps_sparse_and_move_perms() {
    let sb = Sb::new("meta_ts");

    // 1. Negative timestamp (pre-1970) and 2038 boundary
    let neg_f = sb.0.join("pre1970.txt");
    let y2038_f = sb.0.join("y2038.txt");
    fs::write(&neg_f, b"old").unwrap();
    fs::write(&y2038_f, b"future").unwrap();
    set_mtime_sec(&neg_f, -86400);
    set_mtime_sec(&y2038_f, (i32::MAX as libc::time_t) + 3600);

    // 2. Sparse file (10 MB logical size, 0 allocated blocks)
    let sparse = sb.0.join("sparse.bin");
    let f = File::create(&sparse).unwrap();
    f.set_len(10 * 1024 * 1024).unwrap();
    drop(f);

    // 3. Unknown MIME type & misleading extension
    let unk = sb.0.join("data.vega_unknown_xyz");
    fs::write(&unk, b"\x01\x02\x03\x04").unwrap();
    let mislead = sb.0.join("fake_photo.jpg");
    fs::write(&mislead, b"actually plain text").unwrap();

    let entries = collect_entries(&sb.0, Arc::new(AtomicBool::new(false)));
    assert!(entries.iter().any(|e| e.name == "pre1970.txt"));
    assert!(entries.iter().any(|e| e.name == "y2038.txt"));
    let sp = entries.iter().find(|e| e.name == "sparse.bin").unwrap();
    assert_eq!(sp.size, 10 * 1024 * 1024);
    assert!(entries.iter().any(|e| e.name == "data.vega_unknown_xyz"));
    assert!(entries.iter().any(|e| e.name == "fake_photo.jpg"));

    // Copy sparse file & verify checksum
    let dst = sb.0.join("dst");
    fs::create_dir_all(&dst).unwrap();
    let rx = copy_files(vec![sparse.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(
        checksum_file(&sparse, ChecksumAlg::Blake3).unwrap(),
        checksum_file(&dst.join("sparse.bin"), ChecksumAlg::Blake3).unwrap()
    );

    // 4. Metadata preservation during move
    let mv_src = sb.0.join("exec_move.sh");
    fs::write(&mv_src, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&mv_src, fs::Permissions::from_mode(0o750)).unwrap();
    let rx_mv = move_files(vec![mv_src], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_mv.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    let mode = fs::metadata(dst.join("exec_move.sh")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o750);
}

#[test]
fn b11_archive_hostile_and_special_entries() {
    let sb = Sb::new("arch_edge");
    let out = sb.0.join("out");

    // 1. Empty archive (0-byte .zip and .tar.gz)
    let empty_zip = sb.0.join("empty.zip");
    fs::write(&empty_zip, b"").unwrap();
    assert!(list_contents(&empty_zip, ArchiveFormat::Zip).is_err());
    assert!(extract(&empty_zip, &out, ArchiveFormat::Zip, None).is_err());

    let empty_tgz = sb.0.join("empty.tar.gz");
    fs::write(&empty_tgz, b"").unwrap();
    assert!(extract(&empty_tgz, &out, ArchiveFormat::TarGz, None).is_err());

    // 2. Archive with incorrect checksums (corrupt a valid zip's bytes)
    let valid_zip = sb.0.join("valid.zip");
    {
        let f = File::create(&valid_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("hello.txt", opts).unwrap();
        zw.write_all(b"hello checksum world").unwrap();
        zw.finish().unwrap();
    }
    let mut bad_crc_bytes = fs::read(&valid_zip).unwrap();
    // Flip a byte inside the payload (local header 30 + "hello.txt" 9 = offset 39+)
    if bad_crc_bytes.len() > 42 {
        bad_crc_bytes[42] ^= 0xFF;
    }
    let bad_crc_zip = sb.0.join("bad_crc.zip");
    fs::write(&bad_crc_zip, &bad_crc_bytes).unwrap();
    assert!(extract(&bad_crc_zip, &sb.0.join("out_crc"), ArchiveFormat::Zip, None).is_err());

    // 3. Unsupported compression method in ZIP (patch method field in both local and central directory headers to 99)
    let mut unsup_bytes = fs::read(&valid_zip).unwrap();
    if unsup_bytes.len() > 10 {
        unsup_bytes[8] = 99;
        unsup_bytes[9] = 0;
    }
    if let Some(cd_pos) = unsup_bytes.windows(4).position(|w| w == b"PK\x01\x02") {
        unsup_bytes[cd_pos + 10] = 99;
        unsup_bytes[cd_pos + 11] = 0;
    }
    let unsup_zip = sb.0.join("unsup.zip");
    fs::write(&unsup_zip, &unsup_bytes).unwrap();
    assert!(extract(&unsup_zip, &sb.0.join("out_unsup"), ArchiveFormat::Zip, None).is_err());

    // 4. Archive with conflicting file/directory entries ("conflict" file + "conflict/sub" file)
    let conflict_zip = sb.0.join("conflict.zip");
    {
        let f = File::create(&conflict_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("conflict", opts).unwrap();
        zw.write_all(b"file").unwrap();
        zw.start_file("conflict/sub.txt", opts).unwrap();
        zw.write_all(b"inside").unwrap();
        zw.finish().unwrap();
    }
    assert!(extract(&conflict_zip, &sb.0.join("out_conflict"), ArchiveFormat::Zip, None).is_err());

    // 5. TAR.GZ containing hard link, device node, FIFO, and invalid/control-char filename
    let special_tar = sb.0.join("special.tar.gz");
    {
        let f = File::create(&special_tar).unwrap();
        let gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let mut tb = tar::Builder::new(gz);

        let mut h_fifo = tar::Header::new_gnu();
        h_fifo.set_entry_type(tar::EntryType::Fifo);
        h_fifo.set_size(0);
        h_fifo.set_mode(0o644);
        h_fifo.set_cksum();
        tb.append_data(&mut h_fifo, "my_fifo", std::io::empty()).unwrap();

        let mut h_dev = tar::Header::new_gnu();
        h_dev.set_entry_type(tar::EntryType::Char);
        h_dev.set_size(0);
        h_dev.set_mode(0o644);
        h_dev.set_cksum();
        tb.append_data(&mut h_dev, "my_dev", std::io::empty()).unwrap();

        let mut h_link = tar::Header::new_gnu();
        h_link.set_entry_type(tar::EntryType::Link);
        h_link.set_size(0);
        h_link.set_mode(0o644);
        h_link.set_link_name("/etc/passwd").unwrap();
        h_link.set_cksum();
        tb.append_data(&mut h_link, "hardlink_escape", std::io::empty()).unwrap();

        let mut h_ctrl = tar::Header::new_gnu();
        h_ctrl.set_entry_type(tar::EntryType::Regular);
        let data = b"ctrl";
        h_ctrl.set_size(data.len() as u64);
        h_ctrl.set_mode(0o644);
        h_ctrl.set_cksum();
        tb.append_data(&mut h_ctrl, "bad\x07name.txt", &data[..]).unwrap();

        tb.finish().unwrap();
        tb.into_inner().unwrap().finish().unwrap();
    }
    let _ = list_contents(&special_tar, ArchiveFormat::TarGz);
    let out_tar = sb.0.join("out_tar");
    let _ = extract(&special_tar, &out_tar, ArchiveFormat::TarGz, None);
    // Must never write outside `out_tar`
    assert!(!sb.0.join("etc/passwd").exists());
}

#[test]
fn b11_search_races_cancel_and_edge_cases() {
    let sb = Sb::new("search_edge");
    let sub = sb.0.join("sub");
    fs::create_dir_all(&sub).unwrap();
    for i in 0..50 {
        fs::write(sb.0.join(format!("item_{i:02}.txt")), b"x").unwrap();
    }

    // 1. Inaccessible directory (0o000) & symlink in scanned directory
    let locked = sb.0.join("locked_sub");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("hidden.txt"), b"no").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let sym_file = sb.0.join("sym_item.txt");
    symlink(sb.0.join("item_00.txt"), &sym_file).unwrap();

    // 2. Search with malformed regex-like query ("[" / "(unclosed") must not panic
    let entries = collect_entries(&sb.0, Arc::new(AtomicBool::new(false)));
    let _ = fuzzy_filter(&entries, "[unclosed(regex*?");

    // 3. No duplicate paths in scan results
    let unique: HashSet<&PathBuf> = entries.iter().map(|e| &e.path).collect();
    assert_eq!(unique.len(), entries.len());

    // 4. Search through symlinks finds symlink entry
    let sym_hits = fuzzy_filter(&entries, "sym_item");
    assert!(!sym_hits.is_empty());

    // 5. Cancel a search & restart a cancelled search
    let cancel = Arc::new(AtomicBool::new(true));
    let cancelled_entries = collect_entries(&sb.0, cancel);
    assert!(cancelled_entries.len() <= entries.len());
    let restarted = collect_entries(&sb.0, Arc::new(AtomicBool::new(false)));
    assert_eq!(restarted.len(), entries.len());

    // 6. Search while files are created, deleted, and directories renamed
    let dyn_dir = sb.0.join("dyn");
    fs::create_dir_all(&dyn_dir).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let dd_c = dyn_dir.clone();
    let churner = thread::spawn(move || {
        let mut i = 0usize;
        while !stop_c.load(Ordering::Relaxed) {
            let p = dd_c.join(format!("f_{i}.txt"));
            let _ = fs::write(&p, b"1");
            let _ = fs::remove_file(&p);
            let d1 = dd_c.join("d1");
            let d2 = dd_c.join("d2");
            let _ = fs::create_dir_all(&d1);
            let _ = fs::rename(&d1, &d2);
            let _ = fs::remove_dir_all(&d2);
            i += 1;
        }
    });
    for _ in 0..25 {
        let e = collect_entries(&dyn_dir, Arc::new(AtomicBool::new(false)));
        let _ = fuzzy_filter(&e, "f_");
    }
    stop.store(true, Ordering::Relaxed);
    churner.join().unwrap();

    // 7. Search result becomes invalid before opening
    let target = sb.0.join("item_01.txt");
    let hit = fuzzy_filter(&entries, "item_01.txt").into_iter().next().unwrap();
    fs::remove_file(&target).unwrap();
    assert!(checksum_file(&hit.path, ChecksumAlg::Sha256).is_err());

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
}
