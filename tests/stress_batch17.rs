// tests/stress_batch17.rs
//
// Tests for:
// - Sort by permissions
// - Sort numeric filenames naturally (f1 < f2 < f10)
// - Sort case-sensitive filenames
// - Change sorting while listing / refresh during sorting

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use vega::core::entry::{FileCategory, FileEntry, GitStatus};
use vega::core::scanner::{ScanConfig, ScanEvent, SortBy, SortDir, scan_directory, sort_entries};

fn mk(name: &str, perms: &str) -> FileEntry {
    FileEntry {
        path: PathBuf::from(format!("/tmp/{name}")),
        name: name.to_string(),
        extension: String::new(),
        is_dir: false,
        is_symlink: false,
        size: 10,
        modified: None,
        category: FileCategory::Document,
        git_status: GitStatus::None,
        color_tag: None,
        kanban_tag: None,
        permissions: perms.to_string(),
        selected: false,
    }
}

#[test]
fn b17_sort_natural_case_sensitive_and_permissions() {
    // 1. Sort numeric filenames naturally
    let mut nums = vec![
        mk("file10.txt", "rw-r--r--"),
        mk("file2.txt", "rw-r--r--"),
        mk("file1.txt", "rw-r--r--"),
        mk("file20.txt", "rw-r--r--"),
    ];
    sort_entries(&mut nums, SortBy::Name, SortDir::Ascending, true);
    let ordered: Vec<&str> = nums.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(ordered, vec!["file1.txt", "file2.txt", "file10.txt", "file20.txt"]);

    // 2. Sort case-sensitive filenames (uppercase ASCII < lowercase ASCII)
    let mut cased = vec![mk("apple.txt", "rw-r--r--"), mk("Zebra.txt", "rw-r--r--")];
    sort_entries(&mut cased, SortBy::NameCaseSensitive, SortDir::Ascending, true);
    assert_eq!(cased[0].name, "Zebra.txt");
    assert_eq!(cased[1].name, "apple.txt");

    // 3. Sort by permissions
    let mut perms = vec![
        mk("exec", "rwxr-xr-x"),
        mk("ro", "r--r--r--"),
        mk("rw", "rw-r--r--"),
    ];
    sort_entries(&mut perms, SortBy::Permissions, SortDir::Ascending, true);
    assert_eq!(perms[0].name, "ro");
    assert_eq!(perms[1].name, "rw");
    assert_eq!(perms[2].name, "exec");
}

#[test]
fn b17_change_sorting_while_listing_and_refresh() {
    let dir = std::env::temp_dir().join(format!("vega_b17_scan_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for i in 0..40 {
        fs::write(dir.join(format!("item_{i}.txt")), vec![b'x'; i + 1]).unwrap();
    }

    let rx = scan_directory(dir.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut acc = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => {
                acc.extend(b);
                sort_entries(&mut acc, SortBy::Size, SortDir::Descending, true);
                sort_entries(&mut acc, SortBy::Name, SortDir::Ascending, true);
            }
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert_eq!(acc.len(), 40);
    assert_eq!(acc[0].name, "item_0.txt");
    assert_eq!(acc[1].name, "item_1.txt");

    let _ = fs::remove_dir_all(&dir);
}
