//! Optional TrueType/OpenType font rasterization and PNG/JPEG decoding.
//! Compiled only with `--features visual`; links system FreeType, Fontconfig,
//! libpng, and libjpeg. Falls back to the built-in bitmap font when needed.

use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_uchar, c_void};
use std::sync::{Mutex, OnceLock};

use bareweb_dom::{Color, FontFamily};

use crate::framebuffer::Framebuffer;
use crate::metrics::FontSpec;

#[repr(C)]
struct GlyphBlit {
    fb: *mut Framebuffer,
    color: Color,
}

extern "C" {
    fn bw_visual_fonts_available() -> c_int;
    fn bw_text_metrics(
        utf8: *const c_char,
        size_px: f32,
        bold: c_int,
        family: c_int,
        out_w: *mut c_int,
        out_h: *mut c_int,
        out_ascent: *mut c_int,
    ) -> c_int;
    fn bw_draw_text(
        utf8: *const c_char,
        size_px: f32,
        bold: c_int,
        family: c_int,
        origin_x: c_int,
        origin_y: c_int,
        cb: extern "C" fn(c_int, c_int, c_int, c_int, c_int, *const c_uchar, *mut c_void),
        color_cb: extern "C" fn(c_int, c_int, c_int, c_int, c_int, *const c_uchar, *mut c_void),
        user: *mut c_void,
    ) -> c_int;
    fn bw_decode_png(
        data: *const c_uchar,
        len: usize,
        out_rgba: *mut *mut c_uchar,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;
    fn bw_decode_jpeg(
        data: *const c_uchar,
        len: usize,
        out_rgba: *mut *mut c_uchar,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;
    fn bw_decode_webp(
        data: *const c_uchar,
        len: usize,
        out_rgba: *mut *mut c_uchar,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;
    fn bw_webp_available() -> c_int;
    fn bw_free(p: *mut c_void);
    fn bw_bgra_premul_to_rgba(
        b: c_uchar,
        g: c_uchar,
        r: c_uchar,
        a: c_uchar,
        out_r: *mut c_uchar,
        out_g: *mut c_uchar,
        out_b: *mut c_uchar,
        out_a: *mut c_uchar,
    );
}

/// Convert one premultiplied FreeType BGRA pixel into straight RGBA.
pub fn bgra_premul_to_rgba(b: u8, g: u8, r: u8, a: u8) -> Color {
    let mut out_r = 0;
    let mut out_g = 0;
    let mut out_b = 0;
    let mut out_a = 0;
    unsafe {
        bw_bgra_premul_to_rgba(b, g, r, a, &mut out_r, &mut out_g, &mut out_b, &mut out_a);
    }
    Color {
        r: out_r,
        g: out_g,
        b: out_b,
        a: out_a,
    }
}

pub fn webp_available() -> bool {
    unsafe { bw_webp_available() != 0 }
}

fn font_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct WidthKey {
    text: String,
    size_tenths: u32,
    bold: bool,
    family: u8,
}

fn width_cache() -> &'static Mutex<HashMap<WidthKey, i32>> {
    static CACHE: OnceLock<Mutex<HashMap<WidthKey, i32>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn family_code(family: FontFamily) -> c_int {
    match family {
        FontFamily::SansSerif => 0,
        FontFamily::Serif => 1,
        FontFamily::Monospace => 2,
    }
}

pub fn fonts_available() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| unsafe { bw_visual_fonts_available() != 0 })
}

fn cstring(text: &str) -> Option<std::ffi::CString> {
    std::ffi::CString::new(text.replace('\0', "")).ok()
}

fn text_width_unlocked(text: &str, spec: FontSpec) -> Option<i32> {
    let c = cstring(text)?;
    let mut w = 0;
    let mut h = 0;
    let mut ascent = 0;
    let ok = unsafe {
        bw_text_metrics(
            c.as_ptr(),
            spec.font_size.max(1.0),
            spec.bold as c_int,
            family_code(spec.family),
            &mut w,
            &mut h,
            &mut ascent,
        )
    };
    if ok != 0 {
        Some(w)
    } else {
        None
    }
}

pub fn text_width(text: &str, spec: FontSpec) -> Option<i32> {
    if !fonts_available() {
        return None;
    }
    let key = WidthKey {
        text: text.to_string(),
        size_tenths: (spec.font_size.max(1.0) * 10.0).round() as u32,
        bold: spec.bold,
        family: family_code(spec.family) as u8,
    };
    if let Ok(cache) = width_cache().lock() {
        if let Some(&w) = cache.get(&key) {
            return Some(w);
        }
    }
    let _guard = font_lock();
    let w = text_width_unlocked(text, spec)?;
    if let Ok(mut cache) = width_cache().lock() {
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(key, w);
    }
    Some(w)
}

fn line_height_unlocked(spec: FontSpec) -> Option<i32> {
    let c = cstring("Mg")?;
    let mut w = 0;
    let mut h = 0;
    let mut ascent = 0;
    let ok = unsafe {
        bw_text_metrics(
            c.as_ptr(),
            spec.font_size.max(1.0),
            spec.bold as c_int,
            family_code(spec.family),
            &mut w,
            &mut h,
            &mut ascent,
        )
    };
    if ok != 0 {
        Some(h.max(1) + 2)
    } else {
        None
    }
}

pub fn line_height(spec: FontSpec) -> Option<i32> {
    if !fonts_available() {
        return None;
    }
    let _guard = font_lock();
    line_height_unlocked(spec)
}

extern "C" fn blit_color_glyph(
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
    pitch: c_int,
    rgba: *const c_uchar,
    user: *mut c_void,
) {
    if rgba.is_null() || user.is_null() || w <= 0 || h <= 0 {
        return;
    }
    let state = unsafe { &mut *(user as *mut GlyphBlit) };
    let fb = unsafe { &mut *state.fb };
    let pitch_u = pitch.unsigned_abs() as usize;
    for row in 0..h {
        for col in 0..w {
            let idx = (row as usize).saturating_mul(pitch_u) + (col as usize).saturating_mul(4);
            let px = unsafe { std::slice::from_raw_parts(rgba.add(idx), 4) };
            fb.set_pixel(
                x + col,
                y + row,
                Color {
                    r: px[0],
                    g: px[1],
                    b: px[2],
                    a: px[3],
                },
            );
        }
    }
}

extern "C" fn blit_glyph(
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
    pitch: c_int,
    coverage: *const c_uchar,
    user: *mut c_void,
) {
    if coverage.is_null() || user.is_null() || w <= 0 || h <= 0 {
        return;
    }
    let state = unsafe { &mut *(user as *mut GlyphBlit) };
    let fb = unsafe { &mut *state.fb };
    let pitch_u = pitch.unsigned_abs() as usize;
    let rows = h as usize;
    let cols = w as usize;
    let needed = rows.saturating_sub(1).saturating_mul(pitch_u).saturating_add(cols);
    let slice = unsafe { std::slice::from_raw_parts(coverage, needed.max(1)) };
    fb.blit_coverage(x, y, w, h, pitch_u, slice, state.color);
}

pub fn draw_text(
    fb: &mut Framebuffer,
    x: i32,
    y: i32,
    text: &str,
    color: Color,
    spec: FontSpec,
    underline: bool,
) -> bool {
    if !fonts_available() || color.a == 0 || text.is_empty() {
        return false;
    }
    let _guard = font_lock();
    let Some(c) = cstring(text) else {
        return false;
    };
    let mut state = GlyphBlit {
        fb: fb as *mut Framebuffer,
        color,
    };
    let ok = unsafe {
        bw_draw_text(
            c.as_ptr(),
            spec.font_size.max(1.0),
            spec.bold as c_int,
            family_code(spec.family),
            x,
            y,
            blit_glyph,
            blit_color_glyph,
            &mut state as *mut GlyphBlit as *mut c_void,
        )
    };
    if ok == 0 {
        return false;
    }
    if underline {
        let w = text_width_unlocked(text, spec).unwrap_or(0);
        let uy = y + line_height_unlocked(spec).unwrap_or(16) - 2;
        fb.fill_rect(x, uy, w.max(1), 1, color);
    }
    true
}

/// Decode PNG, JPEG, or (when libwebp was present at build time) WebP bytes.
pub fn decode_image(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() >= 8 && bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return decode_with(bytes, DecodeKind::Png);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        return decode_with(bytes, DecodeKind::Jpeg);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return decode_with(bytes, DecodeKind::Webp);
    }
    None
}

enum DecodeKind {
    Png,
    Jpeg,
    Webp,
}

fn decode_with(bytes: &[u8], kind: DecodeKind) -> Option<(u32, u32, Vec<u8>)> {
    let mut ptr: *mut c_uchar = std::ptr::null_mut();
    let mut w = 0;
    let mut h = 0;
    let ok = unsafe {
        match kind {
            DecodeKind::Png => {
                bw_decode_png(bytes.as_ptr(), bytes.len(), &mut ptr, &mut w, &mut h)
            }
            DecodeKind::Jpeg => {
                bw_decode_jpeg(bytes.as_ptr(), bytes.len(), &mut ptr, &mut w, &mut h)
            }
            DecodeKind::Webp => {
                bw_decode_webp(bytes.as_ptr(), bytes.len(), &mut ptr, &mut w, &mut h)
            }
        }
    };
    if ok == 0 || ptr.is_null() || w <= 0 || h <= 0 {
        if !ptr.is_null() {
            unsafe { bw_free(ptr as *mut c_void) };
        }
        return None;
    }
    let len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let pixels = slice.to_vec();
    unsafe { bw_free(ptr as *mut c_void) };
    Some((w as u32, h as u32, pixels))
}

/// Nearest-neighbor scale + alpha blit of an RGBA image into `fb`.
pub fn blit_scaled(
    fb: &mut Framebuffer,
    dst_x: i32,
    dst_y: i32,
    dst_w: i32,
    dst_h: i32,
    src_w: u32,
    src_h: u32,
    rgba: &[u8],
) {
    if dst_w <= 0 || dst_h <= 0 || src_w == 0 || src_h == 0 {
        return;
    }
    let expected = (src_w as usize)
        .saturating_mul(src_h as usize)
        .saturating_mul(4);
    if rgba.len() < expected {
        return;
    }
    for dy in 0..dst_h {
        let sy = ((dy as u32) * src_h / dst_h as u32).min(src_h - 1);
        for dx in 0..dst_w {
            let sx = ((dx as u32) * src_w / dst_w as u32).min(src_w - 1);
            let idx = ((sy * src_w + sx) * 4) as usize;
            fb.set_pixel(
                dst_x + dx,
                dst_y + dy,
                Color {
                    r: rgba[idx],
                    g: rgba[idx + 1],
                    b: rgba[idx + 2],
                    a: rgba[idx + 3],
                },
            );
        }
    }
}
