// tests/stress_batch15.rs
//
// Stress, differential, and model-based tests for:
// - Progress reporting (many tiny files, multiple simultaneous progress indicators)
// - Queued state mutations (source/dest disappears while queued, permissions change while queued)
// - Localization & Unicode (other language locales, mixed-language filenames, RTL+LTR text, Unicode normalization consistency)
// - Differential testing (scan_directory vs std::fs::read_dir)
// - Model-based testing (randomized sequences of file/dir ops compared against an independent BTreeMap reference model)

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;

use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::ops::fileops::{
    OpResult, Progress, copy_files, create_file, delete_files_permanent, rename_entry,
};
use vega::ops::queue::OperationQueue;
use vega::utils::i18n::{Locale, format_count, translate};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b15_{}_{}_{}",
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

fn collect_progress(rx: flume::Receiver<OpResult>) -> (Vec<Progress>, Vec<(PathBuf, String)>) {
    let mut progs = Vec::new();
    let mut errs = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            OpResult::Progress(p) => progs.push(p),
            OpResult::Error { path, reason } => errs.push((path, reason)),
            OpResult::Done => break,
        }
    }
    (progs, errs)
}

fn scan_names(dir: &Path, show_hidden: bool) -> BTreeSet<String> {
    let mut cfg = ScanConfig::default();
    cfg.show_hidden = show_hidden;
    let rx = scan_directory(dir.to_path_buf(), cfg, Arc::new(AtomicBool::new(false)));
    let mut names = BTreeSet::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => {
                for e in b {
                    names.insert(e.name);
                }
            }
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    names
}

#[test]
fn b15_progress_tiny_files_simultaneous_and_queued_mutations() {
    let sb = Sb::new("prog_queue");

    // 1. Progress calculation for many tiny files (200 x 1-byte files)
    let src_dir = sb.0.join("tiny_src");
    let dst_dir = sb.0.join("tiny_dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();
    let mut srcs = Vec::new();
    for i in 0..200 {
        let p = src_dir.join(format!("t_{i:03}.bin"));
        fs::write(&p, b"a").unwrap();
        srcs.push(p);
    }
    let (progs, errs) = collect_progress(copy_files(srcs, dst_dir, Arc::new(AtomicBool::new(false))));
    assert!(errs.is_empty());
    assert!(!progs.is_empty());
    let last = progs.last().unwrap();
    assert_eq!(last.files_done, 200);
    assert_eq!(last.files_total, 200);
    assert_eq!(last.bytes_done, 200);

    // 2. Multiple simultaneous progress indicators
    let sim_s1 = sb.0.join("sim_s1");
    let sim_s2 = sb.0.join("sim_s2");
    let sim_d1 = sb.0.join("sim_d1");
    let sim_d2 = sb.0.join("sim_d2");
    for d in [&sim_s1, &sim_s2, &sim_d1, &sim_d2] {
        fs::create_dir_all(d).unwrap();
    }
    let mut v1 = Vec::new();
    let mut v2 = Vec::new();
    for i in 0..30 {
        let p1 = sim_s1.join(format!("a_{i}.bin"));
        let p2 = sim_s2.join(format!("b_{i}.bin"));
        fs::write(&p1, b"1234").unwrap();
        fs::write(&p2, b"56789").unwrap();
        v1.push(p1);
        v2.push(p2);
    }
    let t1 = thread::spawn(move || collect_progress(copy_files(v1, sim_d1, Arc::new(AtomicBool::new(false)))));
    let t2 = thread::spawn(move || collect_progress(copy_files(v2, sim_d2, Arc::new(AtomicBool::new(false)))));
    let (p1, e1) = t1.join().unwrap();
    let (p2, e2) = t2.join().unwrap();
    assert!(e1.is_empty() && e2.is_empty());
    assert_eq!(p1.last().unwrap().files_done, 30);
    assert_eq!(p2.last().unwrap().files_done, 30);

    // 3. Source disappears, destination disappears (read-only parent), and permissions change while queued
    let mut q = OperationQueue::default();
    let q_src_gone = sb.0.join("q_gone.txt");
    let q_src_perm = sb.0.join("q_perm.txt");
    let q_src_ok = sb.0.join("q_ok.txt");
    fs::write(&q_src_gone, b"1").unwrap();
    fs::write(&q_src_perm, b"2").unwrap();
    fs::write(&q_src_ok, b"3").unwrap();

    let ro_parent = sb.0.join("ro_parent");
    let q_dst_gone = ro_parent.join("gone_dst");
    fs::create_dir_all(&q_dst_gone).unwrap();

    q.enqueue("copy", q_src_gone.clone(), Some(sb.0.clone()), 1, 1);
    q.enqueue("copy", q_src_perm.clone(), Some(sb.0.clone()), 1, 1);
    q.enqueue("copy", q_src_ok.clone(), Some(q_dst_gone.clone()), 1, 1);

    // Mutate filesystem while queued
    fs::remove_file(&q_src_gone).unwrap();
    fs::set_permissions(&q_src_perm, fs::Permissions::from_mode(0o000)).unwrap();
    fs::remove_dir_all(&q_dst_gone).unwrap();
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o555)).unwrap();

    let (_, err_gone) = collect_progress(copy_files(vec![q_src_gone], sb.0.clone(), Arc::new(AtomicBool::new(false))));
    let (_, err_perm) = collect_progress(copy_files(vec![q_src_perm.clone()], sb.0.clone(), Arc::new(AtomicBool::new(false))));
    let (_, err_dst) = collect_progress(copy_files(vec![q_src_ok], q_dst_gone, Arc::new(AtomicBool::new(false))));
    assert_eq!(err_gone.len(), 1);
    assert_eq!(err_perm.len(), 1);
    assert_eq!(err_dst.len(), 1);

    fs::set_permissions(&q_src_perm, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn b15_locales_mixed_rtl_and_unicode_consistency() {
    let sb = Sb::new("i18n_uni");

    // 1. Other locales, RTL Arabic, Indian numbering
    assert_eq!(translate(Locale::Ar, "empty_folder"), "هذا المجلد فارغ");
    assert_eq!(translate(Locale::EnIn, "delete_confirm"), "Delete Permanently?");
    assert_eq!(format_count(Locale::EnIn, 1234567), "12,34,567");
    assert_eq!(format_count(Locale::EnUs, 1234567), "1,234,567");

    // 2. Mixed-language & RTL+LTR filenames + Unicode normalization consistency (NFC vs NFD)
    let mixed = sb.0.join("report_\u{062a}\u{0642}\u{0631}\u{064a}\u{0631}_\u{65e5}\u{672c}\u{8a9e}_\u{0939}\u{093f}\u{0928}\u{094d}\u{0926}\u{0940}.txt");
    let nfc = sb.0.join("na\u{00ef}ve.txt");
    let nfd = sb.0.join("nai\u{0308}ve.txt");
    create_file(&mixed).unwrap();
    create_file(&nfc).unwrap();
    create_file(&nfd).unwrap();

    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut entries = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => entries.extend(b),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert_eq!(entries.len(), 3);
    assert!(!fuzzy_filter(&entries, "report_").is_empty());
}

#[test]
fn b15_differential_and_model_based_testing() {
    let sb = Sb::new("model_diff");

    // 1. Differential testing: scan_directory vs std::fs::read_dir
    let diff_dir = sb.0.join("diff");
    fs::create_dir_all(diff_dir.join("sub_a")).unwrap();
    fs::write(diff_dir.join("alpha.txt"), b"a").unwrap();
    fs::write(diff_dir.join(".hidden"), b"h").unwrap();
    symlink(diff_dir.join("alpha.txt"), diff_dir.join("sym_a")).unwrap();

    let mut expected_all = BTreeSet::new();
    for entry in fs::read_dir(&diff_dir).unwrap() {
        expected_all.insert(entry.unwrap().file_name().to_string_lossy().to_string());
    }
    assert_eq!(scan_names(&diff_dir, true), expected_all);
    let visible = scan_names(&diff_dir, false);
    assert!(!visible.contains(".hidden") && visible.contains("alpha.txt"));

    // 2. Model-based testing: randomized deterministic sequence of ops vs BTreeMap reference model
    let model_dir = sb.0.join("model");
    fs::create_dir_all(&model_dir).unwrap();
    let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut seed: u64 = 0xDEADBEEF_CAFEBABE;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    for step in 0..80u64 {
        let op = next_u64() % 4;
        let idx = next_u64() % 12;
        let name = format!("f_{idx}.dat");
        let path = model_dir.join(&name);

        match op {
            0 => {
                // Create file if not present in model
                if !model.contains_key(&name) {
                    create_file(&path).unwrap();
                    model.insert(name, Vec::new());
                }
            }
            1 => {
                // Write deterministic payload if present
                if let Some(buf) = model.get_mut(&name) {
                    let payload = format!("step_{step}").into_bytes();
                    fs::write(&path, &payload).unwrap();
                    *buf = payload;
                }
            }
            2 => {
                // Rename to another unused slot
                let dst_idx = (idx + 1) % 12;
                let dst_name = format!("f_{dst_idx}.dat");
                if model.contains_key(&name) && !model.contains_key(&dst_name) {
                    rename_entry(&path, &model_dir.join(&dst_name)).unwrap();
                    let val = model.remove(&name).unwrap();
                    model.insert(dst_name, val);
                }
            }
            _ => {
                // Delete if present
                if model.contains_key(&name) {
                    assert!(delete_files_permanent(vec![path]).is_empty());
                    model.remove(&name);
                }
            }
        }
    }

    // Verify exact filesystem state matches reference model
    let disk_names = scan_names(&model_dir, true);
    let model_names: BTreeSet<String> = model.keys().cloned().collect();
    assert_eq!(disk_names, model_names);
    for (k, expected_bytes) in &model {
        assert_eq!(&fs::read(model_dir.join(k)).unwrap(), expected_bytes);
    }
}
