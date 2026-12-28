//! Text measurement used by layout. Default builds use the 8x16 bitmap font;
//! `--features visual` uses FreeType metrics when a system font is available.

use bareweb_dom::FontFamily;

use crate::font::{GLYPH_HEIGHT, GLYPH_WIDTH};

/// Font parameters that affect measurement and painting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSpec {
    pub font_size: f32,
    pub family: FontFamily,
    pub bold: bool,
    pub scale: u32,
}

impl FontSpec {
    pub fn bitmap(scale: u32, bold: bool) -> Self {
        let scale = scale.max(1);
        Self {
            font_size: 16.0 * scale as f32,
            family: FontFamily::SansSerif,
            bold,
            scale,
        }
    }
}

/// Width of `text` in CSS pixels.
pub fn text_width(text: &str, spec: FontSpec) -> i32 {
    #[cfg(feature = "visual")]
    {
        if let Some(w) = crate::visual::text_width(text, spec) {
            return w.max(0);
        }
    }
    bitmap_text_width(text, spec.scale)
}

/// Line box height in CSS pixels.
pub fn line_height(spec: FontSpec) -> i32 {
    #[cfg(feature = "visual")]
    {
        if let Some(h) = crate::visual::line_height(spec) {
            return h.max(1);
        }
    }
    let s = spec.scale.max(1) as i32;
    (GLYPH_HEIGHT as i32) * s + 2 * s
}

/// Advance of a single space / fallback cell.
pub fn cell_width(spec: FontSpec) -> i32 {
    #[cfg(feature = "visual")]
    {
        if crate::visual::fonts_available() {
            return text_width(" ", spec).max(1);
        }
    }
    (GLYPH_WIDTH as i32) * spec.scale.max(1) as i32
}

pub fn bitmap_text_width(text: &str, scale: u32) -> i32 {
    (text.chars().count() as i32) * (GLYPH_WIDTH as i32) * scale.max(1) as i32
}

/// True when layout/rendering should use real font metrics.
pub fn using_visual_fonts() -> bool {
    #[cfg(feature = "visual")]
    {
        crate::visual::fonts_available()
    }
    #[cfg(not(feature = "visual"))]
    {
        false
    }
}
