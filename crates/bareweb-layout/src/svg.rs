//! Minimal inline SVG rasterizer for icons: viewBox, width/height, fill/stroke,
//! and basic shapes including a small path subset (`M/L/H/V/Z`).

use bareweb_dom::{parse_color, Color, Document, NodeId, NodeKind};

use crate::image::DecodedImage;

#[derive(Clone, Copy)]
struct ViewBox {
    min_x: f32,
    min_y: f32,
    width: f32,
    height: f32,
}

/// Rasterize an inline `<svg>` element into an RGBA image.
pub fn rasterize_svg(doc: &Document, svg_id: NodeId, css_w: Option<i32>, css_h: Option<i32>) -> Option<DecodedImage> {
    if doc.tag(svg_id) != Some("svg") {
        return None;
    }
    let attr_w = parse_len(doc.attr(svg_id, "width"));
    let attr_h = parse_len(doc.attr(svg_id, "height"));
    let vb = parse_view_box(doc.attr(svg_id, "viewBox")).unwrap_or(ViewBox {
        min_x: 0.0,
        min_y: 0.0,
        width: attr_w.unwrap_or(css_w.unwrap_or(24) as f32).max(1.0),
        height: attr_h.unwrap_or(css_h.unwrap_or(24) as f32).max(1.0),
    });
    let out_w = css_w
        .or_else(|| attr_w.map(|v| v.round() as i32))
        .unwrap_or(vb.width.round() as i32)
        .max(1)
        .min(1024) as u32;
    let out_h = css_h
        .or_else(|| attr_h.map(|v| v.round() as i32))
        .unwrap_or(vb.height.round() as i32)
        .max(1)
        .min(1024) as u32;

    let mut rgba = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let default_fill = parse_paint(doc.attr(svg_id, "fill")).unwrap_or(Color::BLACK);
    let default_stroke = parse_paint(doc.attr(svg_id, "stroke"));
    paint_children(
        doc,
        svg_id,
        &mut rgba,
        out_w,
        out_h,
        vb,
        default_fill,
        default_stroke,
        parse_len(doc.attr(svg_id, "stroke-width")).unwrap_or(1.0),
    );
    Some(DecodedImage {
        width: out_w,
        height: out_h,
        rgba: std::sync::Arc::from(rgba),
    })
}

fn paint_children(
    doc: &Document,
    parent: NodeId,
    rgba: &mut [u8],
    w: u32,
    h: u32,
    vb: ViewBox,
    fill: Color,
    stroke: Option<Color>,
    stroke_width: f32,
) {
    for child in doc.composed_children(parent) {
        let Some(node) = doc.get(child) else {
            continue;
        };
        let NodeKind::Element { tag, .. } = &node.kind else {
            continue;
        };
        let tag = tag.as_str();
        if matches!(tag, "g" | "svg" | "a") {
            let child_fill = parse_paint(doc.attr(child, "fill")).unwrap_or(fill);
            let child_stroke = parse_paint(doc.attr(child, "stroke")).or(stroke);
            let sw = parse_len(doc.attr(child, "stroke-width")).unwrap_or(stroke_width);
            paint_children(doc, child, rgba, w, h, vb, child_fill, child_stroke, sw);
            continue;
        }
        let shape_fill = match doc.attr(child, "fill") {
            Some(v) if v.eq_ignore_ascii_case("none") => None,
            Some(v) => parse_color(v).or(Some(fill)),
            None => Some(fill),
        };
        let shape_stroke = match doc.attr(child, "stroke") {
            Some(v) if v.eq_ignore_ascii_case("none") => None,
            Some(v) => parse_color(v).or(stroke),
            None => stroke,
        };
        let sw = parse_len(doc.attr(child, "stroke-width")).unwrap_or(stroke_width);

        match tag {
            "rect" => {
                let x = parse_len(doc.attr(child, "x")).unwrap_or(0.0);
                let y = parse_len(doc.attr(child, "y")).unwrap_or(0.0);
                let rw = parse_len(doc.attr(child, "width")).unwrap_or(0.0);
                let rh = parse_len(doc.attr(child, "height")).unwrap_or(0.0);
                if let Some(c) = shape_fill {
                    fill_rect(rgba, w, h, vb, x, y, rw, rh, c);
                }
                if let Some(c) = shape_stroke {
                    stroke_rect(rgba, w, h, vb, x, y, rw, rh, sw, c);
                }
            }
            "circle" => {
                let cx = parse_len(doc.attr(child, "cx")).unwrap_or(0.0);
                let cy = parse_len(doc.attr(child, "cy")).unwrap_or(0.0);
                let r = parse_len(doc.attr(child, "r")).unwrap_or(0.0);
                if let Some(c) = shape_fill {
                    fill_ellipse(rgba, w, h, vb, cx, cy, r, r, c);
                }
                if let Some(c) = shape_stroke {
                    stroke_ellipse(rgba, w, h, vb, cx, cy, r, r, sw, c);
                }
            }
            "ellipse" => {
                let cx = parse_len(doc.attr(child, "cx")).unwrap_or(0.0);
                let cy = parse_len(doc.attr(child, "cy")).unwrap_or(0.0);
                let rx = parse_len(doc.attr(child, "rx")).unwrap_or(0.0);
                let ry = parse_len(doc.attr(child, "ry")).unwrap_or(0.0);
                if let Some(c) = shape_fill {
                    fill_ellipse(rgba, w, h, vb, cx, cy, rx, ry, c);
                }
                if let Some(c) = shape_stroke {
                    stroke_ellipse(rgba, w, h, vb, cx, cy, rx, ry, sw, c);
                }
            }
            "line" => {
                let x1 = parse_len(doc.attr(child, "x1")).unwrap_or(0.0);
                let y1 = parse_len(doc.attr(child, "y1")).unwrap_or(0.0);
                let x2 = parse_len(doc.attr(child, "x2")).unwrap_or(0.0);
                let y2 = parse_len(doc.attr(child, "y2")).unwrap_or(0.0);
                let c = shape_stroke.or(shape_fill).unwrap_or(Color::BLACK);
                stroke_line(rgba, w, h, vb, x1, y1, x2, y2, sw.max(1.0), c);
            }
            "polygon" | "polyline" => {
                let pts = parse_points(doc.attr(child, "points").unwrap_or(""));
                if pts.len() >= 2 {
                    if tag == "polygon" {
                        if let Some(c) = shape_fill {
                            fill_polygon(rgba, w, h, vb, &pts, c);
                        }
                    }
                    if let Some(c) = shape_stroke.or(if tag == "polyline" { shape_fill } else { None })
                    {
                        for pair in pts.windows(2) {
                            stroke_line(
                                rgba, w, h, vb, pair[0].0, pair[0].1, pair[1].0, pair[1].1, sw, c,
                            );
                        }
                        if tag == "polygon" {
                            let a = pts[0];
                            let b = *pts.last().unwrap();
                            stroke_line(rgba, w, h, vb, b.0, b.1, a.0, a.1, sw, c);
                        }
                    }
                }
            }
            "path" => {
                if let Some(d) = doc.attr(child, "d") {
                    let polys = parse_path(d);
                    for poly in polys {
                        if poly.len() >= 2 {
                            if let Some(c) = shape_fill {
                                fill_polygon(rgba, w, h, vb, &poly, c);
                            }
                            if let Some(c) = shape_stroke {
                                for pair in poly.windows(2) {
                                    stroke_line(
                                        rgba, w, h, vb, pair[0].0, pair[0].1, pair[1].0, pair[1].1,
                                        sw, c,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn parse_view_box(raw: Option<&str>) -> Option<ViewBox> {
    let s = raw?.trim();
    let nums: Vec<f32> = s
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
        Some(ViewBox {
            min_x: nums[0],
            min_y: nums[1],
            width: nums[2],
            height: nums[3],
        })
    } else {
        None
    }
}

fn parse_len(raw: Option<&str>) -> Option<f32> {
    let s = raw?.trim();
    let num = s
        .strip_suffix("px")
        .or_else(|| s.strip_suffix("pt"))
        .unwrap_or(s);
    num.parse::<f32>().ok().filter(|n| n.is_finite())
}

fn parse_paint(raw: Option<&str>) -> Option<Color> {
    let s = raw?.trim();
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return None;
    }
    parse_color(s)
}

fn parse_points(raw: &str) -> Vec<(f32, f32)> {
    let nums: Vec<f32> = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    nums.chunks_exact(2).map(|c| (c[0], c[1])).collect()
}

fn parse_path(d: &str) -> Vec<Vec<(f32, f32)>> {
    let mut polys = Vec::new();
    let mut cur = Vec::new();
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut start = (0.0f32, 0.0f32);
    let tokens = tokenize_path(d);
    let mut i = 0;
    while i < tokens.len() {
        let cmd = tokens[i].clone();
        i += 1;
        let relative = cmd.chars().next().map(|c| c.is_ascii_lowercase()).unwrap_or(false);
        let op = cmd.to_ascii_uppercase();
        match op.as_str() {
            "M" => {
                if cur.len() >= 2 {
                    polys.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                let (x, y) = read_point(&tokens, &mut i, cx, cy, relative);
                cx = x;
                cy = y;
                start = (cx, cy);
                cur.push((cx, cy));
            }
            "L" => {
                let (x, y) = read_point(&tokens, &mut i, cx, cy, relative);
                cx = x;
                cy = y;
                cur.push((cx, cy));
            }
            "H" => {
                if let Some(v) = read_num(&tokens, &mut i) {
                    cx = if relative { cx + v } else { v };
                    cur.push((cx, cy));
                }
            }
            "V" => {
                if let Some(v) = read_num(&tokens, &mut i) {
                    cy = if relative { cy + v } else { v };
                    cur.push((cx, cy));
                }
            }
            "Z" => {
                cur.push(start);
                if cur.len() >= 2 {
                    polys.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                cx = start.0;
                cy = start.1;
            }
            _ => {}
        }
    }
    if cur.len() >= 2 {
        polys.push(cur);
    }
    polys
}

fn tokenize_path(d: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(ch.to_string());
        } else if ch.is_ascii_whitespace() || ch == ',' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else if ch == '-' && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            cur.push(ch);
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn read_num(tokens: &[String], i: &mut usize) -> Option<f32> {
    let v = tokens.get(*i)?.parse().ok()?;
    *i += 1;
    Some(v)
}

fn read_point(tokens: &[String], i: &mut usize, cx: f32, cy: f32, relative: bool) -> (f32, f32) {
    let x = read_num(tokens, i).unwrap_or(0.0);
    let y = read_num(tokens, i).unwrap_or(0.0);
    if relative {
        (cx + x, cy + y)
    } else {
        (x, y)
    }
}

fn map_pt(vb: ViewBox, w: u32, h: u32, x: f32, y: f32) -> (f32, f32) {
    let px = (x - vb.min_x) / vb.width * (w as f32);
    let py = (y - vb.min_y) / vb.height * (h as f32);
    (px, py)
}

fn put(rgba: &mut [u8], w: u32, h: u32, x: i32, y: i32, c: Color) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || c.a == 0 {
        return;
    }
    let idx = ((y as u32 * w + x as u32) * 4) as usize;
    if idx + 3 >= rgba.len() {
        return;
    }
    if c.a == 255 || rgba[idx + 3] == 0 {
        rgba[idx] = c.r;
        rgba[idx + 1] = c.g;
        rgba[idx + 2] = c.b;
        rgba[idx + 3] = c.a;
        return;
    }
    let sa = c.a as u32;
    let inv = 255 - sa;
    rgba[idx] = ((c.r as u32 * sa + rgba[idx] as u32 * inv) / 255) as u8;
    rgba[idx + 1] = ((c.g as u32 * sa + rgba[idx + 1] as u32 * inv) / 255) as u8;
    rgba[idx + 2] = ((c.b as u32 * sa + rgba[idx + 2] as u32 * inv) / 255) as u8;
    rgba[idx + 3] = (sa + rgba[idx + 3] as u32 * inv / 255).min(255) as u8;
}

fn fill_rect(rgba: &mut [u8], w: u32, h: u32, vb: ViewBox, x: f32, y: f32, rw: f32, rh: f32, c: Color) {
    let (x0, y0) = map_pt(vb, w, h, x, y);
    let (x1, y1) = map_pt(vb, w, h, x + rw, y + rh);
    let xa = x0.min(x1).floor() as i32;
    let ya = y0.min(y1).floor() as i32;
    let xb = x0.max(x1).ceil() as i32;
    let yb = y0.max(y1).ceil() as i32;
    for py in ya..yb {
        for px in xa..xb {
            put(rgba, w, h, px, py, c);
        }
    }
}

fn stroke_rect(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    vb: ViewBox,
    x: f32,
    y: f32,
    rw: f32,
    rh: f32,
    sw: f32,
    c: Color,
) {
    stroke_line(rgba, w, h, vb, x, y, x + rw, y, sw, c);
    stroke_line(rgba, w, h, vb, x + rw, y, x + rw, y + rh, sw, c);
    stroke_line(rgba, w, h, vb, x + rw, y + rh, x, y + rh, sw, c);
    stroke_line(rgba, w, h, vb, x, y + rh, x, y, sw, c);
}

fn fill_ellipse(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    vb: ViewBox,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    c: Color,
) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let (pcx, pcy) = map_pt(vb, w, h, cx, cy);
    let prx = (rx / vb.width * w as f32).abs().max(0.5);
    let pry = (ry / vb.height * h as f32).abs().max(0.5);
    let x0 = (pcx - prx).floor() as i32;
    let x1 = (pcx + prx).ceil() as i32;
    let y0 = (pcy - pry).floor() as i32;
    let y1 = (pcy + pry).ceil() as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let dx = (px as f32 + 0.5 - pcx) / prx;
            let dy = (py as f32 + 0.5 - pcy) / pry;
            if dx * dx + dy * dy <= 1.0 {
                put(rgba, w, h, px, py, c);
            }
        }
    }
}

fn stroke_ellipse(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    vb: ViewBox,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    sw: f32,
    c: Color,
) {
    let steps = 64;
    let mut prev = (cx + rx, cy);
    for i in 1..=steps {
        let a = (i as f32) * std::f32::consts::TAU / (steps as f32);
        let next = (cx + rx * a.cos(), cy + ry * a.sin());
        stroke_line(rgba, w, h, vb, prev.0, prev.1, next.0, next.1, sw, c);
        prev = next;
    }
}

fn stroke_line(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    vb: ViewBox,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    sw: f32,
    c: Color,
) {
    let (ax, ay) = map_pt(vb, w, h, x0, y0);
    let (bx, by) = map_pt(vb, w, h, x1, y1);
    let dx = bx - ax;
    let dy = by - ay;
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let steps = len.ceil() as i32;
    let radius = ((sw / vb.width * w as f32).abs() * 0.5).max(0.5);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let px = ax + dx * t;
        let py = ay + dy * t;
        let r = radius.ceil() as i32;
        for oy in -r..=r {
            for ox in -r..=r {
                if (ox * ox + oy * oy) as f32 <= (radius + 0.3) * (radius + 0.3) {
                    put(rgba, w, h, px.round() as i32 + ox, py.round() as i32 + oy, c);
                }
            }
        }
    }
}

fn fill_polygon(rgba: &mut [u8], w: u32, h: u32, vb: ViewBox, pts: &[(f32, f32)], c: Color) {
    if pts.len() < 3 {
        return;
    }
    let mapped: Vec<(f32, f32)> = pts.iter().map(|(x, y)| map_pt(vb, w, h, *x, *y)).collect();
    let min_y = mapped.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor() as i32;
    let max_y = mapped.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
    for y in min_y..=max_y {
        let mut xs = Vec::new();
        for i in 0..mapped.len() {
            let (x0, y0) = mapped[i];
            let (x1, y1) = mapped[(i + 1) % mapped.len()];
            if (y0 <= y as f32 && y1 > y as f32) || (y1 <= y as f32 && y0 > y as f32) {
                let t = (y as f32 - y0) / (y1 - y0);
                xs.push(x0 + t * (x1 - x0));
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in xs.chunks_exact(2) {
            let x_start = pair[0].round() as i32;
            let x_end = pair[1].round() as i32;
            for x in x_start..=x_end {
                put(rgba, w, h, x, y, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bareweb_dom::{apply_styles_for_viewport, parse_html};

    #[test]
    fn rasterize_rect_and_circle() {
        let html = r##"<svg id="i" width="20" height="20" viewBox="0 0 20 20">
            <rect x="0" y="0" width="20" height="20" fill="#ff0000"/>
            <circle cx="10" cy="10" r="4" fill="#0000ff"/>
        </svg>"##;
        let mut doc = parse_html(html);
        apply_styles_for_viewport(&mut doc, &[], 200.0);
        let id = doc.query_selector("#i").unwrap();
        let img = rasterize_svg(&doc, id, Some(20), Some(20)).expect("svg");
        assert_eq!((img.width, img.height), (20, 20));
        let center = ((10 * 20 + 10) * 4) as usize;
        assert!(img.rgba[center + 2] > 200, "center should be blue, px={:?}", &img.rgba[center..center+4]);
        let corner = 0usize;
        assert!(img.rgba[corner] > 200 && img.rgba[corner + 2] < 40, "corner should stay red");
    }
}
