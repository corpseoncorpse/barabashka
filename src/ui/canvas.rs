//! A premultiplied 32-bit bitmap to draw on, presented over the glass. GDI knows nothing about alpha,
//! so shapes are rasterised here and text is drawn into a mask that becomes the alpha channel.
//! A canvas lives only for the duration of one paint.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::*;

use crate::geometry::Rect;

pub use super::text::{Align, Family, Weight};
use super::text::{self, Font};

/// A top-down 32-bit bitmap selected into its own device context.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Surface {
    fn new(width: i32, height: i32) -> Option<Surface> {
        let (width, height) = (width.max(1), height.max(1));
        // SAFETY: the structure describes the bitmap created; everything is released in Drop.
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let dc = CreateCompatibleDC(null_mut());
            let mut bits: *mut c_void = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            Some(Surface { dc, bitmap, old, bits: bits.cast(), width, height })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the section holds width * height pixels for as long as the bitmap lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: objects created in new().
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Canvas {
    surface: Surface,
    /// Physical pixels per design pixel (DPI / 96).
    pub scale: f32,
    /// Drawing outside this rectangle is dropped.
    clip: Option<Rect>,
}

/// `color` is 0xAARRGGBB with straight alpha; `coverage` in 0..=1 weakens it at shape edges.
fn blend(pixel: &mut u32, color: u32, coverage: f32) {
    let alpha = ((color >> 24) as f32 * coverage).round() as u32;
    if alpha == 0 {
        return;
    }
    let keep = 255 - alpha;
    let channel = |shift: u32| {
        let source = if shift == 24 { alpha } else { ((color >> shift) & 0xFF) * alpha / 255 };
        (source + ((*pixel >> shift) & 0xFF) * keep / 255).min(255) << shift
    };
    *pixel = channel(24) | channel(16) | channel(8) | channel(0);
}

/// How much of the pixel centred at (x, y) lies inside the rounded rectangle.
fn coverage(rect: Rect, radius: f32, x: f32, y: f32) -> f32 {
    let (half_w, half_h) = (rect.width() as f32 / 2.0, rect.height() as f32 / 2.0);
    if half_w <= 0.0 || half_h <= 0.0 {
        return 0.0;
    }
    let radius = radius.min(half_w).min(half_h);
    let qx = (x - rect.left as f32 - half_w).abs() - (half_w - radius);
    let qy = (y - rect.top as f32 - half_h).abs() - (half_h - radius);
    let distance = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

impl Canvas {
    pub fn new(width: i32, height: i32, scale: f32) -> Option<Canvas> {
        Some(Canvas { surface: Surface::new(width, height)?, scale, clip: None })
    }

    /// Width and height in physical pixels.
    pub fn size(&self) -> (i32, i32) {
        (self.surface.width, self.surface.height)
    }

    pub fn px(&self, design: i32) -> i32 {
        (design as f32 * self.scale).round() as i32
    }

    pub fn clip(&self) -> Option<Rect> {
        self.clip
    }

    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    fn each_pixel(&mut self, rect: Rect, mut apply: impl FnMut(&mut u32, f32, f32)) {
        let (width, height) = (self.surface.width, self.surface.height);
        let whole = Rect { left: 0, top: 0, right: width, bottom: height };
        let seen = rect.intersection(&self.clip.map_or(whole, |c| c.intersection(&whole)));
        let pixels = self.surface.pixels();
        for y in seen.top..seen.bottom {
            for x in seen.left..seen.right {
                apply(&mut pixels[(y * width + x) as usize], x as f32 + 0.5, y as f32 + 0.5);
            }
        }
    }

    pub fn fill(&mut self, rect: Rect, radius: i32, color: u32) {
        // Only the corners need the distance computation; full-screen surfaces stay quick.
        let edge = radius.max(0) + 1;
        let (left, right) = (rect.left + edge, rect.right - edge);
        let (top, bottom) = (rect.top + edge, rect.bottom - edge);
        let radius = radius as f32;
        self.each_pixel(rect, |pixel, x, y| {
            let (column, row) = (x as i32, y as i32);
            let flat = (column >= left && column < right) || (row >= top && row < bottom);
            blend(pixel, color, if flat { 1.0 } else { coverage(rect, radius, x, y) });
        });
    }

    pub fn stroke(&mut self, rect: Rect, radius: i32, width: i32, color: u32) {
        let inner = Rect {
            left: rect.left + width,
            top: rect.top + width,
            right: rect.right - width,
            bottom: rect.bottom - width,
        };
        let radius = radius as f32;
        self.each_pixel(rect, |pixel, x, y| {
            let ring = coverage(rect, radius, x, y) - coverage(inner, (radius - width as f32).max(0.0), x, y);
            blend(pixel, color, ring.max(0.0));
        });
    }

    fn font(&self, family: Family, size: i32, weight: Weight) -> Font {
        Font { family, size: size as f32 * self.scale, weight }
    }

    /// Width in pixels of `text` at `size` design pixels.
    pub fn text_width(&mut self, text: &str, size: i32, bold: bool) -> i32 {
        text::width(text, self.font(Family::Ui, size, if bold { Weight::Semibold } else { Weight::Normal }))
    }

    pub fn styled_width(&mut self, text: &str, size: i32, weight: Weight) -> i32 {
        text::width(text, self.font(Family::Ui, size, weight))
    }

    /// One line, vertically centred in `rect`, cut with "…" when too long.
    pub fn text(&mut self, rect: Rect, text: &str, size: i32, bold: bool, color: u32, align: Align) {
        let weight = if bold { Weight::Semibold } else { Weight::Normal };
        self.styled(rect, text, Family::Ui, size, weight, color, align);
    }

    /// An icon of Segoe Fluent Icons, centred in `rect`.
    pub fn glyph(&mut self, rect: Rect, glyph: char, size: i32, color: u32) {
        self.styled(rect, &glyph.to_string(), Family::Icons, size, Weight::Normal, color, Align::Center);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn styled(&mut self, rect: Rect, text: &str, family: Family, size: i32, weight: Weight, color: u32, align: Align) {
        let whole = Rect { left: 0, top: 0, right: self.surface.width, bottom: self.surface.height };
        let visible = rect.intersection(&self.clip.map_or(whole, |c| c.intersection(&whole)));
        if text.is_empty() || visible.width() <= 0 || visible.height() <= 0 {
            return;
        }
        let font = self.font(family, size, weight);
        text::draw(self.surface.dc, rect, visible, text, font, color, align);
    }

    /// A square image of premultiplied pixels.
    pub fn image(&mut self, left: i32, top: i32, size: i32, pixels: &[u32]) {
        let rect = Rect { left, top, right: left + size, bottom: top + size };
        self.each_pixel(rect, |pixel, x, y| {
            let at = (y as i32 - top) * size + (x as i32 - left);
            if let Some(&source) = pixels.get(at as usize) {
                let keep = 255 - (source >> 24);
                let channel = |shift: u32| {
                    (((source >> shift) & 0xFF) + ((*pixel >> shift) & 0xFF) * keep / 255).min(255) << shift
                };
                *pixel = channel(24) | channel(16) | channel(8) | channel(0);
            }
        });
    }

    pub fn present(&self, target: HDC) {
        // SAFETY: copying our bitmap onto the window being painted.
        unsafe { BitBlt(target, 0, 0, self.surface.width, self.surface.height, self.surface.dc, 0, 0, SRCCOPY) };
    }

    /// For looking at a drawing without a screen: composites it over a flat colour standing in for the
    /// glass and writes width, height and BGRA pixels. `tools/preview.py` turns that into a PNG.
    #[cfg(test)]
    pub fn dump(&mut self, path: &std::path::Path, background: u32) {
        let (width, height) = (self.surface.width, self.surface.height);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        for &pixel in self.surface.pixels().iter() {
            let mut under = 0xFF00_0000 | background;
            let keep = 255 - (pixel >> 24);
            let channel = |shift: u32| (((pixel >> shift) & 0xFF) + ((under >> shift) & 0xFF) * keep / 255).min(255) << shift;
            under = 0xFF00_0000 | channel(16) | channel(8) | channel(0);
            bytes.extend_from_slice(&under.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    /// The drawn pixels, for tests.
    #[cfg(test)]
    pub fn pixel(&mut self, x: i32, y: i32) -> u32 {
        let width = self.surface.width;
        self.surface.pixels()[(y * width + x) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_premultiplied_and_rounded() {
        let mut canvas = Canvas::new(20, 20, 1.0).unwrap();
        let area = Rect { left: 0, top: 0, right: 20, bottom: 20 };
        canvas.fill(area, 8, 0x80FF_FFFF);
        assert_eq!(canvas.pixel(10, 10), 0x8080_8080);
        assert_eq!(canvas.pixel(0, 0), 0); // outside the rounded corner
        canvas.stroke(area, 0, 1, 0xFFFF_0000);
        assert_eq!(canvas.pixel(0, 10), 0xFFFF_0000);
        assert_eq!(canvas.pixel(10, 10), 0x8080_8080);
    }

    #[test]
    fn text_appears_in_the_alpha_channel() {
        let mut canvas = Canvas::new(100, 30, 1.0).unwrap();
        canvas.text(Rect { left: 0, top: 0, right: 100, bottom: 30 }, "Hello", 16, false, 0xFFFF_FFFF, Align::Left);
        let lit = (0..30).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| canvas.pixel(x, y) >> 24 > 200);
        assert!(lit.count() > 10);
        assert!(canvas.text_width("Hello", 16, false) > 20);
    }

    #[test]
    fn text_keeps_what_is_under_it() {
        let mut canvas = Canvas::new(100, 30, 1.0).unwrap();
        let area = Rect { left: 0, top: 0, right: 100, bottom: 30 };
        canvas.fill(area, 0, 0x8020_4060);
        canvas.text(Rect { left: 10, top: 0, right: 90, bottom: 30 }, "Ж", 16, false, 0xFFFF_FFFF, Align::Center);
        assert_eq!(canvas.pixel(2, 2), 0x8010_2030, "outside the text");
        assert_eq!(canvas.pixel(95, 28), 0x8010_2030, "outside the text's rectangle");
        let lit = (0..30).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| canvas.pixel(x, y) >> 24 > 0xF0);
        assert!(lit.count() > 10, "the letter is opaque white");
    }
}

#[cfg(test)]
mod sheet {
    use super::*;

    /// Candidate icons with their code points, to pick from by eye.
    #[test]
    #[ignore = "writes a picture"]
    fn preview_glyphs() {
        let codes: [u32; 60] = [
            0xE713, 0xE8FD, 0xF0E2, 0xE80A, 0xE7C2, 0xE962, 0xE8B0, 0xE7C9, 0xEDA4, 0xE718, 0xE840, 0xE765, 0xE7F4, 0xE790,
            0xE771, 0xE7E8, 0xE768, 0xE74D, 0xE710, 0xE70F, 0xE721, 0xE8BB, 0xE8B7, 0xE8A5, 0xE71B, 0xE7EF, 0xEA18, 0xE72E,
            0xE946, 0xE7BA, 0xE73E, 0xE76C, 0xE70D, 0xE74A, 0xE74B, 0xE738, 0xE72C, 0xE711, 0xE7FC, 0xE8C8, 0xE756, 0xE71D,
            0xE7AC, 0xE81C, 0xE916, 0xE740, 0xE9A6, 0xE8A7, 0xE8F4, 0xE7B3, 0xF19D, 0xE8E5, 0xEC4A, 0xE945, 0xF158, 0xE703,
            0xE7C4, 0xE8C1, 0xEA37, 0xE9E9,
        ];
        let mut canvas = Canvas::new(1000, 560, 1.0).unwrap();
        for (i, &code) in codes.iter().enumerate() {
            let (x, y) = ((i % 10) as i32 * 100, (i / 10) as i32 * 90);
            canvas.glyph(Rect { left: x, top: y, right: x + 100, bottom: y + 56 }, char::from_u32(code).unwrap(), 28, 0xFFFF_FFFF);
            canvas.text(Rect { left: x, top: y + 56, right: x + 100, bottom: y + 80 }, &format!("{code:X}"), 12, false, 0x99FF_FFFF, Align::Center);
        }
        canvas.dump(std::path::Path::new("target/preview-glyphs.raw"), 0x2A2A2E);
    }
}
