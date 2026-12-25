//! Split zip files of images into smaller zips of at most N images each, in
//! page order. `book.zip` with images `1.png` .. `1000.png` and 300 per zip
//! gives `book_1.zip` (1.png .. 300.png), `book_2.zip`, `book_3.zip` and
//! `book_4.zip` (901.png .. 1000.png). Each part keeps its images in a folder
//! named like the original zip: `book_1.zip` holds `book/1.png`, ...
//!
//! Images are copied into the parts exactly as they are stored in the
//! original (no unpacking, no recompression): fast, and byte for byte the
//! same. Entries that are not images are left out.

use anyhow::{bail, Context, Result};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

pub const DEFAULT_PER_ZIP: usize = 300;

pub struct SplitOpts {
    /// Zip files, or folders whose zip files are all split.
    pub inputs: Vec<PathBuf>,
    /// Where the parts are written.
    pub out: PathBuf,
    /// Most images in one part.
    pub per_zip: usize,
    /// Only print the plan, write nothing.
    pub dry_run: bool,
}

/// One image of the original zip.
struct Image {
    /// Its position in the original zip.
    index: usize,
    /// Its full name in the original zip.
    name: String,
    /// Its file name, used inside the parts.
    base: String,
}

/// Split every zip of `opts.inputs`. Returns the parts written (in a dry
/// run: the parts that would be written).
pub fn run_split(opts: &SplitOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<PathBuf>> {
    if opts.per_zip == 0 {
        bail!("images per zip must be greater than 0");
    }
    let zips = zipsort::collect_zips(&opts.inputs)?;
    if zips.is_empty() {
        bail!("no .zip files found");
    }
    let mut parts = Vec::new();
    for zip in &zips {
        if stop.load(AtomicOrdering::Relaxed) {
            bail!("stopped");
        }
        parts.extend(split_one(zip, opts, out, stop).with_context(|| format!("split {}", zip.display()))?);
    }
    writeln!(
        out,
        "\n{} zip(s) -> {} part(s) of at most {} images in {}{}",
        zips.len(),
        parts.len(),
        opts.per_zip,
        opts.out.display(),
        if opts.dry_run { "  [dry run, nothing written]" } else { "" }
    )?;
    Ok(parts)
}

fn split_one(zip: &Path, opts: &SplitOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<PathBuf>> {
    let file = fs::File::open(zip).with_context(|| format!("open {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).context("not a valid zip")?;
    let (images, others) = list_images(&mut archive)?;
    writeln!(out, "{}  [{} images{}]", zip.display(), images.len(), skipped(others))?;
    if images.is_empty() {
        writeln!(out, "    no images: nothing to split")?;
        return Ok(Vec::new());
    }

    // The folder inside each part, and the start of each part's name.
    let stem = zip.file_stem().context("zip has no file name")?.to_string_lossy().into_owned();
    let chunks: Vec<&[Image]> = images.chunks(opts.per_zip).collect();
    let dests: Vec<PathBuf> = (1..=chunks.len()).map(|i| opts.out.join(format!("{stem}_{i}.zip"))).collect();
    for (dest, chunk) in dests.iter().zip(&chunks) {
        let (first, last) = (&chunk[0].base, &chunk[chunk.len() - 1].base);
        writeln!(out, "    {}  {} images: {first} .. {last}", dest.display(), chunk.len())?;
    }
    if opts.dry_run {
        return Ok(dests);
    }

    // Checked before anything is written: no part replaces an existing file.
    if let Some(taken) = dests.iter().find(|d| d.exists()) {
        bail!("{} already exists; move it away or pick another output folder", taken.display());
    }
    fs::create_dir_all(&opts.out).with_context(|| format!("create {}", opts.out.display()))?;
    for (dest, chunk) in dests.iter().zip(&chunks) {
        if stop.load(AtomicOrdering::Relaxed) {
            bail!("stopped; the parts written so far are kept");
        }
        write_part(&mut archive, chunk, &stem, dest)?;
    }
    writeln!(out, "    done")?;
    Ok(dests)
}

/// The images of the zip in page order, and how many other entries it has.
fn list_images<R: io::Read + io::Seek>(archive: &mut zip::ZipArchive<R>) -> Result<(Vec<Image>, usize)> {
    let (mut images, mut others) = (Vec::new(), 0);
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.into_owned();
        if !zipsort::is_image_entry(&name) {
            others += 1;
            continue;
        }
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
        images.push(Image { index, name, base });
    }
    images.sort_by(|a, b| natural_cmp(&a.name, &b.name));

    // All images of a part sit in one folder, so two of the same name would clash.
    let mut seen: HashMap<&str, &str> = HashMap::new();
    for image in &images {
        if let Some(other) = seen.insert(&image.base, &image.name) {
            bail!("two images are both named {}: {} and {}", image.base, other, image.name);
        }
    }
    Ok((images, others))
}

fn skipped(others: usize) -> String {
    match others {
        0 => String::new(),
        n => format!(", {n} other file(s) left out"),
    }
}

/// Write one part next to `dest`, then move it into place, so that a part
/// that fails halfway never looks finished.
fn write_part<R: io::Read + io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    images: &[Image],
    folder: &str,
    dest: &Path,
) -> Result<()> {
    let temp = dest.with_extension("zip.part");
    let res = (|| -> Result<()> {
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .with_context(|| format!("create {}", temp.display()))?;
        let mut writer = zip::ZipWriter::new(file);
        for image in images {
            let entry = archive.by_index_raw(image.index)?;
            writer
                .raw_copy_file_rename(entry, format!("{folder}/{}", image.base))
                .with_context(|| format!("copy {}", image.name))?;
        }
        writer.finish().context("finish the zip")?;
        fs::rename(&temp, dest).with_context(|| format!("move into place: {}", dest.display()))
    })();
    if res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    res
}

/// Compare names the way people count pages: runs of digits by their value
/// (`2.png` before `10.png`), the rest letter by letter, ignoring case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            // Same pages: fall back to the exact text, so the order is stable.
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (n, m) = (digits(&mut x), digits(&mut y));
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let ord = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn digits(it: &mut Peekable<Chars>) -> String {
    let mut run = String::new();
    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
        run.push(c);
        it.next();
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::write::SimpleFileOptions;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zipsplit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A zip holding `names`, each with its own name as content.
    fn make_zip(path: &Path, names: &[&str]) {
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for name in names {
            w.start_file(*name, opts).unwrap();
            w.write_all(name.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    /// Names and contents of the entries of a zip, in order.
    fn read_zip(path: &Path) -> Vec<(String, String)> {
        let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|i| {
                let mut entry = archive.by_index(i).unwrap();
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                (entry.name().unwrap().into_owned(), text)
            })
            .collect()
    }

    fn opts(input: &Path, out: &Path, per_zip: usize) -> SplitOpts {
        SplitOpts { inputs: vec![input.to_path_buf()], out: out.to_path_buf(), per_zip, dry_run: false }
    }

    #[test]
    fn counts_pages_like_people_do() {
        let mut names = vec!["10.png", "2.png", "1.png", "page_010.jpg", "page_9.jpg", "B.png", "a.png", "01.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["01.png", "1.png", "2.png", "10.png", "a.png", "B.png", "page_9.jpg", "page_010.jpg"]);
    }

    #[test]
    fn splits_in_page_order_into_a_folder_named_like_the_zip() {
        let dir = temp("split");
        let book = dir.join("book.zip");
        // Stored out of order, with things that are not pages.
        let mut names: Vec<String> = (1..=10).rev().map(|i| format!("{i}.png")).collect();
        names.extend(["readme.txt".to_string(), "__MACOSX/._1.png".to_string()]);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        make_zip(&book, &names);

        let mut log = Vec::new();
        let parts = run_split(&opts(&book, &dir.join("out"), 3), &mut log, &NEVER).unwrap();
        let log = String::from_utf8(log).unwrap();
        let want: Vec<PathBuf> = (1..=4).map(|i| dir.join(format!("out/book_{i}.zip"))).collect();
        assert_eq!(parts, want);
        assert!(log.contains("10 images, 2 other file(s) left out"), "{log}");
        assert!(log.contains("book_4.zip  1 images: 10.png .. 10.png"), "{log}");

        let page = |i: usize| (format!("book/{i}.png"), format!("{i}.png"));
        assert_eq!(read_zip(&want[0]), [page(1), page(2), page(3)]);
        assert_eq!(read_zip(&want[2]), [page(7), page(8), page(9)]);
        assert_eq!(read_zip(&want[3]), [page(10)]);
        assert!(book.exists(), "the original stays");
        assert!(!dir.join("out/book_1.zip.part").exists());

        // A second run refuses to replace the parts, before writing anything.
        let err = run_split(&opts(&book, &dir.join("out"), 5), &mut Vec::new(), &NEVER).unwrap_err();
        assert!(format!("{err:#}").contains("already exists"), "{err:#}");
        assert_eq!(read_zip(&want[0]).len(), 3, "the old part is untouched");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dry_run_writes_nothing_and_a_small_zip_gives_one_part() {
        let dir = temp("dry");
        let zip = dir.join("short.zip");
        make_zip(&zip, &["ch1/002.jpg", "ch1/001.jpg"]);
        let mut o = opts(&dir, &dir.join("out"), 300);
        o.dry_run = true;
        let parts = run_split(&o, &mut Vec::new(), &NEVER).unwrap();
        assert_eq!(parts, [dir.join("out/short_1.zip")]);
        assert!(!dir.join("out").exists());

        o.dry_run = false;
        run_split(&o, &mut Vec::new(), &NEVER).unwrap();
        let entries = read_zip(&dir.join("out/short_1.zip"));
        assert_eq!(entries[0].0, "short/001.jpg", "the image keeps its name, in the new folder");
        assert_eq!(entries[1], ("short/002.jpg".to_string(), "ch1/002.jpg".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_images_of_the_same_name_are_refused() {
        let dir = temp("dup");
        let zip = dir.join("two.zip");
        make_zip(&zip, &["a/1.png", "b/1.png"]);
        let err = run_split(&opts(&zip, &dir.join("out"), 10), &mut Vec::new(), &NEVER).unwrap_err();
        assert!(format!("{err:#}").contains("two images are both named 1.png"), "{err:#}");
        assert!(!dir.join("out").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_per_zip_is_refused() {
        let dir = temp("zero");
        let err = run_split(&opts(&dir, &dir, 0), &mut Vec::new(), &NEVER).unwrap_err();
        assert!(err.to_string().contains("greater than 0"));
        let _ = fs::remove_dir_all(&dir);
    }
}
