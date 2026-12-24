// src/ops/archive.rs
//
// Built-in archive compression and extraction.
// Supports: .zip, .tar.gz, .tar.zst, .tar.bz2, .tar.xz

use std::path::{Path, PathBuf};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};

use flume::Sender;

#[derive(Debug, Clone)]
pub struct ArchiveEntryInfo {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

/// Archive format variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    Rar,
    TarGz,
    TarZst,
    TarBz2,
    TarXz,
}

impl ArchiveFormat {
    /// Infer format from file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        if name.ends_with(".zip") { return Some(Self::Zip); }
        if name.ends_with(".rar") { return Some(Self::Rar); }
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") { return Some(Self::TarGz); }
        if name.ends_with(".tar.zst") || name.ends_with(".tzst") { return Some(Self::TarZst); }
        if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") { return Some(Self::TarBz2); }
        if name.ends_with(".tar.xz") || name.ends_with(".txz") { return Some(Self::TarXz); }
        None
    }
}

/// List entries inside an archive without extracting to disk.
pub fn list_contents(src: &Path, format: ArchiveFormat) -> anyhow::Result<Vec<ArchiveEntryInfo>> {
    let mut items = Vec::new();
    match format {
        ArchiveFormat::Zip => {
            let file = File::open(src)?;
            let mut archive = zip::ZipArchive::new(BufReader::new(file))?;
            for i in 0..archive.len() {
                let entry = archive.by_index(i)?;
                let name = entry.name().to_string();
                let is_dir = entry.is_dir() || name.ends_with('/');
                items.push(ArchiveEntryInfo { name, size: entry.size(), is_dir });
            }
        }
        ArchiveFormat::Rar => {
            let out = std::process::Command::new("unrar")
                .arg("lb")
                .arg(src)
                .output()
                .or_else(|_| std::process::Command::new("bsdtar").arg("-tf").arg(src).output())?;
            if !out.status.success() {
                anyhow::bail!("Could not list RAR archive (install `unrar` or `libarchive` / `bsdtar`)");
            }
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let name = line.trim().to_string();
                if !name.is_empty() {
                    let is_dir = name.ends_with('/');
                    items.push(ArchiveEntryInfo { name, size: 0, is_dir });
                }
            }
        }
        ArchiveFormat::TarGz => {
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(File::open(src)?)));
            for entry in archive.entries()? {
                let e = entry?;
                items.push(ArchiveEntryInfo {
                    name: e.path()?.display().to_string(),
                    size: e.size(),
                    is_dir: e.header().entry_type().is_dir(),
                });
            }
        }
        ArchiveFormat::TarZst => {
            let mut archive = tar::Archive::new(zstd::stream::read::Decoder::new(BufReader::new(File::open(src)?))?);
            for entry in archive.entries()? {
                let e = entry?;
                items.push(ArchiveEntryInfo {
                    name: e.path()?.display().to_string(),
                    size: e.size(),
                    is_dir: e.header().entry_type().is_dir(),
                });
            }
        }
        ArchiveFormat::TarBz2 => {
            let mut archive = tar::Archive::new(bzip2::read::BzDecoder::new(BufReader::new(File::open(src)?)));
            for entry in archive.entries()? {
                let e = entry?;
                items.push(ArchiveEntryInfo {
                    name: e.path()?.display().to_string(),
                    size: e.size(),
                    is_dir: e.header().entry_type().is_dir(),
                });
            }
        }
        ArchiveFormat::TarXz => {
            let mut archive = tar::Archive::new(xz2::read::XzDecoder::new(BufReader::new(File::open(src)?)));
            for entry in archive.entries()? {
                let e = entry?;
                items.push(ArchiveEntryInfo {
                    name: e.path()?.display().to_string(),
                    size: e.size(),
                    is_dir: e.header().entry_type().is_dir(),
                });
            }
        }
    }
    Ok(items)
}

/// Extract an archive at `src` into `dest_dir`.
/// Sends progress strings to `progress_tx` as extraction proceeds.
pub fn extract(
    src: &Path,
    dest_dir: &Path,
    format: ArchiveFormat,
    progress_tx: Option<Sender<String>>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    let notify = |msg: &str| {
        if let Some(ref tx) = progress_tx {
            let _ = tx.send(msg.to_string());
        }
    };

    match format {
        ArchiveFormat::Zip => {
            const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;
            let file = File::open(src)?;
            let mut archive = zip::ZipArchive::new(BufReader::new(file))?;
            let mut total_extracted: u64 = 0;
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i)?;
                let rel = sanitize_path(entry.name());
                if rel.as_os_str().is_empty() {
                    continue;
                }
                let out_path = crate::utils::paths::safe_join_within(dest_dir, &rel)?;
                notify(&format!("Extracting {}", entry.name()));
                if entry.name().ends_with('/') {
                    std::fs::create_dir_all(&out_path)?;
                } else {
                    if let Some(parent) = out_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    total_extracted = total_extracted.saturating_add(entry.size());
                    if total_extracted > MAX_EXTRACT_BYTES {
                        anyhow::bail!("Archive exceeds maximum extraction size limit (512 MB)");
                    }
                    let mut out = BufWriter::new(File::create(&out_path)?);
                    let copied = io::copy(&mut io::Read::take(&mut entry, MAX_EXTRACT_BYTES + 1), &mut out)?;
                    if copied > MAX_EXTRACT_BYTES {
                        let _ = std::fs::remove_file(&out_path);
                        anyhow::bail!("Decompression bomb detected: entry exceeds 512 MB");
                    }
                }
            }
        }
        ArchiveFormat::Rar => {
            notify("Extracting RAR archive...");
            let status = std::process::Command::new("unrar")
                .arg("x")
                .arg("-o+")
                .arg(src)
                .arg(dest_dir)
                .status()
                .or_else(|_| {
                    std::process::Command::new("7z")
                        .arg("x")
                        .arg("-y")
                        .arg(format!("-o{}", dest_dir.display()))
                        .arg(src)
                        .status()
                })
                .or_else(|_| {
                    std::process::Command::new("bsdtar")
                        .arg("-xf")
                        .arg(src)
                        .arg("-C")
                        .arg(dest_dir)
                        .status()
                })?;
            if !status.success() {
                anyhow::bail!("RAR extraction failed (install `unrar`, `p7zip`, or `bsdtar`)");
            }
        }
        ArchiveFormat::TarGz => {
            let file = File::open(src)?;
            let gz = flate2::read::GzDecoder::new(BufReader::new(file));
            let mut archive = tar::Archive::new(gz);
            for entry in archive.entries()? {
                let mut entry = entry?;
                notify(&format!("Extracting {:?}", entry.path()?));
                entry.unpack_in(dest_dir)?;
            }
        }
        ArchiveFormat::TarZst => {
            let file = File::open(src)?;
            let zst = zstd::stream::read::Decoder::new(BufReader::new(file))?;
            let mut archive = tar::Archive::new(zst);
            for entry in archive.entries()? {
                let mut entry = entry?;
                notify(&format!("Extracting {:?}", entry.path()?));
                entry.unpack_in(dest_dir)?;
            }
        }
        ArchiveFormat::TarBz2 => {
            let file = File::open(src)?;
            let bz = bzip2::read::BzDecoder::new(BufReader::new(file));
            let mut archive = tar::Archive::new(bz);
            for entry in archive.entries()? {
                let mut entry = entry?;
                notify(&format!("Extracting {:?}", entry.path()?));
                entry.unpack_in(dest_dir)?;
            }
        }
        ArchiveFormat::TarXz => {
            let file = File::open(src)?;
            let xz = xz2::read::XzDecoder::new(BufReader::new(file));
            let mut archive = tar::Archive::new(xz);
            for entry in archive.entries()? {
                let mut entry = entry?;
                notify(&format!("Extracting {:?}", entry.path()?));
                entry.unpack_in(dest_dir)?;
            }
        }
    }

    Ok(())
}

/// Compress a list of `sources` into `dest` archive using the given format.
pub fn compress(
    sources: Vec<PathBuf>,
    dest: &Path,
    format: ArchiveFormat,
    progress_tx: Option<Sender<String>>,
) -> anyhow::Result<()> {
    let notify = |msg: &str| {
        if let Some(ref tx) = progress_tx {
            let _ = tx.send(msg.to_string());
        }
    };

    match format {
        ArchiveFormat::Zip => {
            let file = BufWriter::new(File::create(dest)?);
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o755);

            for src in &sources {
                add_to_zip(&mut zip, src, src.parent().unwrap_or(src), &options, &notify)?;
            }
            zip.finish()?;
        }
        ArchiveFormat::Rar => {
            anyhow::bail!("Creating RAR archives is not supported; use ZIP or tar.*");
        }
        _ => {
            // For tar-based formats, build tar stream then compress
            let file = BufWriter::new(File::create(dest)?);
            compress_tar(sources, file, format, &notify)?;
        }
    }

    Ok(())
}

fn compress_tar<W: Write>(
    sources: Vec<PathBuf>,
    writer: W,
    format: ArchiveFormat,
    notify: &impl Fn(&str),
) -> anyhow::Result<()> {
    match format {
        ArchiveFormat::TarGz => {
            let enc = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
            build_tar(sources, enc, notify)
        }
        ArchiveFormat::TarZst => {
            let enc = zstd::stream::write::Encoder::new(writer, 3)?.auto_finish();
            build_tar(sources, enc, notify)
        }
        ArchiveFormat::TarBz2 => {
            let enc = bzip2::write::BzEncoder::new(writer, bzip2::Compression::default());
            build_tar(sources, enc, notify)
        }
        ArchiveFormat::TarXz => {
            let enc = xz2::write::XzEncoder::new(writer, 6);
            build_tar(sources, enc, notify)
        }
        _ => unreachable!(),
    }
}

fn build_tar<W: Write>(
    sources: Vec<PathBuf>,
    writer: W,
    notify: &impl Fn(&str),
) -> anyhow::Result<()> {
    let mut builder = tar::Builder::new(writer);
    for src in &sources {
        notify(&format!("Adding {}", src.display()));
        if src.is_dir() {
            builder.append_dir_all(src.file_name().unwrap_or_default(), src)?;
        } else {
            builder.append_path_with_name(src, src.file_name().unwrap_or_default())?;
        }
    }
    builder.finish()?;
    Ok(())
}

fn add_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    base: &Path,
    options: &zip::write::SimpleFileOptions,
    notify: &impl Fn(&str),
) -> anyhow::Result<()> {
    let name = path.strip_prefix(base).unwrap_or(path);
    if path.is_dir() {
        zip.add_directory(name.to_string_lossy(), *options)?;
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            add_to_zip(zip, &entry.path(), base, options, notify)?;
        }
    } else {
        notify(&format!("Adding {}", name.display()));
        zip.start_file(name.to_string_lossy(), *options)?;
        let mut f = File::open(path)?;
        io::copy(&mut f, zip)?;
    }
    Ok(())
}

/// Sanitize an archive entry name to prevent path traversal attacks.
fn sanitize_path(name: &str) -> PathBuf {
    name.split('/')
        .filter(|c| !c.is_empty() && *c != ".." && *c != ".")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn format_detection_covers_zip_rar_tar() {
        assert_eq!(ArchiveFormat::from_path(Path::new("a.ZIP")), Some(ArchiveFormat::Zip));
        assert_eq!(ArchiveFormat::from_path(Path::new("a.rar")), Some(ArchiveFormat::Rar));
        assert_eq!(ArchiveFormat::from_path(Path::new("a.tar.gz")), Some(ArchiveFormat::TarGz));
        assert_eq!(ArchiveFormat::from_path(Path::new("a.tgz")), Some(ArchiveFormat::TarGz));
        assert_eq!(ArchiveFormat::from_path(Path::new("a.tar.zst")), Some(ArchiveFormat::TarZst));
        assert_eq!(ArchiveFormat::from_path(Path::new("a.png")), None);
    }

    #[test]
    fn zip_compress_list_and_extract_round_trip() {
        let base = std::env::temp_dir().join(format!("vega_arch_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let src_file = base.join("hello.txt");
        fs::write(&src_file, b"vega archive test").unwrap();

        let zip_path = base.join("test.zip");
        compress(vec![src_file.clone()], &zip_path, ArchiveFormat::Zip, None).unwrap();

        let listed = list_contents(&zip_path, ArchiveFormat::Zip).unwrap();
        assert!(listed.iter().any(|e| e.name.ends_with("hello.txt") && e.size == 17));

        let out_dir = base.join("out");
        extract(&zip_path, &out_dir, ArchiveFormat::Zip, None).unwrap();
        assert_eq!(fs::read_to_string(out_dir.join("hello.txt")).unwrap(), "vega archive test");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_or_missing_archive_returns_error() {
        let missing = Path::new("/nonexistent/vega_missing.zip");
        assert!(list_contents(missing, ArchiveFormat::Zip).is_err());
        assert!(extract(missing, Path::new("/tmp"), ArchiveFormat::Zip, None).is_err());

        let corrupt = std::env::temp_dir().join(format!("vega_corrupt_{}.zip", std::process::id()));
        fs::write(&corrupt, b"not a zip file").unwrap();
        assert!(list_contents(&corrupt, ArchiveFormat::Zip).is_err());
        let _ = fs::remove_file(&corrupt);

        assert!(compress(vec![], Path::new("/tmp/x.rar"), ArchiveFormat::Rar, None).is_err());
    }
}
