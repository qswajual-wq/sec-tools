//! Turn every zip and every folder of images into a zip of one shape:
//! `name.zip` holding `name/<images>`, where `name` is the name of the
//! original zip or folder. Whatever folders the images were in before, they
//! end up directly inside `name/`, named by their page number: `1.png`, `2.png`.
//!
//! The originals are only read. Images keep their content byte for byte:
//! those of a zip are copied as they are stored, those of a folder are stored
//! without compression (image files are already compressed).

use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use zip::write::SimpleFileOptions;
use zipsplit::natural_cmp;

pub struct RezipOpts {
    /// Zip files, or folders whose zips and subfolders are all converted. A
    /// folder that holds only images is converted itself.
    pub inputs: Vec<PathBuf>,
    /// Where the new zips are written.
    pub out: PathBuf,
    /// Only print the plan, write nothing.
    pub dry_run: bool,
}

/// One zip or folder to convert.
#[derive(Debug, PartialEq)]
enum Item {
    Zip(PathBuf),
    Folder(PathBuf),
}

impl Item {
    fn path(&self) -> &Path {
        match self {
            Item::Zip(p) | Item::Folder(p) => p,
        }
    }

    /// The name of the new zip and of the folder inside it.
    fn name(&self) -> Result<String> {
        let name = match self {
            Item::Zip(p) => p.file_stem().map(|n| n.to_owned()),
            // A folder name is used whole: "Vol 1.5" has no extension. "." and
            // ".." have no name of their own until they are resolved.
            Item::Folder(p) => match p.file_name() {
                Some(n) => Some(n.to_owned()),
                None => fs::canonicalize(p)?.file_name().map(|n| n.to_owned()),
            },
        };
        Ok(name.context("it has no name")?.to_string_lossy().into_owned())
    }
}

/// Where the content of an image comes from.
enum Source {
    /// Position in the original zip.
    Entry(usize),
    File(PathBuf),
}

struct Image {
    source: Source,
    /// Path inside the original zip or folder, with `/` between its parts.
    path: String,
}

/// What is different when the zips are made for `pack`.
#[derive(Default)]
struct Rules<'a> {
    /// Most images in one zip; more are split over `name_1.zip`, `name_2.zip`, ...
    max: Option<usize>,
    /// The first item that fails ends the run.
    strict: bool,
    /// A folder that is no book, besides the output folder.
    not: Option<&'a Path>,
}

/// A zip that was written, and how many images it holds.
pub type Made = (PathBuf, usize);

/// What happened to one item.
enum Done {
    Written(Vec<Made>),
    /// Why it was left alone.
    Skipped(String),
}

/// Convert everything in `opts.inputs`. An item that cannot be converted does
/// not hold up the others; the run then ends with an error. Returns the zips
/// written (in a dry run: the zips that would be written).
pub fn run_rezip(opts: &RezipOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<PathBuf>> {
    Ok(rezip_all(opts, &Rules::default(), out, stop)?.into_iter().map(|(path, _)| path).collect())
}

/// Like `run_rezip`, but an item with more than `max` images becomes several
/// zips in page order, like `split` makes them: `book_1.zip`, `book_2.zip`,
/// ..., each holding `book/<images>`. The first item that fails ends the run.
/// The folder `not` is left out when it is inside an input folder.
pub fn run_rezip_split(opts: &RezipOpts, max: usize, not: &Path, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<Made>> {
    if max == 0 {
        bail!("images per zip must be greater than 0");
    }
    rezip_all(opts, &Rules { max: Some(max), strict: true, not: Some(not) }, out, stop)
}

fn rezip_all(opts: &RezipOpts, rules: &Rules, out: &mut dyn Write, stop: &AtomicBool) -> Result<Vec<Made>> {
    let items = collect_items(opts, rules.not, out)?;
    if items.is_empty() {
        bail!("no .zip files and no folders found");
    }
    let (mut written, mut skipped, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    let mut taken = HashSet::new();
    for item in &items {
        if stop.load(Ordering::Relaxed) {
            bail!("stopped; the zips written so far are kept");
        }
        match convert(item, opts, rules.max, &mut taken, out, stop) {
            Ok(Done::Written(made)) => written.extend(made),
            Ok(Done::Skipped(why)) => {
                writeln!(out, "    skipped: {why}")?;
                skipped.push((item.path(), why));
            }
            Err(e) if stop.load(Ordering::Relaxed) => return Err(e),
            Err(e) if rules.strict => return Err(e.context(item.path().display().to_string())),
            Err(e) => {
                let why = format!("{e:#}");
                writeln!(out, "    FAILED: {why}")?;
                failed.push((item.path(), why));
            }
        }
    }
    writeln!(
        out,
        "\n{} item(s) -> {} zip(s) in {}, {} skipped, {} failed{}",
        items.len(),
        written.len(),
        opts.out.display(),
        skipped.len(),
        failed.len(),
        if opts.dry_run { "  [dry run, nothing written]" } else { "" }
    )?;
    // Again at the end: in a long run the lines above have scrolled away.
    for (title, list) in [("Skipped", &skipped), ("FAILED", &failed)] {
        if !list.is_empty() {
            writeln!(out, "\n{title} ({}):", list.len())?;
        }
        for (path, why) in list {
            writeln!(out, "  {}\n      {why}", path.display())?;
        }
    }
    if !failed.is_empty() {
        bail!("{} item(s) could not be converted, see the FAILED list above", failed.len());
    }
    Ok(written)
}

/// The zips and folders to convert, in the order people would list them.
fn collect_items(opts: &RezipOpts, not: Option<&Path>, out: &mut dyn Write) -> Result<Vec<Item>> {
    // The output folder often sits inside the input folder; it is not a book.
    let no_books: Vec<PathBuf> = [Some(opts.out.as_path()), not].into_iter().flatten().filter_map(|d| fs::canonicalize(d).ok()).collect();
    let mut items = Vec::new();
    for input in &opts.inputs {
        if input.is_file() {
            items.push(Item::Zip(input.clone()));
            continue;
        }
        if !input.is_dir() {
            bail!("not found: {}", input.display());
        }
        let mut found: Vec<Item> =
            zipsort::collect_zips(std::slice::from_ref(input))?.into_iter().map(Item::Zip).collect();
        let mut loose = 0;
        for entry in fs::read_dir(input).with_context(|| format!("read dir {}", input.display()))? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if !path.is_dir() {
                loose += usize::from(zipsort::is_image_entry(&name));
            } else if !name.starts_with('.')
                && name != "__MACOSX"
                && !fs::canonicalize(&path).is_ok_and(|p| no_books.contains(&p))
            {
                found.push(Item::Folder(path));
            }
        }
        if found.is_empty() && loose > 0 {
            found.push(Item::Folder(input.clone()));
        } else if loose > 0 {
            writeln!(out, "{}: {loose} image(s) outside any zip or folder left out\n", input.display())?;
        }
        found.sort_by(|a, b| natural_cmp(&a.path().to_string_lossy(), &b.path().to_string_lossy()));
        items.extend(found);
    }
    Ok(items)
}

fn convert(
    item: &Item,
    opts: &RezipOpts,
    max: Option<usize>,
    taken: &mut HashSet<PathBuf>,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<Done> {
    let kind = if matches!(item, Item::Zip(_)) { "zip" } else { "folder" };
    writeln!(out, "{}  [{kind}]", item.path().display())?;
    let name = item.name()?;
    let mut archive = match item {
        Item::Zip(p) => {
            let file = fs::File::open(p).context("open")?;
            Some(zip::ZipArchive::new(io::BufReader::new(file)).context("not a valid zip")?)
        }
        Item::Folder(_) => None,
    };
    let (mut images, mut others) = (Vec::new(), 0);
    match (&mut archive, item) {
        (Some(archive), _) => list_zip(archive, &mut images, &mut others)?,
        (None, item) => list_folder(item.path(), "", &mut images, &mut others)?,
    }
    let left_out = if others > 0 { format!(", {others} other file(s) left out") } else { String::new() };
    if images.is_empty() {
        return Ok(Done::Skipped(format!("no images{left_out}")));
    }
    images.sort_by(|a, b| natural_cmp(&a.path, &b.path));
    let (images, names) = by_page(images)?;
    let unnumbered = images.iter().filter(|i| page_number(&i.path).is_none()).count();

    let total = images.len();
    let size = max.unwrap_or(total);
    let parts: Vec<(PathBuf, &[Image], &[String])> = images
        .chunks(size)
        .zip(names.chunks(size))
        .enumerate()
        .map(|(i, (images, names))| {
            let file = if size >= total { format!("{name}.zip") } else { format!("{name}_{}.zip", i + 1) };
            (opts.out.join(file), images, names)
        })
        .collect();
    for (dest, ..) in &parts {
        if !taken.insert(dest.clone()) {
            let stem = dest.file_stem().unwrap_or_default().to_string_lossy();
            bail!("another zip or folder is also named {stem}; rename one of them and run again");
        }
        if dest.exists() {
            return Ok(Done::Skipped(format!("{} already exists", dest.display())));
        }
    }
    if parts.len() > 1 {
        writeln!(out, "    {total} images, more than {size}: split into {} zips", parts.len())?;
    }
    for (i, (dest, images, names)) in parts.iter().enumerate() {
        writeln!(
            out,
            "    -> {}  {} images: {name}/{} .. {name}/{}{}",
            dest.display(),
            images.len(),
            names[0],
            names[names.len() - 1],
            if i == 0 { left_out.as_str() } else { "" }
        )?;
    }
    if unnumbered > 0 {
        writeln!(out, "    warning: {unnumbered} image(s) without a page number keep their names and come last")?;
    }
    if !opts.dry_run {
        fs::create_dir_all(&opts.out).with_context(|| format!("create {}", opts.out.display()))?;
        for (dest, images, names) in &parts {
            write_zip(archive.as_mut(), images, names, &name, dest, stop)?;
        }
    }
    Ok(Done::Written(parts.into_iter().map(|(dest, images, _)| (dest, images.len())).collect()))
}

fn list_zip<R: io::Read + io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    images: &mut Vec<Image>,
    others: &mut usize,
) -> Result<()> {
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if entry.is_dir() {
            continue;
        }
        // Some Windows programs write `\` between folders.
        let path = entry.name()?.replace('\\', "/");
        if zipsort::is_image_entry(&path) {
            images.push(Image { source: Source::Entry(index), path });
        } else {
            *others += 1;
        }
    }
    Ok(())
}

/// The images in `dir` and its subfolders. `prefix` is the path of `dir`
/// inside the folder being converted: empty, or ending in `/`.
fn list_folder(dir: &Path, prefix: &str, images: &mut Vec<Image>, others: &mut usize) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("read dir {}", dir.display()))? {
        let entry = entry?;
        let file = entry.path();
        let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            list_folder(&file, &format!("{path}/"), images, others)?;
        } else if file.is_file() && zipsort::is_image_entry(&path) {
            images.push(Image { source: Source::File(file), path });
        } else {
            // Links to folders end up here: following them could go in circles.
            *others += 1;
        }
    }
    Ok(())
}

/// The images in the order of their page numbers, and their new file names:
/// the page number without leading zeros, and the extension (`001.png` and
/// `001_02.png` both become `1.png`). Images without a number keep their
/// names and come last. Two images that would get the same name are an error:
/// which one is the page cannot be told.
fn by_page(mut images: Vec<Image>) -> Result<(Vec<Image>, Vec<String>)> {
    images.sort_by_key(|i| page_number(&i.path).unwrap_or(u64::MAX));
    let mut names = Vec::with_capacity(images.len());
    let mut seen: HashMap<String, &str> = HashMap::new();
    for image in &images {
        let (stem, ext) = stem_and_ext(&image.path);
        let stem = page_number(&image.path).map_or(stem.to_string(), |page| page.to_string());
        // Without the extension: 1.jpg and 1.png are the same page too.
        if let Some(other) = seen.insert(stem.to_lowercase(), &image.path) {
            bail!("duplicate page {stem}: {other} and {} would get the same name", image.path);
        }
        names.push(ext.map_or(stem.clone(), |ext| format!("{stem}.{ext}")));
    }
    Ok((images, names))
}

/// The number in a file name: the one before the first `_` or `-` if there
/// is one (`001_02`: 1), else the first one after it (`page_003`: 3).
pub fn page_number(path: &str) -> Option<u64> {
    let (stem, _) = stem_and_ext(path);
    let (head, rest) = stem.split_once(['_', '-']).unwrap_or((stem, ""));
    let first = |text: &str| text.split(|c: char| !c.is_ascii_digit()).find(|run| !run.is_empty()).map(str::to_string);
    first(head).or_else(|| first(rest))?.parse().ok()
}

/// The parts of the file name at the end of `path`.
fn stem_and_ext(path: &str) -> (&str, Option<&str>) {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.rsplit_once('.').map_or((base, None), |(stem, ext)| (stem, Some(ext)))
}

/// Write the zip next to `dest`, then move it into place, so that one that
/// fails halfway never looks finished.
fn write_zip<R: io::Read + io::Seek>(
    mut archive: Option<&mut zip::ZipArchive<R>>,
    images: &[Image],
    names: &[String],
    folder: &str,
    dest: &Path,
    stop: &AtomicBool,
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
        for (image, name) in images.iter().zip(names) {
            if stop.load(Ordering::Relaxed) {
                bail!("stopped; the zips written so far are kept");
            }
            let target = format!("{folder}/{name}");
            let copied = match (&image.source, &mut archive) {
                (Source::Entry(index), Some(archive)) => {
                    let entry = archive.by_index_raw(*index)?;
                    writer.raw_copy_file_rename(entry, target).map_err(anyhow::Error::from)
                }
                (Source::Entry(_), None) => unreachable!("entries come from an open zip"),
                (Source::File(path), _) => store_file(&mut writer, path, target),
            };
            copied.with_context(|| format!("copy {}", image.path))?;
        }
        writer.finish().context("finish the zip")?;
        fs::rename(&temp, dest).with_context(|| format!("move into place: {}", dest.display()))
    })();
    if res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    res
}

fn store_file<W: Write + io::Seek>(writer: &mut zip::ZipWriter<W>, path: &Path, target: String) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let opts = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(file.metadata()?.len() >= u64::from(u32::MAX));
    writer.start_file(target, opts)?;
    io::copy(&mut file, writer)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rezip-{name}-{}", std::process::id()));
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

    /// Files below `dir`, each with its own relative path as content.
    fn make_files(dir: &Path, names: &[&str]) {
        for name in names {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        }
    }

    /// "name in the zip = content" of every entry, in order.
    fn read_zip(path: &Path) -> Vec<String> {
        let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|i| {
                let mut entry = archive.by_index(i).unwrap();
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                format!("{} = {text}", entry.name().unwrap())
            })
            .collect()
    }

    fn run(input: &Path, out: &Path, dry_run: bool) -> (Result<Vec<PathBuf>>, String) {
        let opts = RezipOpts { inputs: vec![input.to_path_buf()], out: out.to_path_buf(), dry_run };
        let mut log = Vec::new();
        let res = run_rezip(&opts, &mut log, &NEVER);
        (res, String::from_utf8(log).unwrap())
    }

    #[test]
    fn zips_and_folders_all_get_the_same_shape() {
        let dir = temp("shape");
        make_zip(&dir.join("flat.zip"), &["10.png", "2.png", "note.txt", "__MACOSX/._2.png"]);
        make_zip(&dir.join("deep.zip"), &["other name/x/1.jpg", "other name/x/2.jpg"]);
        make_zip(&dir.join("windows.zip"), &["a\\1.jpg"]);
        make_files(&dir.join("Vol 1.5"), &["1.webp", "2.webp", "info.json"]);
        make_files(&dir, &["loose.png", ".hidden/1.png", "empty/readme.txt"]);

        let out = dir.join("rezip");
        let (res, log) = run(&dir, &out, false);
        let want: Vec<PathBuf> =
            ["deep.zip", "flat.zip", "Vol 1.5.zip", "windows.zip"].iter().map(|n| out.join(n)).collect();
        assert_eq!(res.unwrap(), want, "{log}");
        assert_eq!(read_zip(&want[0]), ["deep/1.jpg = other name/x/1.jpg", "deep/2.jpg = other name/x/2.jpg"]);
        assert_eq!(read_zip(&want[1]), ["flat/2.png = 2.png", "flat/10.png = 10.png"]);
        assert_eq!(read_zip(&want[2]), ["Vol 1.5/1.webp = 1.webp", "Vol 1.5/2.webp = 2.webp"]);
        assert_eq!(read_zip(&want[3]), ["windows/1.jpg = a\\1.jpg"]);
        assert!(log.contains("1 image(s) outside any zip or folder left out"), "{log}");
        assert!(log.contains("skipped: no images, 1 other file(s) left out"), "{log}");
        assert!(log.contains("5 item(s) -> 4 zip(s)") && log.contains("1 skipped, 0 failed"), "{log}");
        assert!(dir.join("flat.zip").exists() && dir.join("Vol 1.5/info.json").exists(), "the originals stay");

        // Again: what is there is kept, and the output folder is not taken for a book.
        let (res, log) = run(&dir, &out, false);
        assert!(res.unwrap().is_empty(), "{log}");
        assert_eq!(log.matches("    skipped: ").count(), 5, "{log}");
        let (_, end) = log.split_once("5 item(s) -> 0 zip(s)").expect("a summary");
        assert!(end.contains("\nSkipped (5):\n") && !end.contains("FAILED"), "{log}");
        assert_eq!(end.matches("already exists").count(), 4, "{log}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn subfolders_are_joined_unless_their_pages_clash() {
        let dir = temp("chapters");
        fs::create_dir_all(dir.join("in")).unwrap();
        make_zip(&dir.join("in/running.zip"), &["b/03.png", "a/10.png", "a/2.png"]);
        run(&dir.join("in"), &dir.join("out"), false).0.unwrap();
        assert_eq!(
            read_zip(&dir.join("out/running.zip")),
            ["running/2.png = a/2.png", "running/3.png = b/03.png", "running/10.png = a/10.png"]
        );
        make_files(&dir.join("in/book"), &["ch1/1.png", "ch2/1.png"]);
        let (res, log) = run(&dir.join("in"), &dir.join("out"), false);
        assert!(res.is_err());
        assert!(log.contains("FAILED: duplicate page 1: ch1/1.png and ch2/1.png would get the same name"), "{log}");
        assert!(!dir.join("out/book.zip").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_of_only_images_is_converted_itself() {
        let dir = temp("single");
        make_files(&dir.join("book"), &["1.png"]);
        let (res, _) = run(&dir.join("book"), &dir.join("out"), true);
        assert_eq!(res.unwrap(), [dir.join("out/book.zip")]);
        assert!(!dir.join("out").exists(), "a dry run writes nothing");
        run(&dir.join("book"), &dir.join("out"), false).0.unwrap();
        assert_eq!(read_zip(&dir.join("out/book.zip")), ["book/1.png = 1.png"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_item_does_not_hold_up_the_others() {
        let dir = temp("bad");
        fs::write(dir.join("broken.zip"), "not a zip").unwrap();
        make_zip(&dir.join("twice.zip"), &["1.png"]);
        make_files(&dir.join("twice"), &["1.png"]);
        make_files(&dir.join("z"), &["1.png"]);
        let (res, log) = run(&dir, &dir.join("out"), false);
        assert!(res.unwrap_err().to_string().contains("2 item(s) could not be converted"));
        assert!(log.contains("not a valid zip") && log.contains("is also named twice"), "{log}");
        let (_, end) = log.split_once("0 skipped, 2 failed").expect("a summary");
        assert!(end.contains("\nFAILED (2):\n") && !end.contains("Skipped"), "{log}");
        assert!(end.contains(&format!("  {}\n      not a valid zip", dir.join("broken.zip").display())), "{log}");
        assert!(end.contains(&format!("  {}\n      another zip or folder", dir.join("twice.zip").display())), "{log}");
        let mut made: Vec<_> =
            fs::read_dir(dir.join("out")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        made.sort();
        assert_eq!(made, ["twice.zip", "z.zip"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn images_are_named_by_their_page_number() {
        for (name, want) in [
            ("001.png", Some(1)),
            ("01.png", Some(1)),
            ("001_02.png", Some(1)),
            ("012-013.jpg", Some(12)),
            ("x 9/p010.jpg", Some(10)),
            ("page_003.jpg", Some(3)),
            ("cover.jpg", None),
        ] {
            assert_eq!(page_number(name), want, "{name}");
        }
        let names = |paths: &[&str]| {
            let images = paths.iter().map(|p| Image { source: Source::Entry(0), path: p.to_string() }).collect();
            by_page(images).map(|(_, names)| names).map_err(|e| e.to_string())
        };
        assert_eq!(names(&["a/001.png", "a/002_03.JPG", "a/004.png", "cover.jpg"]).unwrap(), ["1.png", "2.JPG", "4.png", "cover.jpg"]);
        for twice in [["001_01.png", "001_02.png"], ["1.png", "01.jpg"], ["a/cover.jpg", "b/Cover.jpg"]] {
            assert!(names(&twice).unwrap_err().contains("duplicate page"), "{twice:?}");
        }
    }

    #[test]
    fn what_has_too_many_images_is_split_in_page_order() {
        let dir = temp("split");
        make_zip(&dir.join("big.zip"), &["x/10.png", "x/2.png", "x/1.png", "x/3.png", "x/4.png"]);
        make_files(&dir.join("chapters"), &["ch2/3.png", "ch1/1.png", "ch1/2.png"]);
        make_zip(&dir.join("fits.zip"), &["1.png", "2.png"]);
        make_files(&dir.join("sorted"), &["old/1.png"]);
        let out = dir.join("sorted/__rezip");
        let run = |dry_run| {
            let opts = RezipOpts { inputs: vec![dir.clone()], out: out.clone(), dry_run };
            run_rezip_split(&opts, 2, &dir.join("sorted"), &mut Vec::new(), &NEVER).unwrap()
        };
        let want = [("big_1", 2), ("big_2", 2), ("big_3", 1), ("chapters_1", 2), ("chapters_2", 1), ("fits", 2)]
            .map(|(name, n)| (out.join(format!("{name}.zip")), n));
        assert_eq!(run(true), want);
        assert!(!out.exists(), "a dry run writes nothing");
        assert_eq!(run(false), want);
        assert_eq!(read_zip(&out.join("big_1.zip")), ["big/1.png = x/1.png", "big/2.png = x/2.png"]);
        assert_eq!(read_zip(&out.join("big_3.zip")), ["big/10.png = x/10.png"]);
        assert_eq!(read_zip(&out.join("chapters_2.zip")), ["chapters/3.png = ch2/3.png"]);
        assert_eq!(read_zip(&out.join("fits.zip")).len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn for_pack_the_first_failure_ends_the_run() {
        let dir = temp("strict");
        fs::write(dir.join("a.zip"), "not a zip").unwrap();
        make_zip(&dir.join("b.zip"), &["1.png"]);
        let opts = RezipOpts { inputs: vec![dir.clone()], out: dir.join("out"), dry_run: false };
        let err = run_rezip_split(&opts, 300, &dir.join("out"), &mut Vec::new(), &NEVER).unwrap_err();
        assert!(format!("{err:#}").contains("a.zip: not a valid zip"), "{err:#}");
        assert!(!dir.join("out").exists());

        // The first part of a book may not take the name of another book.
        make_zip(&dir.join("a.zip"), &["1.png", "2.png"]);
        make_zip(&dir.join("a_1.zip"), &["1.png"]);
        let err = run_rezip_split(&opts, 1, &dir.join("out"), &mut Vec::new(), &NEVER).unwrap_err();
        assert!(format!("{err:#}").contains("also named a_1"), "{err:#}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writing_next_to_the_originals_never_replaces_a_zip() {
        let dir = temp("inplace");
        make_zip(&dir.join("a.zip"), &["x/1.png"]);
        make_files(&dir.join("b"), &["1.png"]);
        let (res, log) = run(&dir, &dir, false);
        assert_eq!(res.unwrap(), [dir.join("b.zip")], "{log}");
        assert_eq!(read_zip(&dir.join("a.zip")), ["x/1.png = x/1.png"], "untouched");
        let _ = fs::remove_dir_all(&dir);
    }
}
