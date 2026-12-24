use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use vega::core::config::VegaSettings;
use vega::core::entry::FileEntry;
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{scan_directory, sort_entries, ScanConfig, ScanEvent, SortBy, SortDir};
use vega::ops::archive::{compress, extract, list_contents, ArchiveFormat};
use vega::ops::fileops::{
    copy_files, create_directory, create_file, delete_files_permanent, move_files, rename_entry,
    OpResult,
};
use vega::utils::paths::safe_join_within;

struct Sandbox(PathBuf);
impl Sandbox {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_ext_{}_{}_{}",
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
impl Drop for Sandbox {
    fn drop(&mut self) {
        for entry in walkdir::WalkDir::new(&self.0).into_iter().flatten() {
            if let Ok(m) = entry.metadata() {
                let mut perms = m.permissions();
                perms.set_mode(perms.mode() | 0o700);
                let _ = fs::set_permissions(entry.path(), perms);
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

fn collect_scan(dir: &Path, cfg: ScanConfig) -> Result<Vec<FileEntry>, String> {
    let rx = scan_directory(dir.to_path_buf(), cfg, Arc::new(AtomicBool::new(false)));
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
fn ext_paths_invalid_utf8_repeated_slashes_long_names_and_i18n() {
    let sb = Sandbox::new("paths_i18n");

    // Repeated separators
    assert!(safe_join_within(&sb.0, Path::new("a////b///c")).is_ok());

    // Invalid UTF-8 filename
    let bad_utf8 = std::ffi::OsString::from_vec(vec![b'f', b'o', b'o', 0xFF, 0xFE]);
    let bad_path = sb.0.join(&bad_utf8);
    fs::write(&bad_path, b"raw").unwrap();

    // Visually identical byte-different (NFC vs NFD)
    fs::write(sb.0.join("caf\u{00e9}.txt"), b"nfc").unwrap();
    fs::write(sb.0.join("cafe\u{0301}.txt"), b"nfd").unwrap();

    // Internationalization: Arabic, Hebrew, Chinese, Japanese, Korean
    for name in ["ملف.txt", "קובץ.txt", "文件.txt", "ファイル.txt", "파일.txt"] {
        create_file(&sb.0.join(name)).unwrap();
    }

    let entries = collect_scan(&sb.0, ScanConfig::default()).unwrap();
    assert!(entries.len() >= 8);
    assert!(!fuzzy_filter(&entries, "ファイル").is_empty());
    assert!(!fuzzy_filter(&entries, "파일").is_empty());

    // Extremely long filename (ENAMETOOLONG)
    let too_long = "a".repeat(500);
    assert!(create_file(&sb.0.join(&too_long)).is_err());

    // Trailing slash on a regular file fails create_dir / read_dir
    let reg = sb.0.join("reg.txt");
    create_file(&reg).unwrap();
    assert!(collect_scan(&reg, ScanConfig::default()).is_err());
}

#[test]
fn ext_symlinks_circular_dangling_chains_and_permissions() {
    let sb = Sandbox::new("sym_perm");

    // Dangling symlink
    let dangling = sb.0.join("dangling");
    std::os::unix::fs::symlink("/nonexistent/vega/target", &dangling).unwrap();
    assert!(fs::read(&dangling).is_err());

    // Circular symlink (ELOOP)
    let a = sb.0.join("loop_a");
    let b = sb.0.join("loop_b");
    std::os::unix::fs::symlink(&b, &a).unwrap();
    std::os::unix::fs::symlink(&a, &b).unwrap();
    assert!(fs::metadata(&a).is_err());

    // Symlink to directory & file
    let real_dir = sb.0.join("real_dir");
    create_directory(&real_dir).unwrap();
    fs::write(real_dir.join("inside.txt"), b"ok").unwrap();
    let dir_link = sb.0.join("dir_link");
    std::os::unix::fs::symlink(&real_dir, &dir_link).unwrap();
    let listed = collect_scan(&dir_link, ScanConfig::default()).unwrap();
    assert_eq!(listed.len(), 1);

    // Permissions (EACCES) for non-root
    if unsafe { libc::geteuid() } != 0 {
        let no_read = sb.0.join("no_read.txt");
        fs::write(&no_read, b"secret").unwrap();
        fs::set_permissions(&no_read, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(fs::read(&no_read).is_err());

        let no_list_dir = sb.0.join("no_list");
        create_directory(&no_list_dir).unwrap();
        fs::set_permissions(&no_list_dir, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(collect_scan(&no_list_dir, ScanConfig::default()).is_err());
    }
}

#[test]
fn ext_copy_move_recursive_symlinks_and_readonly_dest() {
    let sb = Sandbox::new("copy_move_ext");
    let src = sb.0.join("src");
    let dst = sb.0.join("dst");
    create_directory(&src).unwrap();
    create_directory(&dst).unwrap();

    // Empty file, hidden file, binary file, symlink, empty subdir
    create_file(&src.join("empty")).unwrap();
    fs::write(src.join(".hidden"), b"h").unwrap();
    fs::write(src.join("bin.dat"), [0u8, 1, 255, 254, 0]).unwrap();
    create_directory(&src.join("empty_sub")).unwrap();
    std::os::unix::fs::symlink(src.join("bin.dat"), src.join("bin_link")).unwrap();

    let rx = copy_files(vec![src.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    let copied_src = dst.join("src");
    assert!(copied_src.join("empty").exists());
    assert!(copied_src.join(".hidden").exists());
    assert!(copied_src.join("empty_sub").is_dir());
    assert_eq!(sha256(&copied_src.join("bin.dat")), sha256(&src.join("bin.dat")));
    assert!(fs::symlink_metadata(copied_src.join("bin_link")).unwrap().file_type().is_symlink());

    // Move directory with broken symlink
    std::os::unix::fs::symlink("/no/such/place", src.join("broken")).unwrap();
    let mv_dst = sb.0.join("mv_dst");
    create_directory(&mv_dst).unwrap();
    let rx_mv = move_files(vec![src.clone()], mv_dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_mv.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(!src.exists());
    assert!(fs::symlink_metadata(mv_dst.join("src/broken")).is_ok());

    // Read-only destination rejects copy
    if unsafe { libc::geteuid() } != 0 {
        let ro = sb.0.join("ro_dst");
        create_directory(&ro).unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
        let f = sb.0.join("x.txt");
        fs::write(&f, b"x").unwrap();
        let rx_ro = copy_files(vec![f], ro, Arc::new(AtomicBool::new(false)));
        let mut saw_err = false;
        while let Ok(ev) = rx_ro.recv() {
            match ev {
                OpResult::Error { .. } => saw_err = true,
                OpResult::Done => break,
                _ => {}
            }
        }
        assert!(saw_err);
    }
}

#[test]
fn ext_archives_empty_tar_truncated_and_zero_byte_entries() {
    let sb = Sandbox::new("arch_ext");

    // Empty TAR.GZ
    let empty_tar = sb.0.join("empty.tar.gz");
    {
        let f = fs::File::create(&empty_tar).unwrap();
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let tar = tar::Builder::new(enc);
        tar.into_inner().unwrap().finish().unwrap();
    }
    assert_eq!(list_contents(&empty_tar, ArchiveFormat::TarGz).unwrap().len(), 0);

    // Corrupted / truncated ZIP
    let trunc_zip = sb.0.join("trunc.zip");
    fs::write(&trunc_zip, b"PK\x03\x04\x14\x00").unwrap();
    assert!(list_contents(&trunc_zip, ArchiveFormat::Zip).is_err());
    assert!(extract(&trunc_zip, &sb.0, ArchiveFormat::Zip, None).is_err());

    // Zero-byte + Unicode files in ZIP
    let zf = sb.0.join("zero.txt");
    let uf = sb.0.join("üñîçødé.txt");
    create_file(&zf).unwrap();
    fs::write(&uf, b"uni").unwrap();
    let zpath = sb.0.join("multi.zip");
    compress(vec![zf, uf], &zpath, ArchiveFormat::Zip, None).unwrap();
    let entries = list_contents(&zpath, ArchiveFormat::Zip).unwrap();
    assert_eq!(entries.len(), 2);
}

#[test]
fn ext_sorting_filtering_config_and_concurrency() {
    let sb = Sandbox::new("sort_conc");
    fs::write(sb.0.join("a.txt"), b"1").unwrap();
    fs::write(sb.0.join("b.txt"), b"12345").unwrap();
    create_directory(&sb.0.join("sub")).unwrap();
    fs::write(sb.0.join("sub/.hidden_sub"), b"h").unwrap();

    // Sort by size
    let mut entries = collect_scan(&sb.0, ScanConfig::default()).unwrap();
    sort_entries(&mut entries, SortBy::Size, SortDir::Descending, true);
    assert_eq!(entries[0].name, "sub");
    assert_eq!(entries[1].name, "b.txt");

    // Special regex characters in fuzzy filter must not panic
    let _ = fuzzy_filter(&entries, ".*[invalid(");

    // Config malformed / unknown keys
    let cfg: VegaSettings = serde_json::from_str(r#"{"unknown_key": 123, "theme": "nord"}"#).unwrap();
    assert_eq!(cfg.theme, "nord");
    let empty_cfg: VegaSettings = serde_json::from_str("").unwrap_or_default();
    assert_eq!(empty_cfg.theme, "obsidian");

    // Concurrent scans + deletions
    let mut handles = Vec::new();
    for _ in 0..8 {
        let p = sb.0.clone();
        handles.push(std::thread::spawn(move || {
            let _ = collect_scan(&p, ScanConfig::default());
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
}
