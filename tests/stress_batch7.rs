use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::entry::FileEntry;
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{sort_entries, SortBy, SortDir};
use vega::ops::fileops::{copy_files, create_directory, create_file, rename_entry, OpResult};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b7_{}_{}_{}",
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
fn b7_rename_hidden_existing_dir_and_copy_invariants() {
    let sb = Sb::new("b7_ops");
    let f = sb.0.join("visible.txt");
    fs::write(&f, b"exact_content_123").unwrap();

    // Rename to hidden name
    let hid = sb.0.join(".now_hidden");
    rename_entry(&f, &hid).unwrap();
    assert!(hid.exists() && !f.exists());

    // Rename file onto existing directory must fail (EISDIR)
    let dir = sb.0.join("existing_dir");
    create_directory(&dir).unwrap();
    assert!(rename_entry(&hid, &dir).is_err());
    assert!(hid.exists());

    // Copy preserves source, no truncation, no extension change, no duplicates
    let dst = sb.0.join("dst");
    create_directory(&dst).unwrap();
    let rx = copy_files(vec![hid.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert!(hid.exists());
    assert_eq!(fs::read(dst.join(".now_hidden")).unwrap(), b"exact_content_123");
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
}

#[test]
fn b7_selection_survives_sorting_and_filtering() {
    let sb = Sb::new("b7_sel");
    let f1 = sb.0.join("alpha.txt");
    let f2 = sb.0.join("beta.txt");
    create_file(&f1).unwrap();
    create_file(&f2).unwrap();

    let mut e1 = FileEntry::from_path(f1).unwrap();
    let e2 = FileEntry::from_path(f2).unwrap();
    e1.selected = true;

    let mut entries = vec![e2, e1];
    sort_entries(&mut entries, SortBy::Name, SortDir::Ascending, true);
    assert_eq!(entries[0].name, "alpha.txt");
    assert!(entries[0].selected);

    let filtered = fuzzy_filter(&entries, "alpha");
    assert_eq!(filtered.len(), 1);
    assert!(filtered[0].selected);
}
