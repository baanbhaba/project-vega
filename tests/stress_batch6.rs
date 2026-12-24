use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use vega::core::scanner::{scan_directory, ScanConfig, ScanEvent};
use vega::ops::archive::{extract, ArchiveFormat};
use vega::ops::fileops::{
    copy_files, create_directory, delete_files_permanent, move_files, rename_entry, OpResult,
};

struct Sb(PathBuf);
impl Sb {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "vega_b6_{}_{}_{}",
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
fn b6_concurrent_copy_move_delete_rename_same_file() {
    let sb = Sb::new("conc_same");

    // Copy same file twice simultaneously
    let f = sb.0.join("src.txt");
    let d1 = sb.0.join("d1");
    let d2 = sb.0.join("d2");
    create_directory(&d1).unwrap();
    create_directory(&d2).unwrap();
    fs::write(&f, b"concurrent").unwrap();

    let rx1 = copy_files(vec![f.clone()], d1.clone(), Arc::new(AtomicBool::new(false)));
    let rx2 = copy_files(vec![f.clone()], d2.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx1.recv() { if matches!(ev, OpResult::Done) { break; } }
    while let Ok(ev) = rx2.recv() { if matches!(ev, OpResult::Done) { break; } }
    assert_eq!(fs::read(d1.join("src.txt")).unwrap(), b"concurrent");
    assert_eq!(fs::read(d2.join("src.txt")).unwrap(), b"concurrent");

    // Move same file twice simultaneously -> exactly one succeeds
    let mv1 = sb.0.join("mv1");
    let mv2 = sb.0.join("mv2");
    create_directory(&mv1).unwrap();
    create_directory(&mv2).unwrap();
    let rm1 = move_files(vec![f.clone()], mv1.clone(), Arc::new(AtomicBool::new(false)));
    let rm2 = move_files(vec![f.clone()], mv2.clone(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rm1.recv() { if matches!(ev, OpResult::Done) { break; } }
    while let Ok(ev) = rm2.recv() { if matches!(ev, OpResult::Done) { break; } }
    assert!(mv1.join("src.txt").exists() ^ mv2.join("src.txt").exists());

    // Delete same file twice simultaneously
    let del_target = if mv1.join("src.txt").exists() { mv1.join("src.txt") } else { mv2.join("src.txt") };
    let h1 = std::thread::spawn({ let p = del_target.clone(); move || delete_files_permanent(vec![p]) });
    let h2 = std::thread::spawn({ let p = del_target.clone(); move || delete_files_permanent(vec![p]) });
    let e1 = h1.join().unwrap();
    let e2 = h2.join().unwrap();
    assert!(e1.is_empty() || e2.is_empty());
    assert!(!del_target.exists());

    // Rename same file twice simultaneously
    let rsrc = sb.0.join("r.txt");
    fs::write(&rsrc, b"r").unwrap();
    let ra = sb.0.join("ra.txt");
    let rb = sb.0.join("rb.txt");
    let ha = std::thread::spawn({ let s = rsrc.clone(); let d = ra.clone(); move || rename_entry(&s, &d) });
    let hb = std::thread::spawn({ let s = rsrc.clone(); let d = rb.clone(); move || rename_entry(&s, &d) });
    let ra_ok = ha.join().unwrap().is_ok();
    let rb_ok = hb.join().unwrap().is_ok();
    assert!(ra_ok ^ rb_ok);
}

#[test]
fn b6_symlinks_self_loop_and_tar_with_symlink() {
    let sb = Sb::new("sym_b6");
    let self_link = sb.0.join("self");
    std::os::unix::fs::symlink(&self_link, &self_link).unwrap();
    assert!(fs::metadata(&self_link).is_err());

    // Scan directory containing self-referencing symlink
    let rx = scan_directory(sb.0.clone(), ScanConfig::default(), Arc::new(AtomicBool::new(false)));
    while let Ok(ev) = rx.recv() {
        if matches!(ev, ScanEvent::Done { .. } | ScanEvent::Error(_)) { break; }
    }

    // TAR containing a symlink entry
    let tar_path = sb.0.join("sym.tar.gz");
    {
        let f = fs::File::create(&tar_path).unwrap();
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        tar.append_link(&mut header, "my_link", "target.txt").unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }
    let out = sb.0.join("out");
    create_directory(&out).unwrap();
    // Extract onto existing directory
    let _ = extract(&tar_path, &out, ArchiveFormat::TarGz, None);
}
