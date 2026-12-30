//! Drawing text into a plain pixel buffer, with the fonts of the system.

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont};
use anyhow::{Context, Result};
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::process::Command;

pub struct Fonts {
    fonts: Vec<FontVec>,
    /// Which font has a character.
    known: HashMap<char, (usize, GlyphId)>,
}

impl Fonts {
    pub fn load() -> Result<Fonts> {
        let font = find("sans:lang=vi").context(if cfg!(windows) { "no usable font found in the Windows fonts folder" } else { "no usable font found (is fontconfig installed?)" })?;
        Ok(Fonts { fonts: vec![font], known: HashMap::new() })
    }

    /// The font for a character: the main one, or any on the system that has it.
    fn glyph(&mut self, c: char) -> (usize, GlyphId) {
        if let Some(found) = self.known.get(&c) {
            return *found;
        }
        let has = |fonts: &[FontVec]| {
            fonts.iter().enumerate().map(|(i, f)| (i, f.glyph_id(c))).find(|(_, id)| id.0 != 0)
        };
        let found = has(&self.fonts).or_else(|| {
            self.fonts.push(find(&format!(":charset={:x}", u32::from(c)))?);
            has(&self.fonts).or_else(|| {
                self.fonts.pop();
                None
            })
        });
        // Nobody has it: the empty box of the main font.
        let found = found.unwrap_or((0, GlyphId(0)));
        self.known.insert(c, found);
        found
    }

    fn advance(&mut self, c: char, size: f32) -> f32 {
        let (font, id) = self.glyph(c);
        self.fonts[font].as_scaled(PxScale::from(size)).h_advance(id)
    }

    pub fn width(&mut self, text: &str, size: f32) -> f32 {
        text.chars().map(|c| self.advance(c, size)).sum()
    }

    /// Break text into lines no wider than `width`, at spaces where possible.
    pub fn wrap(&mut self, text: &str, size: f32, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text.split('\n') {
            let (mut line, mut used, mut space) = (String::new(), 0.0, None);
            for c in para.replace('\t', "    ").chars().filter(|c| !c.is_control()) {
                let advance = self.advance(c, size);
                if used + advance > width && !line.is_empty() {
                    let rest = space.map(|at| line.split_off(at)).unwrap_or_default();
                    used = self.width(&rest, size);
                    lines.push(std::mem::replace(&mut line, rest));
                    space = None;
                }
                line.push(c);
                used += advance;
                if c == ' ' {
                    space = Some(line.len());
                }
            }
            lines.push(line);
        }
        lines
    }
}

/// A font through fontconfig: `sans:lang=vi`, or `:charset=1f600` for one
/// that has that character.
#[cfg(target_os = "linux")]
fn find(pattern: &str) -> Option<FontVec> {
    let res = Command::new("fc-match").args(["-f", "%{file}|%{index}", pattern]).output().ok()?;
    let found = String::from_utf8(res.stdout).ok()?;
    let (file, index) = found.rsplit_once('|')?;
    // The upper half of the index names a variant of a variable font.
    let index = index.parse::<u32>().ok()? & 0xffff;
    FontVec::try_from_vec_and_index(std::fs::read(file).ok()?, index).ok()
}

/// Windows has no fontconfig: the fonts every Windows has, by file name.
#[cfg(windows)]
fn find(pattern: &str) -> Option<FontVec> {
    const MAIN: &[&str] = &["segoeui.ttf", "arial.ttf", "tahoma.ttf"];
    const MORE: &[&str] = &["seguisym.ttf", "seguiemj.ttf", "msyh.ttc", "malgun.ttf", "msgothic.ttc", "nirmala.ttf", "ebrima.ttf"];
    let dir = std::env::var_os("WINDIR").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), std::path::PathBuf::from).join("Fonts");
    let open = |name: &&str| FontVec::try_from_vec_and_index(std::fs::read(dir.join(name)).ok()?, 0).ok();
    match pattern.strip_prefix(":charset=").and_then(|hex| char::from_u32(u32::from_str_radix(hex, 16).ok()?)) {
        Some(c) => MAIN.iter().chain(MORE).filter_map(open).find(|f| f.glyph_id(c).0 != 0),
        None => MAIN.iter().find_map(open),
    }
}

/// Pixels as 0xRRGGBB, row by row.
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

impl Canvas {
    pub fn new(width: usize, height: usize, color: u32) -> Canvas {
        Canvas { width, height, pixels: vec![color; width * height] }
    }

    pub fn rect(&mut self, x: usize, y: usize, width: usize, height: usize, color: u32) {
        let (left, right) = (x.min(self.width), (x + width).min(self.width));
        for row in y.min(self.height)..(y + height).min(self.height) {
            self.pixels[row * self.width + left..row * self.width + right].fill(color);
        }
    }

    /// Draw one line with its top left corner at `x`, `y`; returns where it ends.
    pub fn text(&mut self, fonts: &mut Fonts, line: &str, x: f32, y: f32, size: f32, color: u32) -> f32 {
        let scale = PxScale::from(size);
        let base = y + fonts.fonts[0].as_scaled(scale).ascent();
        let mut pen = x;
        for c in line.chars() {
            let (font, id) = fonts.glyph(c);
            let font = &fonts.fonts[font];
            if let Some(shape) = font.outline_glyph(id.with_scale_and_position(scale, ab_glyph::point(pen, base))) {
                let bounds = shape.px_bounds();
                shape.draw(|dx, dy, cover| {
                    let (px, py) = (bounds.min.x as i64 + i64::from(dx), bounds.min.y as i64 + i64::from(dy));
                    if (0..self.width as i64).contains(&px) && (0..self.height as i64).contains(&py) {
                        let pixel = &mut self.pixels[py as usize * self.width + px as usize];
                        *pixel = blend(*pixel, color, cover.clamp(0.0, 1.0));
                    }
                });
            }
            pen += font.as_scaled(scale).h_advance(id);
        }
        pen
    }
}

fn blend(under: u32, over: u32, cover: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, shift| {
        let part = |color: u32| ((color >> shift) & 0xff) as f32;
        let mixed = part(under) + (part(over) - part(under)) * cover;
        all | ((mixed.round() as u32) << shift)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_between_two_colors() {
        assert_eq!(blend(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(blend(0x000000, 0xff8000, 1.0), 0xff8000);
        assert_eq!(blend(0x000000, 0xffffff, 0.5), 0x808080);
    }

    #[test]
    fn wraps_at_spaces_and_loses_nothing() {
        // A build machine may have no fonts at all.
        let Ok(mut fonts) = Fonts::load() else { return };
        let text = "Giao thức nào có kết nối và đảm bảo thứ tự\n\nmộttừrấtdàikhôngcódấucáchnàoởgiữacả";
        let lines = fonts.wrap(text, 20.0, 150.0);
        assert!(lines.len() > 5);
        assert_eq!(lines.concat(), text.replace('\n', ""));
        for line in &lines {
            assert!(fonts.width(line, 20.0) <= 150.0, "{line}");
        }
    }
}
