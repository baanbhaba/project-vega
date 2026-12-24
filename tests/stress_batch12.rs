// tests/stress_batch12.rs
//
// Stress & fault tests for:
// - Crash & recovery (truncated/corrupted preferences/bookmarks/history/queue, multi-op crash recovery, orphaned .vega.tmp files, incomplete transaction detection)
// - Concurrency & race conditions (simultaneous read/write, move/delete, rename/open, create/delete dir, chmod while copying, dir mutation during recursive copy/delete, replace while opening, dir-to-symlink swap, overlapping recursive ops, hundreds of simultaneous ops)
// - Scale & resource handling (deep 150-level dir trees, 100 simultaneous copy jobs, 20k search result sets, 10k queued operations)

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use vega::core::entry::{FileCategory, FileEntry, GitStatus};
use vega::core::filter::fuzzy_filter;
use vega::core::scanner::{ScanConfig, ScanEvent, scan_directory};
use vega::core::state_store::WorkspaceState;
use vega::ops::checksum::{ChecksumAlg, checksum_file};
use vega::ops::fileops::{
    OpResult, copy_files, create_directory, delete_files_permanent, move_files, rename_entry,
};
use vega::ops::queue::{JobStatus, OperationQueue};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b12_{}_{}_{}",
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

fn drain_op(rx: flume::Receiver<OpResult>) -> Vec<(PathBuf, String)> {
    let mut errs = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            OpResult::Error { path, reason } => errs.push((path, reason)),
            OpResult::Done => break,
            OpResult::Progress(_) => {}
        }
    }
    errs
}

#[test]
fn b12_crash_recovery_and_corrupted_state() {
    let sb = Sb::new("crash_rec");

    // 1. Crash while saving preferences / updating bookmarks / updating history (truncated JSON)
    let state_path = sb.0.join("workspace_state.json");
    let mut ws = WorkspaceState::default();
    ws.add_bookmark("Docs", sb.0.join("docs"));
    ws.save_to_file(&state_path).unwrap();
    let mut raw = fs::read_to_string(&state_path).unwrap();
    raw.truncate(raw.len() / 2);
    fs::write(&state_path, raw).unwrap();
    let recovered_ws = WorkspaceState::load_safe(&state_path);
    assert!(recovered_ws.bookmarks.is_empty());

    // 2. Crash during multiple simultaneous operations & incomplete transaction recovery (Copy, Move, Delete)
    let q_path = sb.0.join("queue.json");
    let mut q = OperationQueue::default();
    let id_cp = q.enqueue("copy", sb.0.join("a"), Some(sb.0.join("b")), 10, 1024);
    let id_mv = q.enqueue("move", sb.0.join("c"), Some(sb.0.join("d")), 5, 2048);
    let id_rm = q.enqueue("delete", sb.0.join("e"), None, 1, 512);
    let id_done = q.enqueue("copy", sb.0.join("f"), Some(sb.0.join("g")), 1, 128);
    q.set_status(id_cp, JobStatus::Running, None);
    q.set_status(id_mv, JobStatus::Running, None);
    q.set_status(id_rm, JobStatus::Running, None);
    q.set_status(id_done, JobStatus::Completed, None);
    q.save_to_file(&q_path).unwrap();

    let mut rec_q = OperationQueue::load_or_recover(&q_path);
    assert_eq!(rec_q.jobs.iter().find(|j| j.id == id_cp).unwrap().status, JobStatus::Partial);
    assert_eq!(rec_q.jobs.iter().find(|j| j.id == id_mv).unwrap().status, JobStatus::Partial);
    assert_eq!(rec_q.jobs.iter().find(|j| j.id == id_rm).unwrap().status, JobStatus::Partial);
    assert_eq!(rec_q.jobs.iter().find(|j| j.id == id_done).unwrap().status, JobStatus::Completed);

    // Retry recovered partial ops
    assert!(rec_q.retry(id_cp));
    assert!(rec_q.retry(id_mv));
    assert!(rec_q.retry(id_rm));
    assert_eq!(rec_q.jobs.iter().find(|j| j.id == id_cp).unwrap().status, JobStatus::Queued);

    // 3. Restart after corrupted operation history/queue
    let bad_q_path = sb.0.join("bad_queue.json");
    fs::write(&bad_q_path, b"{broken json!!!\x00").unwrap();
    let safe_q = OperationQueue::load_or_recover(&bad_q_path);
    assert!(safe_q.jobs.is_empty());

    // 4. Detect orphaned temporary files (.vega.tmp.<pid>)
    let orphan = sb.0.join("file.bin.vega.tmp.999999");
    fs::write(&orphan, b"partial-write").unwrap();
    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    let mut found_names = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            ScanEvent::Entries(b) => found_names.extend(b.into_iter().map(|e| e.name)),
            ScanEvent::Done { .. } | ScanEvent::Error(_) => break,
        }
    }
    assert!(found_names.iter().any(|n| n.contains(".vega.tmp.")));
}

#[test]
fn b12_concurrent_races_and_overlapping_trees() {
    let sb = Sb::new("conc_races");

    // 1. Read and write simultaneously
    let rw_f = sb.0.join("rw.bin");
    fs::write(&rw_f, vec![1u8; 4096]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let rw_c = rw_f.clone();
    let w_t = thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            let _ = fs::write(&rw_c, vec![2u8; 4096]);
        }
    });
    for _ in 0..40 {
        let _ = checksum_file(&rw_f, ChecksumAlg::Blake3);
    }
    stop.store(true, Ordering::Relaxed);
    w_t.join().unwrap();

    // 2. Move and delete simultaneously
    let mv_dst = sb.0.join("mv_dst");
    fs::create_dir_all(&mv_dst).unwrap();
    for i in 0..15 {
        let f = sb.0.join(format!("mv_del_{i}.txt"));
        fs::write(&f, b"x").unwrap();
        let f1 = f.clone();
        let f2 = f.clone();
        let d_c = mv_dst.clone();
        let t_mv = thread::spawn(move || drain_op(move_files(vec![f1], d_c, Arc::new(AtomicBool::new(false)))));
        let t_rm = thread::spawn(move || delete_files_permanent(vec![f2]));
        let _ = t_mv.join().unwrap();
        let _ = t_rm.join().unwrap();
    }

    // 3. Rename and open simultaneously
    let ro_a = sb.0.join("ro_a.txt");
    let ro_b = sb.0.join("ro_b.txt");
    fs::write(&ro_a, b"open-me").unwrap();
    let stop2 = Arc::new(AtomicBool::new(false));
    let stop2_c = stop2.clone();
    let (a_c, b_c) = (ro_a.clone(), ro_b.clone());
    let t_ren = thread::spawn(move || {
        while !stop2_c.load(Ordering::Relaxed) {
            let _ = rename_entry(&a_c, &b_c);
            let _ = rename_entry(&b_c, &a_c);
        }
    });
    for _ in 0..40 {
        let _ = fs::File::open(&ro_a);
    }
    stop2.store(true, Ordering::Relaxed);
    t_ren.join().unwrap();

    // 4. Create and delete the same directory simultaneously
    for i in 0..20 {
        let d = sb.0.join(format!("cd_dir_{i}"));
        let d1 = d.clone();
        let d2 = d.clone();
        let tc = thread::spawn(move || create_directory(&d1));
        let td = thread::spawn(move || delete_files_permanent(vec![d2]));
        let _ = tc.join().unwrap();
        let _ = td.join().unwrap();
    }

    // 5. Modify permissions while copying & modify directory during recursive copy/delete
    let rec_src = sb.0.join("rec_src");
    let rec_sub = rec_src.join("sub");
    fs::create_dir_all(&rec_sub).unwrap();
    for i in 0..20 {
        fs::write(rec_sub.join(format!("f_{i}.txt")), b"payload").unwrap();
    }
    let rec_dst = sb.0.join("rec_dst");
    fs::create_dir_all(&rec_dst).unwrap();
    let stop3 = Arc::new(AtomicBool::new(false));
    let stop3_c = stop3.clone();
    let rs_c = rec_sub.clone();
    let t_mut = thread::spawn(move || {
        let mut idx = 0usize;
        while !stop3_c.load(Ordering::Relaxed) {
            let p = rs_c.join(format!("dyn_{idx}.txt"));
            let _ = fs::write(&p, b"dyn");
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(if idx % 2 == 0 { 0o444 } else { 0o644 }));
            let _ = fs::remove_file(&p);
            idx += 1;
        }
    });
    let _ = drain_op(copy_files(vec![rec_src.clone()], rec_dst.clone(), Arc::new(AtomicBool::new(false))));
    stop3.store(true, Ordering::Relaxed);
    t_mut.join().unwrap();

    // Overlapping recursive operations (copy parent and child concurrently)
    let ov_dst1 = sb.0.join("ov_dst1");
    let ov_dst2 = sb.0.join("ov_dst2");
    fs::create_dir_all(&ov_dst1).unwrap();
    fs::create_dir_all(&ov_dst2).unwrap();
    let rs1 = rec_src.clone();
    let rsub1 = rec_sub.clone();
    let t_ov1 = thread::spawn(move || drain_op(copy_files(vec![rs1], ov_dst1, Arc::new(AtomicBool::new(false)))));
    let t_ov2 = thread::spawn(move || drain_op(copy_files(vec![rsub1], ov_dst2, Arc::new(AtomicBool::new(false)))));
    let _ = t_ov1.join().unwrap();
    let _ = t_ov2.join().unwrap();

    // Modify directory during recursive deletion
    let stop4 = Arc::new(AtomicBool::new(false));
    let stop4_c = stop4.clone();
    let rsub2 = rec_sub.clone();
    let t_add = thread::spawn(move || {
        let mut k = 0usize;
        while !stop4_c.load(Ordering::Relaxed) {
            let _ = fs::write(rsub2.join(format!("extra_{k}.txt")), b"1");
            k += 1;
        }
    });
    let _ = delete_files_permanent(vec![rec_src]);
    stop4.store(true, Ordering::Relaxed);
    t_add.join().unwrap();

    // Open a file while another thread replaces it & replace dir with symlink during traversal
    let rep_f = sb.0.join("rep.txt");
    let rep_tmp = sb.0.join("rep.tmp");
    fs::write(&rep_f, b"v1").unwrap();
    let stop5 = Arc::new(AtomicBool::new(false));
    let stop5_c = stop5.clone();
    let (rf, rt) = (rep_f.clone(), rep_tmp.clone());
    let t_rep = thread::spawn(move || {
        while !stop5_c.load(Ordering::Relaxed) {
            let _ = fs::write(&rt, b"v2");
            let _ = fs::rename(&rt, &rf);
        }
    });
    for _ in 0..30 {
        let _ = checksum_file(&rep_f, ChecksumAlg::Sha256);
    }
    stop5.store(true, Ordering::Relaxed);
    t_rep.join().unwrap();

    let trav_root = sb.0.join("trav_root");
    let trav_sub = trav_root.join("sub");
    let trav_ext = sb.0.join("trav_ext");
    fs::create_dir_all(&trav_sub).unwrap();
    fs::create_dir_all(&trav_ext).unwrap();
    let stop6 = Arc::new(AtomicBool::new(false));
    let stop6_c = stop6.clone();
    let ts_c = trav_sub.clone();
    let te_c = trav_ext.clone();
    let t_sym = thread::spawn(move || {
        let mut b = false;
        while !stop6_c.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&ts_c);
            let _ = fs::remove_dir_all(&ts_c);
            if b {
                let _ = symlink(&te_c, &ts_c);
            } else {
                let _ = fs::create_dir_all(&ts_c);
            }
            b = !b;
        }
    });
    for _ in 0..30 {
        let rx = scan_directory(trav_root.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
        while let Ok(ev) = rx.recv() {
            if matches!(ev, ScanEvent::Done { .. } | ScanEvent::Error(_)) { break; }
        }
    }
    stop6.store(true, Ordering::Relaxed);
    t_sym.join().unwrap();
}

#[test]
fn b12_scale_deep_trees_hundreds_ops_and_large_sets() {
    let sb = Sb::new("scale");

    // 1. Extremely deep directory tree (150 levels)
    let mut deep = sb.0.join("deep");
    for i in 0..150 {
        deep = deep.join(format!("d{i}"));
    }
    create_directory(&deep).unwrap();
    fs::write(deep.join("leaf.txt"), b"deep-leaf").unwrap();
    let deep_dst = sb.0.join("deep_dst");
    fs::create_dir_all(&deep_dst).unwrap();
    assert!(drain_op(copy_files(vec![sb.0.join("deep")], deep_dst.clone(), Arc::new(AtomicBool::new(false)))).is_empty());
    assert!(delete_files_permanent(vec![sb.0.join("deep"), deep_dst]).is_empty());

    // 2. Hundreds of simultaneous copy jobs (120 concurrent copy_files)
    let sim_src_dir = sb.0.join("sim_src");
    let sim_dst_dir = sb.0.join("sim_dst");
    fs::create_dir_all(&sim_src_dir).unwrap();
    fs::create_dir_all(&sim_dst_dir).unwrap();
    let mut receivers = Vec::new();
    for i in 0..120 {
        let s = sim_src_dir.join(format!("job_{i}.txt"));
        fs::write(&s, format!("payload_{i}").as_bytes()).unwrap();
        receivers.push(copy_files(vec![s], sim_dst_dir.clone(), Arc::new(AtomicBool::new(false))));
    }
    for rx in receivers {
        assert!(drain_op(rx).is_empty());
    }

    // 3. Huge search result sets (20,000 FileEntry items)
    let entries: Vec<FileEntry> = (0..20_000)
        .map(|i| FileEntry {
            path: sb.0.join(format!("match_target_{i}.txt")),
            name: format!("match_target_{i}.txt"),
            extension: "txt".to_string(),
            is_dir: false,
            is_symlink: false,
            size: i as u64,
            modified: None,
            category: FileCategory::Document,
            git_status: GitStatus::None,
            color_tag: None,
            kanban_tag: None,
            permissions: "rw-r--r--".to_string(),
            selected: false,
        })
        .collect();
    let hits = fuzzy_filter(&entries, "match_target");
    assert_eq!(hits.len(), 20_000);

    // 4. Huge file operation queue (10,000 jobs serialized & recovered)
    let mut big_q = OperationQueue::default();
    for i in 0..10_000u64 {
        big_q.enqueue("copy", sb.0.join(format!("s_{i}")), Some(sb.0.join(format!("d_{i}"))), (i % 5) as i32, 1024);
    }
    let big_q_path = sb.0.join("big_queue.json");
    big_q.save_to_file(&big_q_path).unwrap();
    let loaded_q = OperationQueue::load_or_recover(&big_q_path);
    assert_eq!(loaded_q.jobs.len(), 10_000);
}
