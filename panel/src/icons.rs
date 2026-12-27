//! Uma portraits and badge icons for the Results grid.
//!
//! Portraits are PNG files already on this computer (the plugin saves the
//! ones the game shows): nothing is downloaded. An uma without a picture gets
//! a coloured circle with its initials.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Painter, Rect, TextureHandle, TextureOptions};
use parentauditor::portrait_png;
use parentauditor::scoring::Catalog;

/// 64x64 RGBA, bottom row first (as Unity wants them), in the order of
/// `scoring::BADGE_ICONS`.
static GLYPHS: [&[u8]; 8] = [
    include_bytes!("../../src/icons/trash.rgba"),
    include_bytes!("../../src/icons/warn.rgba"),
    include_bytes!("../../src/icons/question.rgba"),
    include_bytes!("../../src/icons/down.rgba"),
    include_bytes!("../../src/icons/cross.rgba"),
    include_bytes!("../../src/icons/star.rgba"),
    include_bytes!("../../src/icons/dot.rgba"),
    include_bytes!("../../src/icons/flask.rgba"),
];
const GLYPH_SIZE: usize = 64;

/// How long a missing picture stays "missing" before we look again.
const RETRY: Duration = Duration::from_secs(30);
/// Pictures read per frame, so opening a big roster doesn't stall the window.
const LOADS_PER_FRAME: u32 = 6;
const MAX_SIDE: u32 = 1024;

#[derive(Default)]
pub struct Icons {
    dirs: Vec<PathBuf>,
    catalog: Arc<Catalog>,
    /// By (character, costume card or 0).
    umas: HashMap<(i32, i32), (Option<TextureHandle>, Instant)>,
    glyphs: Vec<TextureHandle>,
    frame: u64,
    loads: u32,
}

impl Icons {
    /// Game data that says which outfit a costume wears.
    pub fn set_catalog(&mut self, cat: &Arc<Catalog>) {
        if !Arc::ptr_eq(&self.catalog, cat) {
            self.catalog = cat.clone();
            self.umas.clear();
        }
    }

    /// Where to look: our own `icons` folder first, then `icons/chara` in the
    /// game's data folder, where some other uma tools keep the portraits.
    pub fn set_dirs(&mut self, plugin: &Path, data_arg: Option<&Path>, data_state: &str) {
        let mut dirs = vec![plugin.join("icons")];
        let data = data_arg.map(Path::to_path_buf).or_else(|| (!data_state.is_empty()).then(|| PathBuf::from(data_state)));
        dirs.extend(data.map(|d| d.join("icons").join("chara")));
        if dirs != self.dirs {
            self.dirs = dirs;
            self.umas.clear();
        }
    }

    fn uma(&mut self, ctx: &egui::Context, chara: i32, card: Option<i32>) -> Option<TextureHandle> {
        let key = (chara, card.unwrap_or(0));
        if let Some((t, at)) = self.umas.get(&key) {
            if t.is_some() || at.elapsed() < RETRY {
                return t.clone();
            }
        }
        let frame = ctx.cumulative_frame_nr();
        if frame != self.frame {
            self.frame = frame;
            self.loads = 0;
        }
        if self.loads >= LOADS_PER_FRAME {
            ctx.request_repaint();
            return None;
        }
        self.loads += 1;
        let img = file_names(chara, card, card.and_then(|c| self.catalog.card_dress.get(&c).copied())).iter().flat_map(|n| self.dirs.iter().map(move |d| d.join(n))).find_map(|f| read_png(&f));
        // Portraits are drawn at about a third of their size: mipmaps keep them smooth.
        let opts = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
        let tex = img.map(|i| ctx.load_texture(format!("uma{key:?}"), i, opts));
        self.umas.insert(key, (tex.clone(), Instant::now()));
        tex
    }

    pub fn paint_uma(&mut self, painter: &Painter, rect: Rect, chara: i32, card: Option<i32>, name: &str) {
        if let Some(t) = self.uma(painter.ctx(), chara, card) {
            painter.image(t.id(), rect, FULL_UV, Color32::WHITE);
            return;
        }
        let hue = (chara as f32 * 0.618_034).fract();
        let col: Color32 = egui::ecolor::Hsva::new(hue, 0.45, 0.5, 1.0).into();
        painter.circle_filled(rect.center(), rect.width() * 0.46, col);
        let font = egui::FontId::proportional(rect.height() * 0.36);
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, initials(name), font, Color32::WHITE);
    }

    /// The badge the game shows: a coloured disc with a small icon on it.
    pub fn paint_badge(&mut self, painter: &Painter, rect: Rect, col: Color32, glyph: usize) {
        if self.glyphs.is_empty() {
            self.glyphs = GLYPHS
                .iter()
                .enumerate()
                .map(|(i, px)| {
                    let rows: Vec<u8> = px.chunks_exact(GLYPH_SIZE * 4).rev().flatten().copied().collect();
                    let img = ColorImage::from_rgba_unmultiplied([GLYPH_SIZE; 2], &rows);
                    painter.ctx().load_texture(format!("glyph{i}"), img, TextureOptions::LINEAR)
                })
                .collect();
        }
        painter.circle(rect.center(), rect.width() / 2.0 - 1.0, col, egui::Stroke::new(1.5, Color32::WHITE));
        if let Some(t) = self.glyphs.get(glyph) {
            painter.image(t.id(), rect, FULL_UV, Color32::WHITE);
        }
    }
}

const FULL_UV: Rect = Rect { min: egui::pos2(0.0, 0.0), max: egui::pos2(1.0, 1.0) };

/// File names to try, best match first: this costume as saved by the plugin or
/// under the game's own name, the character's plain icon, then any costume.
fn file_names(chara: i32, card: Option<i32>, dress: Option<i32>) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(card) = card {
        v.push(portrait_png::file_name(card));
        v.push(format!("trained_chr_icon_{chara}_{}_02.png", dress.unwrap_or(card)));
    }
    v.push(format!("chr_icon_{chara}.png"));
    v.extend((1..=9).map(|n| portrait_png::file_name(chara * 100 + n)));
    v
}

fn read_png(path: &Path) -> Option<ColorImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = dec.read_info().ok()?;
    if r.info().width > MAX_SIDE || r.info().height > MAX_SIDE {
        return None;
    }
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let size = [info.width as usize, info.height as usize];
    let px = &buf[..info.buffer_size()];
    match info.color_type {
        png::ColorType::Rgba => Some(ColorImage::from_rgba_unmultiplied(size, px)),
        png::ColorType::GrayscaleAlpha => {
            let rgba: Vec<u8> = px.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
            Some(ColorImage::from_rgba_unmultiplied(size, &rgba))
        }
        _ => None,
    }
}

/// "Silence Suzuka" -> "SS", "Vodka" -> "V".
fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costume_portrait_comes_before_the_plain_one() {
        let own = file_names(1001, Some(100102), Some(100130));
        assert_eq!(own[..3], ["card_100102.png", "trained_chr_icon_1001_100130_02.png", "chr_icon_1001.png"]);
        assert_eq!(file_names(1001, None, None)[..2], ["chr_icon_1001.png", "card_100101.png"]);
    }

    #[test]
    fn initials_of_one_and_two_word_names() {
        assert_eq!(initials("Silence Suzuka"), "SS");
        assert_eq!(initials("Vodka"), "V");
        assert_eq!(initials(""), "");
    }
}
