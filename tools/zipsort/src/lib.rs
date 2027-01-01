//! Count images inside zip files and pack the zips into folders
//! so that no folder holds more than N images in total.
//!
//! Results are written to `out` and per-file warnings to `err`, so the same
//! code serves the command line and the terminal UI.

use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct PackOpts {
    /// Zip files or directories containing zip files
    pub inputs: Vec<PathBuf>,
    /// Destination directory; batch folders are created inside it
    pub out: PathBuf,
    /// Maximum total images allowed per folder
    pub max: usize,
    /// Prefix for generated folder names (batch_001, batch_002, ...)
    pub prefix: String,
    /// Only print the plan, do not copy anything
    pub dry_run: bool,
}

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "heif", "avif", "svg",
];

#[derive(Debug, Clone)]
struct ZipInfo {
    path: PathBuf,
    images: usize,
}

/// Print the number of images inside each zip file.
pub fn run_count(inputs: &[PathBuf], out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    let zips = collect_zips(inputs)?;
    if zips.is_empty() {
        bail!("no .zip files found");
    }
    let infos = scan_all(&zips, err)?;
    writeln!(out, "{:>7}  ZIP", "IMAGES")?;
    for z in &infos {
        writeln!(out, "{:>7}  {}", z.images, z.path.display())?;
    }
    let total: usize = infos.iter().map(|z| z.images).sum();
    writeln!(out, "{:>7}  total ({} zips)", total, infos.len())?;
    Ok(())
}

/// Copy zip files into batch folders, each holding at most `max` images.
/// The originals stay where they are. Returns the copies, one list per batch
/// folder (in a dry run: where they would be).
pub fn run_pack(a: &PackOpts, out: &mut dyn Write) -> Result<Vec<Vec<PathBuf>>> {
    if a.max == 0 {
        bail!("--max must be greater than 0");
    }
    let zips = collect_zips(&a.inputs)?;
    if zips.is_empty() {
        bail!("no .zip files found");
    }
    // A zip that cannot be read ends the run before anything is copied.
    let infos = zips
        .iter()
        .map(|z| Ok(ZipInfo { path: z.clone(), images: count_images(z).with_context(|| format!("cannot read {}", z.display()))? }))
        .collect::<Result<Vec<_>>>()?;
    let bins = pack(&infos, a.max);
    let mut batches = Vec::with_capacity(bins.len());

    for (i, b) in bins.iter().enumerate() {
        let name = format!("{}_{:03}", a.prefix, i + 1);
        let dir = a.out.join(&name);
        let over = if b.total > a.max { "  (!) exceeds max, single zip too large" } else { "" };
        writeln!(out, "{}  [{} images, {} zips]{}", dir.display(), b.total, b.items.len(), over)?;
        for z in &b.items {
            writeln!(out, "    {:>5}  {}", z.images, z.path.display())?;
        }
        if !a.dry_run {
            fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        }
        let mut copies = Vec::with_capacity(b.items.len());
        for z in &b.items {
            let file_name = z.path.file_name().context("zip has no file name")?;
            let dest = dir.join(file_name);
            if !a.dry_run {
                if dest.exists() {
                    bail!("destination already exists: {}", dest.display());
                }
                copy_file(&z.path, &dest)?;
            }
            copies.push(dest);
        }
        batches.push(copies);
    }

    let total: usize = infos.iter().map(|z| z.images).sum();
    writeln!(out)?;
    writeln!(
        out,
        "{} zips, {} images -> {} folders (max {} images each){}",
        infos.len(),
        total,
        bins.len(),
        a.max,
        if a.dry_run { "  [dry run, nothing copied]" } else { "" }
    )?;
    Ok(batches)
}

/// Expand inputs: a directory contributes every *.zip directly inside it,
/// a file is taken as-is.
pub fn collect_zips(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let mut found: Vec<PathBuf> = fs::read_dir(p)
                .with_context(|| format!("read dir {}", p.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| f.is_file() && has_ext(f, "zip"))
                .collect();
            found.sort();
            out.extend(found);
        } else if p.is_file() {
            out.push(p.clone());
        } else {
            bail!("not found: {}", p.display());
        }
    }
    Ok(out)
}

fn scan_all(zips: &[PathBuf], err: &mut dyn Write) -> Result<Vec<ZipInfo>> {
    let mut infos = Vec::with_capacity(zips.len());
    for z in zips {
        match count_images(z) {
            Ok(n) => infos.push(ZipInfo { path: z.clone(), images: n }),
            Err(e) => writeln!(err, "skip {}: {:#}", z.display(), e)?,
        }
    }
    Ok(infos)
}

/// Count image entries by reading only the zip central directory.
fn count_images(path: &Path) -> Result<usize> {
    let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file))
        .with_context(|| format!("not a valid zip: {}", path.display()))?;
    let mut n = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i)?;
        if entry.is_dir() {
            continue;
        }
        if is_image_entry(&entry.name()?) {
            n += 1;
        }
    }
    Ok(n)
}

/// An entry of a zip that counts as an image: by its extension, leaving out
/// the resource forks and metadata macOS adds (`__MACOSX/`, `._*`).
pub fn is_image_entry(name: &str) -> bool {
    let junk = name.starts_with("__MACOSX/") || name.rsplit('/').next().is_some_and(|b| b.starts_with("._"));
    !junk && is_image_name(name)
}

fn is_image_name(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            let ext = ext.to_ascii_lowercase();
            IMAGE_EXTS.contains(&ext.as_str())
        }
        _ => false,
    }
}

fn has_ext(p: &Path, want: &str) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(want))
}

struct Bin {
    total: usize,
    items: Vec<ZipInfo>,
}

/// First-fit decreasing bin packing: largest zips first, each goes into the
/// first folder with room. A zip bigger than `max` gets a folder of its own.
fn pack(infos: &[ZipInfo], max: usize) -> Vec<Bin> {
    let mut sorted: Vec<ZipInfo> = infos.to_vec();
    sorted.sort_by(|a, b| b.images.cmp(&a.images).then_with(|| a.path.cmp(&b.path)));

    let mut bins: Vec<Bin> = Vec::new();
    for z in sorted {
        let slot = bins.iter_mut().find(|b| b.total + z.images <= max);
        match slot {
            Some(b) => {
                b.total += z.images;
                b.items.push(z);
            }
            None => bins.push(Bin { total: z.images, items: vec![z] }),
        }
    }
    bins
}

/// Copy a zip, keeping its modification time. The original is left alone;
/// a copy that fails halfway is removed so no broken zip stays behind.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let res = fs::copy(from, to).and_then(|_| {
        let modified = fs::metadata(from)?.modified()?;
        fs::File::options().write(true).open(to)?.set_modified(modified)
    });
    if res.is_err() {
        let _ = fs::remove_file(to);
    }
    res.with_context(|| format!("copy {} -> {}", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zi(name: &str, images: usize) -> ZipInfo {
        ZipInfo { path: PathBuf::from(name), images }
    }

    #[test]
    fn image_names() {
        assert!(is_image_name("a/b/photo.JPG"));
        assert!(is_image_name("x.webp"));
        assert!(!is_image_name("readme.txt"));
        assert!(!is_image_name(".png"));
        assert!(!is_image_name("noext"));
        assert!(is_image_entry("book/1.png"));
        assert!(!is_image_entry("__MACOSX/book/1.png"));
        assert!(!is_image_entry("book/._1.png"));
    }

    #[test]
    fn copy_keeps_the_original_and_its_timestamp() {
        let dir = std::env::temp_dir().join(format!("zipsort-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("a.zip"), dir.join("b.zip"));
        fs::write(&from, b"zip bytes").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        fs::File::options().write(true).open(&from).unwrap().set_modified(old).unwrap();

        copy_file(&from, &to).unwrap();
        assert_eq!(fs::read(&from).unwrap(), b"zip bytes", "original must stay");
        assert_eq!(fs::read(&to).unwrap(), b"zip bytes");
        assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), old);

        assert!(copy_file(&dir.join("missing.zip"), &dir.join("c.zip")).is_err());
        assert!(!dir.join("c.zip").exists(), "a failed copy leaves nothing behind");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn packs_within_max() {
        let infos = vec![zi("a", 200), zi("b", 150), zi("c", 100), zi("d", 50), zi("e", 350)];
        let bins = pack(&infos, 300);
        for b in &bins {
            if b.items.len() > 1 {
                assert!(b.total <= 300);
            }
        }
        let placed: usize = bins.iter().map(|b| b.items.len()).sum();
        assert_eq!(placed, 5);
        // 350 alone, 200+100, 150+50
        assert_eq!(bins.len(), 3);
    }
}
