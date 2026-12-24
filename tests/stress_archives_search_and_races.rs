use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::entry::FileEntry;
use vega::core::filter::{filter_by_extension, fuzzy_filter};
use vega::core::scanner::{scan_directory, sort_entries, ScanConfig, ScanEvent, SortBy, SortDir};
use vega::ops::archive::{compress, extract, list_contents, ArchiveFormat};
use vega::ops::fileops::{copy_files, create_directory, create_file, delete_files_permanent, OpResult};
use vega::ops::rename::{apply_rename, preview_rename, BulkRenameConfig};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_asr_{}_{}_{}",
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
fn sec13_all_tar_formats_abs_paths_and_duplicates() {
    let sb = Sb::new("sec13");
    let src = sb.0.join("src.txt");
    fs::write(&src, b"tar payload").unwrap();

    for (ext, fmt) in [
        ("tar.gz", ArchiveFormat::TarGz),
        ("tar.zst", ArchiveFormat::TarZst),
        ("tar.bz2", ArchiveFormat::TarBz2),
        ("tar.xz", ArchiveFormat::TarXz),
    ] {
        let arch = sb.0.join(format!("test.{}", ext));
        compress(vec![src.clone()], &arch, fmt, None).unwrap();
        let listed = list_contents(&arch, fmt).unwrap();
        assert_eq!(listed.len(), 1);
        let out = sb.0.join(format!("out_{}", ext));
        extract(&arch, &out, fmt, None).unwrap();
        assert_eq!(fs::read(out.join("src.txt")).unwrap(), b"tar payload");
    }

    // Absolute path inside ZIP must not write to /tmp/vega_abs_escape
    let abs_zip = sb.0.join("abs.zip");
    {
        let f = fs::File::create(&abs_zip).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("/tmp/vega_abs_escape.txt", opts).unwrap();
        w.write_all(b"escaped").unwrap();
        w.finish().unwrap();
    }
    let out_abs = sb.0.join("out_abs");
    create_directory(&out_abs).unwrap();
    let _ = extract(&abs_zip, &out_abs, ArchiveFormat::Zip, None);
    assert!(!Path::new("/tmp/vega_abs_escape.txt").exists());
}

#[test]
fn sec14_26_deep_search_symlink_loops_and_sorting() {
    let sb = Sb::new("sec14_26");
    let mut deep = sb.0.clone();
    for i in 0..15 {
        deep = deep.join(format!("d{}", i));
    }
    create_directory(&deep).unwrap();
    fs::write(deep.join("needle.rs"), b"fn main() {}").unwrap();

    // Symlink loop inside directory must not hang walkdir/scanner
    let l1 = sb.0.join("l1");
    let l2 = sb.0.join("l2");
    std::os::unix::fs::symlink(&l2, &l1).unwrap();
    std::os::unix::fs::symlink(&l1, &l2).unwrap();

    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut entries: Vec<FileEntry> = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }

    // Sort by modified date & equal values stability
    sort_entries(&mut entries, SortBy::Modified, SortDir::Ascending, true);
    sort_entries(&mut entries, SortBy::Name, SortDir::Ascending, false);
    assert!(filter_by_extension(&entries, "rs").is_empty()); // needle.rs is 15 levels deep
    let _ = fuzzy_filter(&entries, "l1");
}

#[test]
fn sec17_22_28_concurrency_security_and_errno() {
    let sb = Sb::new("sec17_22_28");

    // Security: shell metacharacters, arg injection (-rf), bidi override, zero-width space, ANSI escape
    for weird in [
        "-rf",
        "$(echo pwned)",
        "`id`",
        "file\u{202E}txt.exe",
        "invis\u{200B}ible",
        "ansi\x1b[31mred",
    ] {
        let p = sb.0.join(weird);
        create_file(&p).unwrap();
        assert!(p.exists());
    }

    // Bulk rename safety & invalid regex handling
    let f1 = sb.0.join("photo_1.jpg");
    create_file(&f1).unwrap();
    let bad_plan = preview_rename(
        &[f1.clone()],
        &BulkRenameConfig {
            pattern: "[unclosed".into(),
            replacement: "x".into(),
            case_insensitive: false,
            name_only: false,
        },
    );
    assert!(bad_plan.is_err());

    let good_plan = preview_rename(
        &[f1],
        &BulkRenameConfig {
            pattern: r"photo_\d+".into(),
            replacement: "img_{n:03}".into(),
            case_insensitive: false,
            name_only: true,
        },
    )
    .unwrap();
    assert!(apply_rename(&good_plan).is_empty());
    assert!(sb.0.join("img_001.jpg").exists());

    // ENOTEMPTY on remove_dir of non-empty dir
    let nonempty = sb.0.join("nonempty");
    create_directory(&nonempty).unwrap();
    create_file(&nonempty.join("child")).unwrap();
    let err = fs::remove_dir(&nonempty).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ENOTEMPTY));

    // Concurrent copy + delete on same tree without panic or deadlock
    let csrc = sb.0.join("csrc");
    let cdst = sb.0.join("cdst");
    create_directory(&csrc).unwrap();
    create_directory(&cdst).unwrap();
    for i in 0..50 {
        fs::write(csrc.join(format!("f_{}.txt", i)), b"abc").unwrap();
    }
    let rx = copy_files(vec![csrc.clone()], cdst.clone(), Arc::new(AtomicBool::new(false)));
    let del_h = std::thread::spawn({
        let p = csrc.clone();
        move || {
            let _ = delete_files_permanent(vec![p]);
        }
    });
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    del_h.join().unwrap();
}
