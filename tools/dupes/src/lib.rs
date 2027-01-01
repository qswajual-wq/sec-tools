//! Find books that are there twice: zips and folders whose first image shows
//! the same picture. The first image is the one with the lowest page number.
//! Everything is only read.

use anyhow::{bail, Context, Result};
use imgdiff::{Print, Verdict};
use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use zipsplit::natural_cmp;

/// An image larger than this is not read.
const MAX_IMAGE: u64 = 200 << 20;

/// A book and its first image.
struct Book {
    path: PathBuf,
    first: String,
    print: Print,
}

/// Books that belong together.
#[derive(Debug, PartialEq)]
pub struct Group {
    pub paths: Vec<PathBuf>,
    /// The same picture; otherwise a part of it differs.
    pub same: bool,
}

/// Look through `root` and all its subfolders. A book that cannot be read is
/// reported and left out.
pub fn run_dupes(root: &Path, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<Group>> {
    if !root.is_dir() {
        bail!("not a folder: {}", root.display());
    }
    let mut paths = Vec::new();
    collect(root, &mut paths).with_context(|| format!("read dir {}", root.display()))?;
    paths.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    if paths.is_empty() {
        bail!("no zips and no folders with images in {}", root.display());
    }
    writeln!(out, "Checking the first image of {} zips and folders in {}", paths.len(), root.display())?;

    let results = read_all(&paths, out, stop)?;
    let (mut books, mut unread) = (Vec::new(), 0);
    for (path, result) in paths.into_iter().zip(results) {
        match result {
            Ok((first, print)) if print.is_blank() => {
                unread += 1;
                writeln!(out, "Warning: left out, its first image {first} is blank: {}", path.display())?;
            }
            Ok((first, print)) => books.push(Book { path, first, print }),
            Err(e) => {
                unread += 1;
                writeln!(out, "Warning: left out, {e:#}: {}", path.display())?;
            }
        }
    }

    let groups = group(&books);
    for (members, similarity) in &groups {
        match similarity {
            None => writeln!(out, "\nDUPLICATE: {} with the same first image", members.len())?,
            Some(s) => writeln!(out, "\nSIMILAR: the first images are {s:.1}% alike, parts of them differ")?,
        }
        for &i in members {
            writeln!(out, "    {}  ({})", books[i].path.display(), books[i].first)?;
        }
    }
    let same = groups.iter().filter(|(_, s)| s.is_none()).count();
    writeln!(
        out,
        "\n{} checked, {unread} left out: {same} group(s) of duplicates, {} similar pair(s)",
        books.len(),
        groups.len() - same
    )?;
    let paths = |members: Vec<usize>| members.into_iter().map(|i| books[i].path.clone()).collect();
    Ok(groups.into_iter().map(|(members, s)| Group { paths: paths(members), same: s.is_none() }).collect())
}

/// Every zip, and every folder that has images directly inside.
fn collect(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let mut images = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if name.starts_with('.') || name == "__MACOSX" {
            continue;
        }
        // Links to folders are not followed: that could go in circles.
        if entry.file_type()?.is_dir() {
            collect(&path, found).with_context(|| format!("read dir {}", path.display()))?;
        } else if name.to_lowercase().ends_with(".zip") {
            found.push(path);
        } else {
            images |= zipsort::is_image_entry(&name);
        }
    }
    if images {
        found.push(dir.to_path_buf());
    }
    Ok(())
}

type Read1 = Result<(String, Print)>;

/// The first image of every path, several at a time.
fn read_all(paths: &[PathBuf], out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<Read1>> {
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    let next = AtomicUsize::new(0);
    let quit = AtomicBool::new(false);
    let mut results: Vec<Option<Read1>> = paths.iter().map(|_| None).collect();
    std::thread::scope(|scope| -> Result<()> {
        let (tx, rx) = mpsc::channel();
        for _ in 0..workers {
            let (tx, next, quit) = (tx.clone(), &next, &quit);
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) && !quit.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(i) else { break };
                    if tx.send((i, first_image(path))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (done, (i, result)) in rx.into_iter().enumerate() {
            results[i] = Some(result);
            // Ends in \r: the next line takes its place.
            if let Err(e) = write!(out, "    {}/{}\r", done + 1, paths.len()) {
                quit.store(true, Ordering::Relaxed);
                return Err(e.into());
            }
        }
        Ok(())
    })?;
    results.into_iter().collect::<Option<Vec<_>>>().context("stopped")
}

/// Name and print of the image with the lowest page number.
fn first_image(path: &Path) -> Read1 {
    let (name, bytes) = if path.is_dir() { first_in_folder(path)? } else { first_in_zip(path)? };
    let print = Print::of(&bytes).with_context(|| format!("cannot read its first image {name}"))?;
    Ok((name, print))
}

/// Lowest page number first; images without a number come last.
fn first_of<T>(images: Vec<(String, T)>) -> Result<(String, T)> {
    let page = |name: &str| rezip::page_number(name).unwrap_or(u64::MAX);
    let first = images.into_iter().min_by(|(a, _), (b, _)| page(a).cmp(&page(b)).then_with(|| natural_cmp(a, b)));
    first.context("it has no images")
}

fn first_in_folder(dir: &Path) -> Result<(String, Vec<u8>)> {
    let mut images = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if zipsort::is_image_entry(&name) && entry.path().is_file() {
            images.push((name, entry.path()));
        }
    }
    let (name, path) = first_of(images)?;
    let bytes = read_image(fs::File::open(&path).with_context(|| format!("cannot open {name}"))?)?;
    Ok((name, bytes))
}

fn first_in_zip(path: &Path) -> Result<(String, Vec<u8>)> {
    let file = fs::File::open(path).context("cannot open it")?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file)).context("not a valid zip")?;
    let mut images = Vec::new();
    // From the list at the end of the zip: going to every entry is slow.
    for (index, name) in archive.file_names().enumerate() {
        // Some Windows programs write `\` between folders.
        let name = name?.replace('\\', "/");
        if zipsort::is_image_entry(&name) {
            images.push((name, index));
        }
    }
    let (name, index) = first_of(images)?;
    let bytes = read_image(archive.by_index(index).with_context(|| format!("cannot unpack {name}"))?)?;
    Ok((name, bytes))
}

fn read_image(from: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(MAX_IMAGE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE {
        bail!("its first image is too large");
    }
    Ok(bytes)
}

/// Groups of books (by position) with the same picture, then pairs that are
/// almost the same, with how much they are alike. A group stands in a pair
/// with its first book.
fn group(books: &[Book]) -> Vec<(Vec<usize>, Option<f64>)> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut similar = Vec::new();
    for (i, book) in books.iter().enumerate() {
        let found: Vec<_> = groups.iter().map(|g| books[g[0]].print.compare(&book.print)).collect();
        if let Some(g) = found.iter().position(|c| !matches!(c.verdict, Verdict::Almost | Verdict::Different)) {
            groups[g].push(i);
            continue;
        }
        let almost = found.iter().enumerate().filter(|(_, c)| c.verdict == Verdict::Almost);
        similar.extend(almost.map(|(g, c)| (vec![groups[g][0], i], Some(c.similarity))));
        groups.push(vec![i]);
    }
    similar.sort_by(|(_, a), (_, b)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    groups.into_iter().filter(|g| g.len() > 1).map(|g| (g, None)).chain(similar).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    /// A small gray bitmap of blocks that depend on `seed`; `edit` changes a corner.
    fn bmp(seed: u32, edit: bool) -> Vec<u8> {
        let (w, h) = (128u32, 128u32);
        let mut pixels = Vec::new();
        for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
            let block = (x / 16 + y / 16 * 8 + seed * 64).wrapping_mul(2_654_435_761);
            let shade = if edit && x < 20 && y < 20 { ((x / 4 + y / 4) % 2 * 255) as u8 } else { (block >> 24) as u8 };
            pixels.extend([shade; 3]);
        }
        let mut out = b"BM".to_vec();
        for n in [54 + pixels.len() as u32, 0, 54, 40, w, h, 1 | 24 << 16, 0, pixels.len() as u32, 0, 0, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        out.extend(pixels);
        out
    }

    fn make_zip(path: &Path, images: &[(&str, Vec<u8>)]) {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in images {
            w.start_file(*name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            w.write_all(bytes).unwrap();
        }
        fs::write(path, w.finish().unwrap().into_inner()).unwrap();
    }

    #[test]
    fn finds_zips_and_folders_that_begin_with_the_same_picture() {
        let root = std::env::temp_dir().join(format!("dupes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["P_1/folder", "P_2"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        // Page 1 decides, wherever it is in the zip; 10 and "cover" are not first.
        make_zip(&root.join("P_1/a.zip"), &[("a/10.bmp", bmp(7, false)), ("a/001.bmp", bmp(1, false)), ("a/cover.bmp", bmp(8, false))]);
        make_zip(&root.join("P_2/b.zip"), &[("1.bmp", bmp(1, false)), ("2.bmp", bmp(9, false))]);
        make_zip(&root.join("P_2/edited.zip"), &[("1.bmp", bmp(1, true))]);
        make_zip(&root.join("P_2/other.zip"), &[("1.bmp", bmp(2, false)), ("2.bmp", bmp(1, false))]);
        fs::write(root.join("P_1/folder/1.bmp"), bmp(1, false)).unwrap();
        fs::write(root.join("P_1/folder/2.bmp"), bmp(3, false)).unwrap();
        fs::write(root.join("P_2/broken.zip"), "no zip").unwrap();

        let mut log = Vec::new();
        let groups = run_dupes(&root, &mut log, &AtomicBool::new(false)).unwrap();
        let log = String::from_utf8(log).unwrap();
        let at = |names: &[&str]| names.iter().map(|n| root.join(n)).collect::<Vec<_>>();
        assert_eq!(groups.len(), 2, "{log}");
        assert_eq!(groups[0], Group { paths: at(&["P_1/a.zip", "P_1/folder", "P_2/b.zip"]), same: true });
        assert_eq!(groups[1], Group { paths: at(&["P_1/a.zip", "P_2/edited.zip"]), same: false });
        assert!(log.contains("DUPLICATE: 3 with the same first image") && log.contains("a.zip  (a/001.bmp)"), "{log}");
        assert!(log.contains("Warning: left out, not a valid zip") && log.contains("5 checked, 1 left out"), "{log}");

        assert!(run_dupes(&root, &mut Vec::new(), &AtomicBool::new(true)).unwrap_err().to_string().contains("stopped"));
        assert!(run_dupes(&root.join("none"), &mut Vec::new(), &AtomicBool::new(false)).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
