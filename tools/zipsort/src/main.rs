use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Count images inside zip files and pack the zips into folders
/// so that no folder holds more than N images in total.
#[derive(Parser)]
#[command(name = "zipsort", version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the number of images inside each zip file
    Count(CountArgs),
    /// Move zip files into batch folders, each holding at most --max images
    Pack(PackArgs),
}

#[derive(Args)]
struct CountArgs {
    /// Zip files or directories containing zip files
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
}

#[derive(Args)]
struct PackArgs {
    /// Zip files or directories containing zip files
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
    /// Destination directory; batch folders are created inside it
    #[arg(short, long)]
    out: PathBuf,
    /// Maximum total images allowed per folder
    #[arg(short, long, default_value_t = 300)]
    max: usize,
    /// Prefix for generated folder names (batch_001, batch_002, ...)
    #[arg(long, default_value = "batch")]
    prefix: String,
    /// Only print the plan, do not move anything
    #[arg(long)]
    dry_run: bool,
}

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "heif", "avif", "svg",
];

#[derive(Debug, Clone)]
struct ZipInfo {
    path: PathBuf,
    images: usize,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Count(a) => cmd_count(a),
        Cmd::Pack(a) => cmd_pack(a),
    }
}

fn cmd_count(a: CountArgs) -> Result<()> {
    let zips = collect_zips(&a.inputs)?;
    if zips.is_empty() {
        bail!("no .zip files found");
    }
    let infos = scan_all(&zips);
    print_table(&infos);
    Ok(())
}

fn cmd_pack(a: PackArgs) -> Result<()> {
    if a.max == 0 {
        bail!("--max must be greater than 0");
    }
    let zips = collect_zips(&a.inputs)?;
    if zips.is_empty() {
        bail!("no .zip files found");
    }
    let infos = scan_all(&zips);
    let bins = pack(&infos, a.max);

    for (i, b) in bins.iter().enumerate() {
        let name = format!("{}_{:03}", a.prefix, i + 1);
        let dir = a.out.join(&name);
        let over = if b.total > a.max { "  (!) exceeds max, single zip too large" } else { "" };
        println!("{}  [{} images, {} zips]{}", dir.display(), b.total, b.items.len(), over);
        for z in &b.items {
            println!("    {:>5}  {}", z.images, z.path.display());
        }
        if !a.dry_run {
            fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
            for z in &b.items {
                let file_name = z.path.file_name().context("zip has no file name")?;
                let dest = dir.join(file_name);
                if dest.exists() {
                    bail!("destination already exists: {}", dest.display());
                }
                move_file(&z.path, &dest)?;
            }
        }
    }

    let total: usize = infos.iter().map(|z| z.images).sum();
    println!();
    println!(
        "{} zips, {} images -> {} folders (max {} images each){}",
        infos.len(),
        total,
        bins.len(),
        a.max,
        if a.dry_run { "  [dry run, nothing moved]" } else { "" }
    );
    Ok(())
}

/// Expand inputs: a directory contributes every *.zip directly inside it,
/// a file is taken as-is.
fn collect_zips(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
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

fn scan_all(zips: &[PathBuf]) -> Vec<ZipInfo> {
    let mut infos = Vec::with_capacity(zips.len());
    for z in zips {
        match count_images(z) {
            Ok(n) => infos.push(ZipInfo { path: z.clone(), images: n }),
            Err(e) => eprintln!("skip {}: {:#}", z.display(), e),
        }
    }
    infos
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
        let name = entry.name()?;
        let name: &str = &name;
        // Skip macOS resource forks and metadata.
        if name.starts_with("__MACOSX/") || name.rsplit('/').next().is_some_and(|b| b.starts_with("._")) {
            continue;
        }
        if is_image_name(name) {
            n += 1;
        }
    }
    Ok(n)
}

fn print_table(infos: &[ZipInfo]) {
    println!("{:>7}  ZIP", "IMAGES");
    for z in infos {
        println!("{:>7}  {}", z.images, z.path.display());
    }
    let total: usize = infos.iter().map(|z| z.images).sum();
    println!("{:>7}  total ({} zips)", total, infos.len());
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

/// Rename, falling back to copy + delete when crossing filesystems.
fn move_file(from: &Path, to: &Path) -> Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) /* EXDEV */ => {
            fs::copy(from, to).with_context(|| format!("copy {} -> {}", from.display(), to.display()))?;
            fs::remove_file(from).with_context(|| format!("remove {}", from.display()))?;
            Ok(())
        }
        Err(e) => Err(e).with_context(|| format!("move {} -> {}", from.display(), to.display())),
    }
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
