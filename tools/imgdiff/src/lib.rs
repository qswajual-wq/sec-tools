//! Tell whether two images show the same picture: the same file, the same
//! pixels, the same picture saved in another size or quality, or a picture
//! of which a part was changed (such as a page with translated text).

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, ImageReader};
use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

/// File types that can be read. The content decides, not the extension.
pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff"];

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Verdict {
    SameFile,
    SamePixels,
    /// Another size, format or quality.
    SamePicture,
    /// Most of it is the same.
    Almost,
    Different,
}

#[derive(Debug)]
pub struct Comparison {
    pub verdict: Verdict,
    /// 0 to 100: how well light and dark follow each other in both images.
    pub similarity: f64,
    /// Percent of the area that looks different.
    pub changed: f64,
}

struct Picture {
    bytes: Vec<u8>,
    image: DynamicImage,
}

/// Compare two image files and print what was found.
pub fn run_compare(a: &Path, b: &Path, out: &mut dyn Write) -> Result<Comparison> {
    let (first, second) = (load(a)?, load(b)?);
    for (name, path, picture) in [("A", a, &first), ("B", b, &second)] {
        let (w, h) = (picture.image.width(), picture.image.height());
        writeln!(out, "{name}: {}  {w} x {h}, {} KB", path.display(), picture.bytes.len().div_ceil(1024))?;
    }
    let found = compare(&first, &second);
    writeln!(out, "\nSimilarity: {:.1}%   Changed area: {:.1}%", found.similarity, found.changed)?;
    if !same_shape(&first.image, &second.image) {
        writeln!(out, "Warning: the shapes differ, so one may be cropped; they were stretched to the same shape to compare")?;
    }
    let text = match found.verdict {
        Verdict::SameFile => "SAME: the two files are identical, byte for byte",
        Verdict::SamePixels => "SAME: every pixel is equal, only the files differ",
        Verdict::SamePicture => "SAME: one picture, saved in another size, format or quality",
        Verdict::Almost => "ALMOST THE SAME: one picture, but parts of it were changed",
        Verdict::Different => "DIFFERENT: two different pictures",
    };
    writeln!(out, "{text}")?;
    Ok(found)
}

fn load(path: &Path) -> Result<Picture> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let image = decode(&bytes).with_context(|| format!("not an image this tool can read: {}", path.display()))?;
    Ok(Picture { bytes, image })
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.decode()?)
}

fn compare(a: &Picture, b: &Picture) -> Comparison {
    let same = |verdict| Comparison { verdict, similarity: 100.0, changed: 0.0 };
    if a.bytes == b.bytes {
        return same(Verdict::SameFile);
    }
    let size = |i: &DynamicImage| (i.width(), i.height());
    if size(&a.image) == size(&b.image) && a.image.to_rgba8() == b.image.to_rgba8() {
        return same(Verdict::SamePixels);
    }
    Print::new(&a.image).compare(&Print::new(&b.image))
}

/// What is needed to compare an image with many others.
pub struct Print {
    small: GrayImage,
    grid: GrayImage,
}

impl Print {
    /// From the content of an image file.
    pub fn of(bytes: &[u8]) -> Result<Print> {
        Ok(Print::new(&decode(bytes)?))
    }

    fn new(image: &DynamicImage) -> Print {
        let grid = shrink(&gray(image), GRID * BLOCK, GRID * BLOCK);
        Print { small: shrink(&grid, SMALL, SMALL), grid }
    }

    /// Nothing to see: every such page looks like every other.
    pub fn is_blank(&self) -> bool {
        let shades = || self.small.pixels().map(|p| p.0[0]);
        shades().max().unwrap_or(0) - shades().min().unwrap_or(0) < 8
    }

    pub fn compare(&self, other: &Print) -> Comparison {
        let similarity = correlation(&self.small, &other.small).max(0.0) * 100.0;
        let changed = changed_area(&self.grid, &other.grid) * 100.0;
        let verdict = match similarity {
            s if s >= 98.0 && changed < 1.0 => Verdict::SamePicture,
            s if s >= 80.0 => Verdict::Almost,
            _ => Verdict::Different,
        };
        Comparison { verdict, similarity, changed }
    }
}

/// Side of the small version the similarity is measured on.
const SMALL: u32 = 64;
/// The changed area is counted in GRID x GRID blocks of BLOCK x BLOCK pixels.
const GRID: u32 = 32;
const BLOCK: u32 = 8;
/// Mean difference (of 255) from which a block counts as changed. Saving in
/// another size or quality stays well below.
const CHANGED: u32 = 24;

fn same_shape(a: &DynamicImage, b: &DynamicImage) -> bool {
    let ratio = |i: &DynamicImage| f64::from(i.width()) / f64::from(i.height());
    (ratio(a) / ratio(b) - 1.0).abs() < 0.03
}

/// In gray, what is transparent in white.
fn gray(image: &DynamicImage) -> GrayImage {
    let image = image.to_luma_alpha8();
    GrayImage::from_fn(image.width(), image.height(), |x, y| {
        let [light, alpha] = image.get_pixel(x, y).0.map(u32::from);
        image::Luma([((light * alpha + 255 * (255 - alpha)) / 255) as u8])
    })
}

fn shrink(image: &GrayImage, w: u32, h: u32) -> GrayImage {
    imageops::resize(image, w, h, FilterType::Triangle)
}

/// 1: light and dark in the same places, whatever the brightness and
/// contrast. Around 0: nothing in common.
fn correlation(a: &GrayImage, b: &GrayImage) -> f64 {
    let mean = |i: &GrayImage| i.pixels().map(|p| f64::from(p.0[0])).sum::<f64>() / i.pixels().len() as f64;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (p, q) in a.pixels().zip(b.pixels()) {
        let (x, y) = (f64::from(p.0[0]) - ma, f64::from(q.0[0]) - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    // An (almost) empty page has no light and dark to follow.
    let flat = a.pixels().len() as f64;
    match (aa < flat, bb < flat) {
        (true, true) if (ma - mb).abs() < 8.0 => 1.0,
        (false, false) => ab / (aa * bb).sqrt(),
        _ => 0.0,
    }
}

fn changed_area(a: &GrayImage, b: &GrayImage) -> f64 {
    let changed = (0..GRID * GRID).filter(|n| {
        let (left, top) = (n % GRID * BLOCK, n / GRID * BLOCK);
        let pixels = (0..BLOCK * BLOCK).map(|i| (left + i % BLOCK, top + i / BLOCK));
        let sum: u32 = pixels.map(|(x, y)| u32::from(a.get_pixel(x, y).0[0].abs_diff(b.get_pixel(x, y).0[0]))).sum();
        sum >= CHANGED * BLOCK * BLOCK
    });
    changed.count() as f64 / f64::from(GRID * GRID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ImageFormat, Luma};

    /// Something like a comic page: white, with framed panels of shapes and
    /// lines that depend on `seed`.
    fn page(seed: u32) -> DynamicImage {
        let mut state = seed.wrapping_mul(2_654_435_761) | 1;
        let mut next = |below: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % below
        };
        let mut img = GrayImage::from_pixel(200, 300, Luma([255]));
        for _ in 0..40 {
            let (x, y, w, h, shade) = (next(185), next(285), 7 + next(53), 7 + next(53), next(220) as u8);
            for (px, py) in (y..(y + h).min(300)).flat_map(|py| (x..(x + w).min(200)).map(move |px| (px, py))) {
                img.put_pixel(px, py, Luma([shade]));
            }
        }
        DynamicImage::ImageLuma8(img)
    }

    fn encode(image: &DynamicImage, format: ImageFormat) -> Picture {
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), format).unwrap();
        Picture { image: image::load_from_memory(&bytes).unwrap(), bytes }
    }

    fn png(image: &DynamicImage) -> Picture {
        encode(image, ImageFormat::Png)
    }

    #[test]
    fn the_same_picture_is_found_in_another_format_size_and_quality() {
        let original = page(1);
        assert_eq!(compare(&png(&original), &png(&original)).verdict, Verdict::SameFile);
        assert_eq!(compare(&png(&original), &encode(&original, ImageFormat::Bmp)).verdict, Verdict::SamePixels);

        let small = original.resize_exact(150, 225, FilterType::Lanczos3);
        let mut bytes = Vec::new();
        small.write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, 40)).unwrap();
        let jpeg = Picture { image: image::load_from_memory(&bytes).unwrap(), bytes };
        let found = compare(&png(&original), &jpeg);
        assert_eq!(found.verdict, Verdict::SamePicture, "{found:?}");
    }

    #[test]
    fn a_changed_part_is_almost_the_same_and_another_page_is_different() {
        let original = page(1);
        let mut edited = original.to_luma8();
        for (x, y) in (33..66).flat_map(|y| (33..83).map(move |x| (x, y))) {
            edited.put_pixel(x, y, Luma([if (x / 2 + y / 3) % 2 == 0 { 0 } else { 255 }]));
        }
        let found = compare(&png(&original), &png(&DynamicImage::ImageLuma8(edited)));
        assert_eq!(found.verdict, Verdict::Almost, "{found:?}");
        assert!(found.changed > 1.0 && found.changed < 6.0, "{found:?}");

        let original = png(&original);
        for seed in 2..30 {
            let found = compare(&original, &png(&page(seed)));
            assert_eq!(found.verdict, Verdict::Different, "{seed}: {found:?}");
        }
    }

    #[test]
    fn empty_pages_are_compared_by_their_shade() {
        let flat = |shade| DynamicImage::ImageLuma8(GrayImage::from_pixel(50, 50, Luma([shade])));
        assert_eq!(compare(&png(&flat(255)), &png(&flat(253))).verdict, Verdict::SamePicture);
        assert_eq!(compare(&png(&flat(255)), &png(&flat(0))).verdict, Verdict::Different);
        assert_eq!(compare(&png(&flat(255)), &png(&page(1))).verdict, Verdict::Different);
    }

    #[test]
    fn says_what_it_found_and_which_file_is_no_image() {
        let dir = std::env::temp_dir().join(format!("imgdiff-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The extension does not matter.
        let (a, b, text) = (dir.join("a.png"), dir.join("b.jpg"), dir.join("c.png"));
        fs::write(&a, png(&page(1)).bytes).unwrap();
        fs::write(&b, png(&page(1).crop_imm(0, 0, 200, 200)).bytes).unwrap();
        fs::write(&text, "no image").unwrap();
        let mut out = Vec::new();
        run_compare(&a, &a, &mut out).unwrap();
        run_compare(&a, &b, &mut out).unwrap();
        let log = String::from_utf8(out).unwrap();
        assert!(log.contains("200 x 300") && log.contains("SAME: the two files are identical"), "{log}");
        assert!(log.contains("the shapes differ"), "{log}");
        let err = run_compare(&a, &text, &mut Vec::new()).unwrap_err();
        assert!(format!("{err:#}").contains("not an image this tool can read") && format!("{err:#}").contains("c.png"), "{err:#}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
