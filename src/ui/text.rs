//! Text through DirectWrite, drawn by Direct2D straight onto the canvas bitmap: the same smooth,
//! evenly weighted letters as in Windows 11's own apps, in Segoe UI Variable, with the right alpha
//! on glass. GDI's antialiasing knows nothing about transparency and looks smudged there.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{GdiFlush, HDC};
use windows::core::{HSTRING, w};
use windows_numerics::Vector2;

use crate::geometry::Rect;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    /// Segoe UI Variable, its optical size picked by the size.
    Ui,
    /// Segoe Fluent Icons: one glyph per icon.
    Icons,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    Normal,
    Semibold,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A font at a size in physical pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Font {
    pub family: Family,
    pub size: f32,
    pub weight: Weight,
}

impl Font {
    fn key(self) -> (Family, u32, u8) {
        (self.family, (self.size * 4.0).round() as u32, self.weight as u8)
    }

    fn face(self) -> HSTRING {
        let name = match self.family {
            Family::Icons => "Segoe Fluent Icons",
            Family::Ui if self.size >= 26.0 => "Segoe UI Variable Display",
            Family::Ui if self.size < 15.0 => "Segoe UI Variable Small",
            Family::Ui => "Segoe UI Variable Text",
        };
        HSTRING::from(name)
    }
}

struct Engine {
    write: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    formats: Vec<((Family, u32, u8), IDWriteTextFormat, IDWriteInlineObject)>,
}

thread_local! {
    /// Never released: the thread that draws lives as long as the process, and releasing Direct2D
    /// while the process exits (its software renderer's threads already stopped) crashes it.
    static ENGINE: RefCell<Option<ManuallyDrop<Engine>>> = RefCell::new(Engine::new().map(ManuallyDrop::new));
}

impl Engine {
    fn new() -> Option<Engine> {
        // SAFETY: plain factory and resource creation.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            // Software: no graphics device is created, and these are small areas of text.
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = d2d.CreateDCRenderTarget(&properties).ok()?;
            // Grayscale is the only antialiasing that works on a transparent surface.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let white = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
            let brush = target.CreateSolidColorBrush(&white, None).ok()?;
            Some(Engine { write, target, brush, formats: Vec::new() })
        }
    }

    fn format(&mut self, font: Font) -> Option<(IDWriteTextFormat, IDWriteInlineObject)> {
        if let Some((_, format, sign)) = self.formats.iter().find(|(key, _, _)| *key == font.key()) {
            return Some((format.clone(), sign.clone()));
        }
        let weight = match font.weight {
            Weight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
            Weight::Semibold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        };
        // SAFETY: creating resources from valid arguments.
        unsafe {
            let format = self
                .write
                .CreateTextFormat(
                    &font.face(),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    font.size.max(1.0),
                    w!("ru-ru"),
                )
                .ok()?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).ok()?;
            let sign = self.write.CreateEllipsisTrimmingSign(&format).ok()?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            format.SetTrimming(&trimming, &sign).ok()?;
            // A few dozen at most: sizes and weights of one interface.
            if self.formats.len() > 64 {
                self.formats.clear();
            }
            self.formats.push((font.key(), format.clone(), sign.clone()));
            Some((format, sign))
        }
    }

    fn layout(&mut self, text: &str, font: Font, width: f32, height: f32, align: Align) -> Option<IDWriteTextLayout> {
        let (format, _) = self.format(font)?;
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the text and format are valid for the call.
        unsafe {
            let layout = self.write.CreateTextLayout(&text, &format, width.max(0.0), height.max(0.0)).ok()?;
            let align = match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            };
            layout.SetTextAlignment(align).ok()?;
            Some(layout)
        }
    }
}

/// Width in pixels of one line of `text`.
pub fn width(text: &str, font: Font) -> i32 {
    if text.is_empty() {
        return 0;
    }
    ENGINE.with_borrow_mut(|engine| {
        let Some(engine) = engine else { return 0 };
        let Some(layout) = engine.layout(text, font, 100_000.0, 1000.0, Align::Left) else { return 0 };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: a valid out pointer.
        if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
            return 0;
        }
        metrics.widthIncludingTrailingWhitespace.ceil() as i32
    })
}

/// Draws one line, vertically centred in `rect`, cut with "…" when too long. Only `visible` (inside
/// `rect` and the bitmap) is touched. `color` is 0xAARRGGBB.
pub fn draw(dc: *mut core::ffi::c_void, rect: Rect, visible: Rect, text: &str, font: Font, color: u32, align: Align) -> bool {
    ENGINE.with_borrow_mut(|engine| {
        let Some(engine) = engine else { return false };
        let Some(layout) = engine.layout(text, font, rect.width() as f32, rect.height() as f32, align) else {
            return false;
        };
        let channel = |shift: u32| ((color >> shift) & 0xFF) as f32 / 255.0;
        let area = RECT { left: visible.left, top: visible.top, right: visible.right, bottom: visible.bottom };
        let origin = Vector2 { X: (rect.left - visible.left) as f32, Y: (rect.top - visible.top) as f32 };
        // SAFETY: the device context holds our bitmap for the duration of the call.
        unsafe {
            engine.brush.SetColor(&D2D1_COLOR_F { r: channel(16), g: channel(8), b: channel(0), a: channel(24) });
            if engine.target.BindDC(HDC(dc), &area).is_err() {
                return false;
            }
            engine.target.BeginDraw();
            engine.target.DrawTextLayout(origin, &layout, &engine.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            let done = engine.target.EndDraw(None, None).is_ok();
            let _ = GdiFlush();
            done
        }
    })
}
