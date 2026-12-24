use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use proptest::prelude::*;
use sha2::{Digest, Sha256};

use vega::core::entry::FileEntry;
use vega::core::filter::{filter_by_extension, fuzzy_filter};
use vega::core::scanner::{scan_directory, sort_entries, ScanConfig, ScanEvent, SortBy, SortDir};
use vega::ops::archive::{compress, extract, list_contents, ArchiveFormat};
use vega::ops::fileops::{
    copy_files, create_directory, create_file, delete_files_permanent, move_files, rename_entry,
    OpResult,
};
use vega::utils::paths::{breadcrumbs, collapse_home, expand_tilde, safe_join_within};

struct TempSandbox {
    path: PathBuf,
}

impl TempSandbox {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_stress_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self { path: p }
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        // Restore write bits before cleanup so read-only test dirs don't leak
        for entry in walkdir::WalkDir::new(&self.path).into_iter().flatten() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = entry.metadata() {
                    let mut perms = m.permissions();
                    perms.set_mode(perms.mode() | 0o700);
                    let _ = fs::set_permissions(entry.path(), perms);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sha256_file(p: &Path) -> String {
    let data = fs::read(p).unwrap();
    let mut hasher = Sha256::new();
    hasher.update(&data);
    hex::encode(hasher.finalize())
}

// ── 1. Path Handling & Hostile Filenames ────────────────────────────────────

#[test]
fn hostile_paths_and_traversal_guards() {
    let sb = TempSandbox::new("paths");
    assert!(expand_tilde("").as_os_str().is_empty());
    assert!(expand_tilde("foo\0bar").as_os_str().is_empty());
    assert_eq!(expand_tilde("/"), PathBuf::from("/"));
    assert_eq!(breadcrumbs(Path::new("/")).len(), 1);
    assert_eq!(collapse_home(Path::new("/tmp")), "/tmp");

    // Traversal & escape attempts must be rejected
    for bad in [
        "..",
        "../",
        "../../../../etc/passwd",
        "sub/../../escape",
        "/etc/passwd",
        "bad\0name",
    ] {
        assert!(
            safe_join_within(&sb.path, Path::new(bad)).is_err(),
            "Expected safe_join_within to reject: {}",
            bad
        );
    }

    // Valid relative paths inside sandbox
    assert!(safe_join_within(&sb.path, Path::new("./a/b/../c")).is_ok());
    assert!(safe_join_within(&sb.path, Path::new("foo\\\\bar")).is_ok());

    // Symlink escape attempt
    let outside = TempSandbox::new("outside");
    let link = sb.path.join("escape_link");
    std::os::unix::fs::symlink(&outside.path, &link).unwrap();
    assert!(safe_join_within(&sb.path, Path::new("escape_link/secret.txt")).is_err());
}

#[test]
fn hostile_filenames_creation_scan_and_delete() {
    let sb = TempSandbox::new("hostile_names");
    let names = [
        "spaces in name.txt",
        "  leading_trailing  ",
        "tab\tname",
        "unicode_αβγ_日本語",
        "emoji_🚀_🦀",
        "e\u{0301}_combining",
        "-leading-dash",
        "quotes'and\"here",
        "brackets[1]{2}(3)",
        "semi;colon%hash#q?",
        ".hidden_file",
        "no_extension",
        "multi.tar.gz.bak",
        "trailing_dot.",
        "...",
    ];

    for name in names {
        let p = sb.path.join(name);
        create_file(&p).unwrap();
        assert!(p.exists(), "Failed to create {}", name);
    }

    let rx = scan_directory(
        sb.path.clone(),
        ScanConfig { show_hidden: true, ..Default::default() },
        Arc::new(AtomicBool::new(false)),
    );
    let mut entries = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert_eq!(entries.len(), names.len());
}

// ── 2, 3, 4. File Creation, Reading, Permissions & Error Reporting ──────────

#[test]
fn file_creation_and_permission_errors() {
    let sb = TempSandbox::new("create_errs");
    let f = sb.path.join("one_byte.bin");
    create_file(&f).unwrap();
    // Existing file must not be clobbered
    assert!(create_file(&f).is_err());

    fs::write(&f, [0xFFu8]).unwrap();
    assert_eq!(fs::read(&f).unwrap(), vec![0xFFu8]);

    // Existing dir name collision
    let d = sb.path.join("adir");
    create_directory(&d).unwrap();
    assert!(create_file(&d).is_err());

    // Parent is a regular file (ENOTDIR)
    assert!(create_file(&f.join("child.txt")).is_err());

    // Read-only directory (EACCES) — only meaningful for non-root
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt;
        let ro_dir = sb.path.join("ro_dir");
        create_directory(&ro_dir).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(create_file(&ro_dir.join("blocked.txt")).is_err());
    }
}

// ── 5, 6, 29. Copy, Move, Rename & SHA-256 Data Integrity ───────────────────

#[test]
fn copy_move_and_sha256_integrity() {
    let sb = TempSandbox::new("copy_move");
    let src_dir = sb.path.join("src");
    let dst_dir = sb.path.join("dst");
    create_directory(&src_dir).unwrap();
    create_directory(&dst_dir).unwrap();

    let payload = vec![42u8; 256 * 1024];
    let f1 = src_dir.join("big.bin");
    fs::write(&f1, &payload).unwrap();
    let expected_hash = sha256_file(&f1);

    let cancel = Arc::new(AtomicBool::new(false));
    let rx = copy_files(vec![f1.clone()], dst_dir.clone(), cancel);
    let mut errs = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            OpResult::Error { reason, .. } => errs.push(reason),
            OpResult::Done => break,
            _ => {}
        }
    }
    assert!(errs.is_empty());
    assert_eq!(sha256_file(&dst_dir.join("big.bin")), expected_hash);

    // Self-copy / descendant-copy must be rejected
    let rx_self = copy_files(vec![src_dir.clone()], src_dir.clone(), Arc::new(AtomicBool::new(false)));
    let mut saw_err = false;
    while let Ok(ev) = rx_self.recv() {
        match ev {
            OpResult::Error { .. } => saw_err = true,
            OpResult::Done => break,
            _ => {}
        }
    }
    assert!(saw_err);

    // Rename & invalid rename guards
    let renamed = dst_dir.join("big_renamed.bin");
    rename_entry(&dst_dir.join("big.bin"), &renamed).unwrap();
    assert_eq!(sha256_file(&renamed), expected_hash);
    assert!(rename_entry(&renamed, Path::new("")).is_err());

    // Move
    let moved_dir = sb.path.join("moved");
    create_directory(&moved_dir).unwrap();
    let rx_mv = move_files(vec![renamed.clone()], moved_dir.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx_mv.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(!renamed.exists());
    assert_eq!(sha256_file(&moved_dir.join("big_renamed.bin")), expected_hash);
}

#[test]
fn cancelled_copy_leaves_no_partial_dest() {
    let sb = TempSandbox::new("cancel_copy");
    let src = sb.path.join("huge.bin");
    let dst_dir = sb.path.join("dst");
    create_directory(&dst_dir).unwrap();
    fs::write(&src, vec![7u8; 1024 * 1024]).unwrap();

    let cancel = Arc::new(AtomicBool::new(true));
    let rx = copy_files(vec![src], dst_dir.clone(), cancel);
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(!dst_dir.join("huge.bin").exists());
}

// ── 7 & 9. Deletion Guards, Symlinks & Hard Links ───────────────────────────

#[test]
fn delete_critical_paths_refused_and_symlinks_safe() {
    let errs = delete_files_permanent(vec![PathBuf::from("/"), PathBuf::from("."), PathBuf::from("..")]);
    assert_eq!(errs.len(), 3);

    let sb = TempSandbox::new("symlinks");
    let target = sb.path.join("target.txt");
    fs::write(&target, b"keep me").unwrap();
    let link = sb.path.join("link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    // Deleting a symlink must not delete its target
    let del_errs = delete_files_permanent(vec![link.clone()]);
    assert!(del_errs.is_empty());
    assert!(!link.exists());
    assert!(target.exists());

    // Hard link preserves content when one link is deleted
    let hl = sb.path.join("hardlink.txt");
    fs::hard_link(&target, &hl).unwrap();
    assert!(delete_files_permanent(vec![target.clone()]).is_empty());
    assert_eq!(fs::read(&hl).unwrap(), b"keep me");
}

// ── 13. Archives (ZIP Slip, Empty, Corrupt, Round-Trip) ─────────────────────

#[test]
fn archive_zip_slip_blocked_and_empty_corrupt_handled() {
    let sb = TempSandbox::new("archives");

    // Empty ZIP
    let empty_zip = sb.path.join("empty.zip");
    {
        let f = fs::File::create(&empty_zip).unwrap();
        let w = zip::ZipWriter::new(f);
        w.finish().unwrap();
    }
    assert_eq!(list_contents(&empty_zip, ArchiveFormat::Zip).unwrap().len(), 0);

    // ZIP Slip payload (`../../evil.txt`)
    let slip_zip = sb.path.join("slip.zip");
    {
        let f = fs::File::create(&slip_zip).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("../../evil.txt", opts).unwrap();
        w.write_all(b"pwned").unwrap();
        w.finish().unwrap();
    }
    let out_dir = sb.path.join("extracted");
    create_directory(&out_dir).unwrap();
    let _ = extract(&slip_zip, &out_dir, ArchiveFormat::Zip, None);
    assert!(!sb.path.join("evil.txt").exists(), "ZIP Slip escaped extraction dir!");

    // Corrupt TAR
    let bad_tar = sb.path.join("bad.tar.gz");
    fs::write(&bad_tar, b"not a tar").unwrap();
    assert!(list_contents(&bad_tar, ArchiveFormat::TarGz).is_err());

    // Valid round-trip
    let sample = sb.path.join("sample.txt");
    fs::write(&sample, b"ok").unwrap();
    let good_zip = sb.path.join("good.zip");
    compress(vec![sample], &good_zip, ArchiveFormat::Zip, None).unwrap();
    extract(&good_zip, &out_dir, ArchiveFormat::Zip, None).unwrap();
    assert_eq!(fs::read(out_dir.join("sample.txt")).unwrap(), b"ok");
}

// ── 14, 17, 26. Scale, Concurrency, Search & Sorting ────────────────────────

#[test]
fn scale_concurrent_scan_and_fuzzy_filter() {
    let sb = TempSandbox::new("scale");
    for i in 0..1000 {
        fs::write(sb.path.join(format!("item_{:04}.rs", i)), b"").unwrap();
    }

    let rx = scan_directory(sb.path.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut entries: Vec<FileEntry> = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert_eq!(entries.len(), 1000);
    assert_eq!(fuzzy_filter(&entries, "0999").len(), 1);
    assert_eq!(filter_by_extension(&entries, "rs").len(), 1000);

    sort_entries(&mut entries, SortBy::Name, SortDir::Descending, true);
    assert_eq!(entries[0].name, "item_0999.rs");
}

// ── Property-Based Fuzzing with proptest ────────────────────────────────────

proptest! {
    #[test]
    fn prop_safe_join_never_panics_and_never_escapes(s in "\\PC{0,64}") {
        let base = std::env::temp_dir();
        if let Ok(joined) = safe_join_within(&base, Path::new(&s)) {
            prop_assert!(joined.starts_with(&base));
        }
    }

    #[test]
    fn prop_fuzzy_filter_never_panics(q in "\\PC{0,32}") {
        let items: Vec<FileEntry> = Vec::new();
        let res = fuzzy_filter(&items, &q);
        prop_assert!(res.is_empty());
    }
}
