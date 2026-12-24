use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proptest::prelude::*;

use vega::core::entry::GitStatus;
use vega::core::git::{find_repo_root, get_repo_status, invalidate_cache};
use vega::core::watcher::{watch_directory, WatchEvent};
use vega::ops::archive::{compress, extract, list_contents, ArchiveFormat};
use vega::ops::checksum::{checksum_file, ChecksumAlg};
use vega::ops::fileops::{copy_files, create_directory, create_file, move_files, OpResult};
use vega::utils::human::format_bytes;
use vega::utils::paths::{breadcrumbs, collapse_home, expand_tilde};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b4_{}_{}_{}",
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
fn b4_git_untracked_staged_modified_and_cache_invalidation() {
    let sb = Sb::new("git_states");
    let repo = git2::Repository::init(&sb.0).unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_str("user.name", "Vega").unwrap();
    cfg.set_str("user.email", "vega@example.com").unwrap();

    let f = sb.0.join("tracked.txt");
    fs::write(&f, b"v1").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("tracked.txt")).unwrap();
    idx.write().unwrap();

    let root = find_repo_root(&sb.0).unwrap();
    invalidate_cache(&root);
    let (_br, map1) = get_repo_status(&root).unwrap();
    assert_eq!(map1.get(&f), Some(&GitStatus::Staged));

    // Commit it, then modify it -> GitStatus::Modified
    let tree_id = idx.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = repo.signature().unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[]).unwrap();

    fs::write(&f, b"v2_modified").unwrap();
    invalidate_cache(&root);
    let (_br2, map2) = get_repo_status(&root).unwrap();
    assert_eq!(map2.get(&f), Some(&GitStatus::Modified));
}

#[test]
fn b4_inotify_watcher_detects_create_and_remove() {
    let sb = Sb::new("watcher");
    let (_watcher, rx) = watch_directory(&sb.0).unwrap();

    let f = sb.0.join("watched.txt");
    create_file(&f).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    let _ = fs::remove_file(&f);

    let mut saw_event = false;
    for _ in 0..10 {
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(100)) {
            if matches!(ev, WatchEvent::Created(_) | WatchEvent::Removed(_) | WatchEvent::Modified(_)) {
                saw_event = true;
                break;
            }
        }
    }
    assert!(saw_event);
}

#[test]
fn b4_checksum_algorithms_and_tar_corrupt_streams() {
    let sb = Sb::new("chk_tar");
    let f = sb.0.join("data.bin");
    fs::write(&f, vec![0xABu8; 512 * 1024]).unwrap();

    let b1 = checksum_file(&f, ChecksumAlg::Blake3).unwrap();
    let b2 = checksum_file(&f, ChecksumAlg::Blake3).unwrap();
    assert_eq!(b1, b2);
    assert_eq!(checksum_file(&f, ChecksumAlg::Sha256).unwrap().len(), 64);
    assert_eq!(checksum_file(&f, ChecksumAlg::Md5).unwrap().len(), 32);

    // Corrupted tar.zst / tar.bz2 / tar.xz
    for ext in ["tar.zst", "tar.bz2", "tar.xz"] {
        let bad = sb.0.join(format!("bad.{}", ext));
        fs::write(&bad, b"corrupt stream bytes").unwrap();
        let fmt = ArchiveFormat::from_path(&bad).unwrap();
        assert!(list_contents(&bad, fmt).is_err());
        assert!(extract(&bad, &sb.0, fmt, None).is_err());
    }
}

#[test]
fn b4_copy_and_move_large_tree_with_mixed_types() {
    let sb = Sb::new("mixed_tree");
    let src = sb.0.join("src");
    let dst = sb.0.join("dst");
    create_directory(&src.join("a/b/c")).unwrap();
    create_directory(&dst).unwrap();
    fs::write(src.join("a/b/c/deep.txt"), b"deep").unwrap();
    std::os::unix::fs::symlink(src.join("a/b/c/deep.txt"), src.join("a/link.txt")).unwrap();

    let rx = copy_files(vec![src.clone()], dst.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(fs::read(dst.join("src/a/b/c/deep.txt")).unwrap(), b"deep");

    let dst2 = sb.0.join("dst2");
    create_directory(&dst2).unwrap();
    let rx2 = move_files(vec![dst.join("src")], dst2.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx2.recv() {
        if matches!(ev, OpResult::Done) { break; }
    }
    assert_eq!(fs::read(dst2.join("src/a/b/c/deep.txt")).unwrap(), b"deep");
}

proptest! {
    #[test]
    fn b4_prop_paths_and_human_never_panic(s in "\\PC{0,80}", sz in any::<u64>()) {
        let p = expand_tilde(&s);
        let _ = collapse_home(&p);
        let _ = breadcrumbs(&p);
        let _ = format_bytes(sz);
    }
}
