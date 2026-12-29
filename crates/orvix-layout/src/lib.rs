//! Minimal CPU-only layout engine, RGBA8 software framebuffer with built-in
//! 8x16 ASCII bitmap font, hit-testing, and zero-dependency PNG/PPM encoders.

pub mod font;
pub mod framebuffer;
mod grid;
pub mod image;
pub mod layout;
pub mod metrics;
mod svg;
mod table;
#[cfg(feature = "visual")]
pub mod visual;

pub use font::{glyph, FALLBACK_GLYPH, GLYPH_HEIGHT, GLYPH_WIDTH};
pub use framebuffer::{draw_chrome_bar, Framebuffer, CHROME_BAR_HEIGHT};
pub use image::{decode_image_bytes, DecodedImage, ImageStore};
pub use layout::{
    layout_document, layout_document_with_images, render_layout, DisplayList, HitRegion, LayoutBox,
    LayoutResult, RenderCommand, StickyLayer,
};

#[cfg(test)]
mod tests {
    use super::*;
    use orvix_dom::{parse_html, Color};

    use crate::framebuffer::{crc32, zlib_decompress};

    fn parse_and_style(html: &str) -> orvix_dom::Document {
        parse_and_style_viewport(html, 1024.0)
    }

    fn parse_and_style_viewport(html: &str, viewport_w: f32) -> orvix_dom::Document {
        parse_and_style_sheets(html, &[], viewport_w)
    }

    fn parse_and_style_sheets(
        html: &str,
        sheets: &[&str],
        viewport_w: f32,
    ) -> orvix_dom::Document {
        let mut doc = parse_html(html);
        orvix_dom::apply_styles_for_viewport(&mut doc, sheets, viewport_w);
        doc
    }

    fn text_commands(layout: &LayoutResult) -> Vec<(i32, i32, &str, u32, bool, bool)> {
        layout
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                RenderCommand::DrawText {
                    x,
                    y,
                    text,
                    scale,
                    bold,
                    underline,
                    ..
                } => Some((*x, *y, text.as_str(), *scale, *bold, *underline)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn font_covers_printable_ascii_and_fallback() {
        assert!(font::glyph(' ').iter().all(|&b| b == 0));
        for code in 33u8..=126u8 {
            let ch = code as char;
            let g = font::glyph(ch);
            assert!(
                g.iter().any(|&b| b != 0),
                "glyph for ASCII {} ('{}') should not be blank",
                code,
                ch
            );
        }
        assert_eq!(font::glyph('é'), &FALLBACK_GLYPH);
        assert_eq!(font::glyph('\u{1F600}'), &FALLBACK_GLYPH);
    }

    #[test]
    fn framebuffer_alpha_blending_and_bounds_safety() {
        let mut fb = Framebuffer::new(10, 10);
        fb.clear(Color { r: 200, g: 100, b: 0, a: 255 });

        // Transparent pixel must be a no-op.
        fb.set_pixel(2, 2, Color { r: 0, g: 0, b: 255, a: 0 });
        assert_eq!(fb.get_pixel(2, 2), Some(Color { r: 200, g: 100, b: 0, a: 255 }));

        // Semi-transparent blue (~50%) over opaque orange (200, 100, 0).
        fb.set_pixel(3, 3, Color { r: 0, g: 0, b: 255, a: 128 });
        let p = fb.get_pixel(3, 3).unwrap();
        assert_eq!(p.a, 255);
        assert!((98..=102).contains(&p.r), "unexpected r={}", p.r);
        assert!((48..=52).contains(&p.g), "unexpected g={}", p.g);
        assert!((126..=130).contains(&p.b), "unexpected b={}", p.b);

        // Out-of-bounds and extreme coordinates must never panic.
        fb.set_pixel(-5, 0, Color { r: 255, g: 0, b: 0, a: 255 });
        fb.set_pixel(10, 10, Color { r: 255, g: 0, b: 0, a: 255 });
        fb.fill_rect(-100, -100, 50, 50, Color { r: 1, g: 2, b: 3, a: 255 });
        fb.fill_rect(i32::MAX - 2, i32::MAX - 2, 100, 100, Color { r: 1, g: 2, b: 3, a: 255 });
        fb.draw_rect_outline(-2, -2, 20, 20, Color { r: 50, g: 50, b: 50, a: 255 });
        fb.draw_line(-10, -10, 25, 25, Color { r: 0, g: 255, b: 0, a: 255 });
        fb.draw_text(-4, -2, "Hello\nWorld", Color { r: 0, g: 0, b: 0, a: 255 }, 2);
        assert_eq!(fb.get_pixel(-1, 0), None);
        assert_eq!(fb.get_pixel(10, 0), None);
    }

    #[test]
    fn framebuffer_primitives_and_chrome_bar() {
        let mut fb = Framebuffer::new(320, 80);
        fb.clear(Color { r: 255, g: 255, b: 255, a: 255 });
        fb.draw_rect_outline(10, 40, 20, 10, Color { r: 0, g: 0, b: 0, a: 255 });
        assert_eq!(fb.get_pixel(10, 40), Some(Color { r: 0, g: 0, b: 0, a: 255 }));
        assert_eq!(fb.get_pixel(29, 49), Some(Color { r: 0, g: 0, b: 0, a: 255 }));
        // Interior stays white.
        assert_eq!(fb.get_pixel(15, 45), Some(Color { r: 255, g: 255, b: 255, a: 255 }));

        draw_chrome_bar(&mut fb, "https://example.org/very/long/path/page.html", "200 OK", 4);
        // Divider line at bottom of chrome bar should be darker than white.
        let div = fb.get_pixel(10, CHROME_BAR_HEIGHT as i32 - 1).unwrap();
        assert!(div.r < 220);
        // Shield badge area on right should have green-ish fill.
        let badge = fb.get_pixel(300, 7).unwrap();
        assert!(badge.g > badge.r && badge.g > badge.b);
    }

    #[test]
    fn ppm_output_is_valid_p6() {
        let mut fb = Framebuffer::new(2, 2);
        fb.set_pixel(0, 0, Color { r: 255, g: 0, b: 0, a: 255 });
        fb.set_pixel(1, 0, Color { r: 0, g: 255, b: 0, a: 255 });
        fb.set_pixel(0, 1, Color { r: 0, g: 0, b: 255, a: 255 });
        fb.set_pixel(1, 1, Color { r: 10, g: 20, b: 30, a: 128 });

        let ppm = fb.to_ppm();
        let header = b"P6\n2 2\n255\n";
        assert!(ppm.starts_with(header));
        assert_eq!(ppm.len(), header.len() + 2 * 2 * 3);
        assert_eq!(&ppm[header.len()..header.len() + 9], &[255, 0, 0, 0, 255, 0, 0, 0, 255]);
    }

    fn verify_png_structure(png: &[u8], expected_w: u32, expected_h: u32, expected_rgba: &[u8]) {
        const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
        assert!(png.len() > 8, "PNG too short");
        assert_eq!(&png[..8], &SIG, "invalid PNG signature");

        let mut pos = 8usize;
        let mut seen_ihdr = false;
        let mut seen_iend = false;
        let mut idat_bytes = Vec::new();

        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let ctype = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let stored_crc =
                u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let mut crc_input = Vec::with_capacity(4 + len);
            crc_input.extend_from_slice(ctype);
            crc_input.extend_from_slice(data);
            let calc_crc = crc32(&crc_input);
            assert_eq!(
                stored_crc,
                calc_crc,
                "CRC32 mismatch on chunk {}",
                String::from_utf8_lossy(ctype)
            );

            match ctype {
                b"IHDR" => {
                    assert_eq!(len, 13);
                    assert_eq!(u32::from_be_bytes(data[0..4].try_into().unwrap()), expected_w);
                    assert_eq!(u32::from_be_bytes(data[4..8].try_into().unwrap()), expected_h);
                    assert_eq!(data[8], 8); // 8-bit depth
                    assert_eq!(data[9], 6); // RGBA color type
                    assert_eq!(data[10], 0); // deflate
                    assert_eq!(data[11], 0); // filter method 0
                    assert_eq!(data[12], 0); // non-interlaced
                    seen_ihdr = true;
                }
                b"IDAT" => {
                    idat_bytes.extend_from_slice(data);
                }
                b"IEND" => {
                    assert_eq!(len, 0);
                    seen_iend = true;
                }
                _ => {}
            }
            pos += 12 + len;
        }

        assert!(seen_ihdr, "missing IHDR");
        assert!(seen_iend, "missing IEND");
        assert_eq!(pos, png.len(), "trailing bytes after IEND");

        // zlib stream: CMF method 8, 32K window, header checksum valid.
        assert!(idat_bytes.len() >= 6);
        assert_eq!(idat_bytes[0] & 0x0f, 8, "zlib compression method must be deflate");
        assert_eq!(
            ((idat_bytes[0] as u16) * 256 + idat_bytes[1] as u16) % 31,
            0,
            "invalid zlib header checksum"
        );

        let row_bytes = (expected_w as usize) * 4;
        let raw_len = (expected_h as usize) * (1 + row_bytes);
        let raw = zlib_decompress(&idat_bytes, raw_len);
        assert_eq!(raw.len(), raw_len);

        // Reconstruct Sub-filtered scanlines and compare with the source framebuffer.
        for y in 0..(expected_h as usize) {
            let row_off = y * (1 + row_bytes);
            assert_eq!(raw[row_off], 1, "expected filter type Sub");
            let filtered = &raw[row_off + 1..row_off + 1 + row_bytes];
            let mut recon = vec![0u8; row_bytes];
            for i in 0..row_bytes {
                let left = if i >= 4 { recon[i - 4] } else { 0 };
                recon[i] = filtered[i].wrapping_add(left);
            }
            assert_eq!(
                recon,
                expected_rgba[y * row_bytes..(y + 1) * row_bytes],
                "scanline {y} mismatch after Sub unfilter"
            );
        }
    }

    #[test]
    fn png_encoder_small_and_multiblock_valid() {
        // Small image (single DEFLATE block)
        let mut fb = Framebuffer::new(3, 2);
        fb.clear(Color { r: 12, g: 34, b: 56, a: 255 });
        fb.set_pixel(1, 1, Color { r: 250, g: 240, b: 230, a: 255 });
        let png = fb.to_png();
        verify_png_structure(&png, 3, 2, &fb.pixels);

        // Larger image: compressed PNG must stay far smaller than the raw framebuffer.
        let mut big = Framebuffer::new(200, 100);
        big.fill_rect(10, 10, 80, 40, Color { r: 99, g: 150, b: 210, a: 255 });
        let big_png = big.to_png();
        verify_png_structure(&big_png, 200, 100, &big.pixels);
        assert!(
            big_png.len() < big.pixels.len() / 2,
            "compressed PNG should be much smaller than raw RGBA, got {} vs {}",
            big_png.len(),
            big.pixels.len()
        );
    }

    #[test]
    fn layout_word_wraps_on_word_boundaries() {
        let doc = parse_and_style("<p>alpha beta gamma delta epsilon</p>");
        // Narrow viewport so words must wrap across multiple lines.
        let layout = layout_document(&doc, 100, 200);
        let texts = text_commands(&layout);
        assert!(texts.len() >= 4, "expected words to wrap, got {:?}", texts);

        let distinct_ys: std::collections::BTreeSet<i32> = texts.iter().map(|t| t.1).collect();
        assert!(
            distinct_ys.len() >= 2,
            "expected multiple wrapped lines, got ys={:?}",
            distinct_ys
        );
        // Every word should stay within viewport width.
        for (x, _y, text, scale, bold, _) in texts {
            let spec = crate::metrics::FontSpec {
                font_size: 16.0 * scale as f32,
                family: orvix_dom::FontFamily::SansSerif,
                bold,
                scale,
            };
            let w = crate::metrics::text_width(text, spec);
            assert!(x + w <= 100, "word '{}' overflowed viewport: x={} w={}", text, x, w);
        }
    }

    #[test]
    fn layout_skips_display_none_and_non_visual_elements() {
        let html = r#"
            <html>
              <head><title>HiddenTitle</title><style>.hide { display: none; }</style></head>
              <body>
                <script>var secret = "NOPE";</script>
                <p class="hide">InvisibleClass</p>
                <div style="display: none;"><span>InvisibleInline</span></div>
                <p>VisibleText</p>
              </body>
            </html>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 600, 400);
        let joined: String = text_commands(&layout)
            .into_iter()
            .map(|t| t.2)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("VisibleText"));
        assert!(!joined.contains("HiddenTitle"));
        assert!(!joined.contains("secret"));
        assert!(!joined.contains("NOPE"));
        assert!(!joined.contains("InvisibleClass"));
        assert!(!joined.contains("InvisibleInline"));
    }

    #[test]
    fn layout_headings_links_lists_hr_and_hit_testing() {
        let html = r#"
            <h1>Heading</h1>
            <p>Go to <a href="/next">NextPage</a> now.</p>
            <ul><li>First</li><li>Second</li></ul>
            <hr>
            <input type="text" value="hello">
            <input type="hidden" value="secret">
            <button>Submit</button>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 640, 480);
        let texts = text_commands(&layout);

        // h1 should be rendered at scale >= 2
        let h1 = texts.iter().find(|t| t.2 == "Heading").expect("missing Heading");
        assert!(h1.3 >= 2, "expected scaled heading, got scale={}", h1.3);

        // Link should be underlined and hit-testable back to the <a> DOM node
        let link = texts.iter().find(|t| t.2 == "NextPage").expect("missing NextPage");
        assert!(link.5, "link should be underlined");
        let link_node = layout
            .hit_test(link.0 + 2, link.1 + 4, 0)
            .expect("expected hit region on link");
        assert_eq!(doc.tag(link_node), Some("a"));

        // With scroll_y applied, hit_test at adjusted viewport y resolves to the same node.
        assert_eq!(layout.hit_test(link.0 + 2, link.1 + 4 - 20, 20), Some(link_node));

        // Horizontal rule emitted a DrawLine command
        assert!(layout
            .commands
            .iter()
            .any(|c| matches!(c, RenderCommand::DrawLine { .. })));

        // Hidden input is excluded; text input and button have HitRegions
        assert!(!texts.iter().any(|t| t.2 == "secret"));
        assert!(layout.hits.iter().any(|h| doc.tag(h.node_id) == Some("input")));
        assert!(layout.hits.iter().any(|h| doc.tag(h.node_id) == Some("button")));

        // Rasterize and confirm non-blank output
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        assert_eq!(fb.width, 640);
        assert_eq!(fb.height, 480);
        let non_white = fb.pixels.chunks_exact(4).any(|p| p[0] != 255 || p[1] != 255 || p[2] != 255);
        assert!(non_white, "rendered framebuffer should contain drawn pixels");
    }

    #[test]
    fn layout_forms_preformatted_backgrounds_and_img_placeholder() {
        let html = r#"
            <div style="background: #eeeeee; padding: 8px; margin-top: 10px;">
              <pre>line1
line2</pre>
              <textarea placeholder="notes">hi</textarea>
              <select><option>One</option><option selected>Two</option></select>
              <input type="checkbox" checked>
              <img alt="logo">
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 400);
        let texts = text_commands(&layout);

        // Preformatted lines keep separate vertical positions.
        let l1 = texts.iter().find(|t| t.2 == "line1").expect("missing line1");
        let l2 = texts.iter().find(|t| t.2 == "line2").expect("missing line2");
        assert!(l2.1 > l1.1, "expected pre lines on separate rows");

        // Select shows selected option, img shows alt placeholder.
        assert!(texts.iter().any(|t| t.2 == "Two"));
        assert!(texts.iter().any(|t| t.2 == "[img: logo]"));

        // Textarea, select, and checkbox all emit hit regions.
        assert!(layout.hits.iter().any(|h| doc.tag(h.node_id) == Some("textarea")));
        assert!(layout.hits.iter().any(|h| doc.tag(h.node_id) == Some("select")));
        assert!(layout.hits.iter().any(|h| doc.tag(h.node_id) == Some("input")));

        // Div background FillRect is emitted with expected gray color.
        assert!(layout.commands.iter().any(|c| matches!(
            c,
            RenderCommand::FillRect { color, h, .. }
            if *color == Color { r: 0xee, g: 0xee, b: 0xee, a: 255 } && *h > 20
        )));
    }

    #[test]
    fn layout_breaks_oversized_word_and_scrolls() {
        let long_word = "abcdefghij".repeat(4); // 40 chars = 320px at scale 1
        let html = format!("<p>{}</p>", long_word);
        let doc = parse_and_style(&html);
        let layout = layout_document(&doc, 100, 60);
        let texts = text_commands(&layout);
        assert!(texts.len() >= 2, "expected oversized word to split across lines");
        assert!(layout.content_height > 60, "content should exceed short viewport");

        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb_top = render_layout(&layout, 0, bg);
        let fb_scrolled = render_layout(&layout, 30, bg);
        assert_ne!(fb_top.pixels, fb_scrolled.pixels, "scrolling should change framebuffer");
    }

    fn box_by_id<'a>(doc: &orvix_dom::Document, layout: &'a LayoutResult, id: &str) -> &'a LayoutBox {
        let node = doc
            .query_selector(&format!("#{}", id))
            .unwrap_or_else(|| panic!("missing #{}", id));
        layout
            .boxes
            .iter()
            .rev()
            .find(|b| b.node_id == node)
            .unwrap_or_else(|| panic!("missing layout box for #{}", id))
    }

    #[test]
    fn flex_row_places_items_horizontally() {
        let html = r#"
            <div id="row" style="display:flex; width:300px;">
              <div id="a" style="width:40px; height:20px; background:#f00;"></div>
              <div id="b" style="width:50px; height:20px; background:#0f0;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        assert!(b.x > a.x, "row items should sit left-to-right: a={:?} b={:?}", a, b);
        assert_eq!(a.y, b.y, "row items should share a cross-axis origin");
        assert_eq!(a.width, 40);
        assert_eq!(b.width, 50);
    }

    #[test]
    fn flex_column_places_items_vertically() {
        let html = r#"
            <div id="col" style="display:flex; flex-direction:column; width:200px;">
              <div id="a" style="width:40px; height:18px;"></div>
              <div id="b" style="width:40px; height:22px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        assert!(b.y > a.y, "column items should stack top-to-bottom: a={:?} b={:?}", a, b);
        assert_eq!(a.x, b.x);
    }

    #[test]
    fn flex_wrap_and_gap() {
        let html = r#"
            <div id="row" style="display:flex; flex-wrap:wrap; width:120px; column-gap:10px; row-gap:8px;">
              <div id="a" style="width:50px; height:16px;"></div>
              <div id="b" style="width:50px; height:16px;"></div>
              <div id="c" style="width:50px; height:16px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 300);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        let c = box_by_id(&doc, &layout, "c");
        assert_eq!(b.x, a.x + a.width + 10, "column-gap should separate row items");
        assert!(c.y >= a.y + a.height + 8, "wrapped item should move to the next line: c={:?} a={:?}", c, a);
        assert_eq!(c.x, a.x);
    }

    #[test]
    fn flex_justify_content_and_align_items() {
        let html = r#"
            <div id="row" style="display:flex; justify-content:center; align-items:center; width:200px; height:80px;">
              <div id="a" style="width:40px; height:20px;"></div>
              <div id="b" style="width:40px; height:20px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let row = box_by_id(&doc, &layout, "row");
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        let group_left = a.x;
        let group_right = b.x + b.width;
        let row_inner_left = row.x;
        let row_inner_right = row.x + row.width;
        let left_gap = group_left - row_inner_left;
        let right_gap = row_inner_right - group_right;
        assert!(
            (left_gap - right_gap).abs() <= 2,
            "justify-content:center should balance leftover space: left={} right={}",
            left_gap,
            right_gap
        );
        let row_mid = row.y + row.height / 2;
        let a_mid = a.y + a.height / 2;
        assert!(
            (row_mid - a_mid).abs() <= 4,
            "align-items:center should vertically center items: row_mid={} a_mid={}",
            row_mid,
            a_mid
        );
    }

    #[test]
    fn flex_grow_distributes_free_space() {
        let html = r#"
            <div id="row" style="display:flex; width:300px;">
              <div id="a" style="flex-grow:1; flex-basis:0; height:16px;"></div>
              <div id="b" style="flex-grow:2; flex-basis:0; height:16px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        assert!(a.width > 50, "flex-grow:1 should expand: {:?}", a);
        assert!(
            (b.width as f32 / a.width as f32 - 2.0).abs() < 0.25,
            "flex-grow 1:2 should split free space ~1:2, got {} and {}",
            a.width,
            b.width
        );
        assert!(b.x >= a.x + a.width);
    }

    #[cfg(feature = "visual")]
    #[test]
    fn visual_fonts_are_antialiased_and_scale_with_size() {
        assert!(
            crate::metrics::using_visual_fonts(),
            "visual feature should load a system font"
        );
        let small = parse_and_style(r#"<p style="font-size:16px;">Hello visual</p>"#);
        let large = parse_and_style(r#"<p style="font-size:32px;">Hello visual</p>"#);
        let small_layout = layout_document(&small, 400, 200);
        let large_layout = layout_document(&large, 400, 200);
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb_small = render_layout(&small_layout, 0, bg);
        let fb_large = render_layout(&large_layout, 0, bg);

        let grayish = |fb: &Framebuffer| {
            fb.pixels.chunks_exact(4).any(|p| {
                let (r, g, b) = (p[0], p[1], p[2]);
                r == g && g == b && r > 0 && r < 255
            })
        };
        assert!(
            grayish(&fb_small) || grayish(&fb_large),
            "FreeType output should contain anti-aliased gray pixels"
        );

        let ink = |fb: &Framebuffer| {
            fb.pixels
                .chunks_exact(4)
                .filter(|p| p[0] < 250 || p[1] < 250 || p[2] < 250)
                .count()
        };
        assert!(
            ink(&fb_large) > ink(&fb_small),
            "larger font-size should paint more ink: small={} large={}",
            ink(&fb_small),
            ink(&fb_large)
        );

        let small_h = small_layout
            .commands
            .iter()
            .find_map(|c| match c {
                RenderCommand::DrawText { font_size, .. } => Some(*font_size),
                _ => None,
            })
            .unwrap();
        assert!((small_h - 16.0).abs() < 0.1);
    }

    #[cfg(feature = "visual")]
    #[test]
    fn visual_decodes_and_blits_png_and_jpeg() {
        let mut src = Framebuffer::new(4, 3);
        src.clear(Color { r: 255, g: 0, b: 0, a: 255 });
        src.set_pixel(1, 1, Color { r: 0, g: 0, b: 255, a: 255 });
        let png = src.to_png();
        let decoded = decode_image_bytes(&png).expect("PNG fixture should decode");
        assert_eq!((decoded.width, decoded.height), (4, 3));
        assert_eq!(&decoded.rgba[0..4], &[255, 0, 0, 255]);

        // 2x2 JPEG fixture (red with one blue pixel).
        let jpeg: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00,
            0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02,
            0x03, 0x02, 0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05,
            0x05, 0x04, 0x04, 0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B,
            0x0A, 0x0B, 0x0B, 0x0D, 0x0E, 0x12, 0x10, 0x0D, 0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10,
            0x16, 0x10, 0x11, 0x13, 0x14, 0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14,
            0x18, 0x12, 0x14, 0x15, 0x14, 0xFF, 0xDB, 0x00, 0x43, 0x01, 0x03, 0x04, 0x04, 0x05,
            0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14, 0x0D, 0x0B, 0x0D, 0x14, 0x14, 0x14, 0x14,
            0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
            0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
            0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
            0x14, 0x14, 0x14, 0x14, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x02, 0x03,
            0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xFF, 0xC4, 0x00, 0x1F, 0x00,
            0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B,
            0xFF, 0xC4, 0x00, 0xB5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05,
            0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05,
            0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81,
            0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62,
            0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29,
            0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
            0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66,
            0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84,
            0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99,
            0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5,
            0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA,
            0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5,
            0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9,
            0xFA, 0xFF, 0xC4, 0x00, 0x1F, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
            0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05,
            0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5, 0x11, 0x00, 0x02, 0x01,
            0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77, 0x00,
            0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61,
            0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23,
            0x33, 0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1,
            0x17, 0x18, 0x19, 0x1A, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39,
            0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57,
            0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75,
            0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A,
            0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6,
            0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2,
            0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7,
            0xD8, 0xD9, 0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3,
            0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00,
            0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00, 0xF8, 0x53, 0x5D, 0xD7, 0x75, 0x28, 0x75,
            0xBD, 0x42, 0x38, 0xF5, 0x0B, 0xA4, 0x45, 0xB8, 0x91, 0x55, 0x56, 0x66, 0x00, 0x00,
            0xC7, 0x00, 0x0C, 0xD1, 0x45, 0x15, 0xFB, 0x16, 0x03, 0xFD, 0xD2, 0x8F, 0xF8, 0x63,
            0xF9, 0x23, 0xFA, 0x6B, 0x1B, 0xFE, 0xF5, 0x57, 0xFC, 0x4F, 0xF3, 0x67, 0xFF, 0xD9,
        ];
        let jpeg_img = decode_image_bytes(jpeg).expect("JPEG fixture should decode");
        assert_eq!((jpeg_img.width, jpeg_img.height), (2, 2));

        let html = r#"<img id="pic" alt="dot" width="8" height="6">"#;
        let doc = parse_and_style(html);
        let img_id = doc.query_selector("#pic").unwrap();
        let mut store = ImageStore::new();
        store.insert(img_id, decoded);
        let layout = layout_document_with_images(&doc, 200, 120, &store);
        assert!(layout.commands.iter().any(|c| matches!(
            c,
            RenderCommand::BlitImage { w, h, .. } if *w == 8 && *h == 6
        )));
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let red = fb.pixels.chunks_exact(4).any(|p| p[0] > 200 && p[1] < 40 && p[2] < 40);
        assert!(red, "decoded PNG should blit red pixels into the screenshot");
        let texts: String = text_commands(&layout).into_iter().map(|t| t.2).collect();
        assert!(!texts.contains("[img:"), "successful decode should skip the alt placeholder");
    }

    #[cfg(feature = "visual")]
    #[test]
    fn visual_webp_decode_is_optional_and_never_breaks_build() {
        // Minimal 1x1 lossy WebP (red pixel). Decoding succeeds only when libwebp
        // was available at build time; otherwise the decoder returns None.
        let webp: &[u8] = &[
            0x52, 0x49, 0x46, 0x46, 0x24, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50,
            0x38, 0x20, 0x18, 0x00, 0x00, 0x00, 0x30, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x01, 0x00,
            0x01, 0x00, 0x02, 0x00, 0x34, 0x25, 0xa4, 0x00, 0x03, 0x70, 0x00, 0xfe, 0xfb, 0x94,
            0x00, 0x00,
        ];
        match decode_image_bytes(webp) {
            Some(img) => {
                assert_eq!((img.width, img.height), (1, 1));
                assert!(img.rgba.len() >= 4);
            }
            None => {
                assert!(
                    !crate::visual::webp_available(),
                    "valid WebP bytes should decode when libwebp is linked"
                );
            }
        }
    }

    #[test]
    fn table_cells_in_a_row_align_horizontally() {
        let html = r#"
            <table id="t" cellpadding="0" cellspacing="0" border="0">
              <tr>
                <td id="a">Alpha</td>
                <td id="b">Bravo</td>
                <td id="c">Charlie</td>
              </tr>
            </table>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 640, 240);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        let c = box_by_id(&doc, &layout, "c");
        assert_eq!(a.y, b.y, "row cells should share a top edge: a={:?} b={:?}", a, b);
        assert_eq!(b.y, c.y, "row cells should share a top edge: b={:?} c={:?}", b, c);
        assert!(b.x > a.x, "cells should sit left-to-right: a={:?} b={:?}", a, b);
        assert!(c.x > b.x, "cells should sit left-to-right: b={:?} c={:?}", b, c);
        assert!(a.width > 0 && b.width > 0 && c.width > 0);
        assert!(
            a.width < 200 && b.width < 200,
            "short cells should stay content-sized rather than splitting the table equally: a={} b={} c={}",
            a.width,
            b.width,
            c.width
        );
    }

    #[test]
    fn table_colspan_cellpadding_and_spacing() {
        let html = r#"
            <table id="t" cellpadding="6" cellspacing="8" width="300">
              <tr>
                <td id="span" colspan="2">Wide</td>
              </tr>
              <tr>
                <td id="left">L</td>
                <td id="right">R</td>
              </tr>
            </table>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let span = box_by_id(&doc, &layout, "span");
        let left = box_by_id(&doc, &layout, "left");
        let right = box_by_id(&doc, &layout, "right");
        assert!(
            span.width >= left.width + right.width,
            "colspan=2 should cover both columns: span={:?} left={:?} right={:?}",
            span,
            left,
            right
        );
        assert!(right.x >= left.x + left.width, "cellspacing should separate columns");
        assert!(left.y > span.y, "second row should sit below the colspan row");
        assert!(left.width > 12, "cellpadding should contribute to cell width: {:?}", left);
    }

    #[test]
    fn table_percentage_and_fixed_widths() {
        let html = r#"
            <table id="pct" width="50%" cellpadding="0" cellspacing="0">
              <tr><td id="p1">One</td><td id="p2">Two</td></tr>
            </table>
            <table id="fixed" width="240" cellpadding="0" cellspacing="0">
              <tr>
                <td id="f1" width="80">A</td>
                <td id="f2" width="160">B</td>
              </tr>
            </table>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 500, 300);
        let pct = box_by_id(&doc, &layout, "pct");
        let fixed = box_by_id(&doc, &layout, "fixed");
        let f1 = box_by_id(&doc, &layout, "f1");
        let f2 = box_by_id(&doc, &layout, "f2");
        // Viewport content width is less than 500 because of page padding; 50% should be near half.
        assert!(
            pct.width > 180 && pct.width < 280,
            "percentage table width should resolve against the containing block, got {}",
            pct.width
        );
        assert_eq!(fixed.width, 240);
        assert!(f2.x > f1.x);
        assert!(
            (f1.width as i32 - 80).abs() <= 24,
            "fixed first column should honor width=80, got {}",
            f1.width
        );
        assert!(
            f2.width > f1.width,
            "second fixed column should be wider: f1={} f2={}",
            f1.width,
            f2.width
        );
    }

    #[test]
    fn nested_hn_style_table_keeps_story_rows_horizontal() {
        let html = r##"
            <center>
            <table id="hnmain" border="0" cellpadding="0" cellspacing="0" width="85%" bgcolor="#f6f6ef">
              <tr><td bgcolor="#ff6600">
                <table border="0" cellpadding="0" cellspacing="0" width="100%">
                  <tr>
                    <td style="width:18px;padding-right:4px">
                      <img src="y18.svg" width="18" height="18" alt="">
                    </td>
                    <td>Hacker News</td>
                    <td align="right">login</td>
                  </tr>
                </table>
              </td></tr>
              <tr style="height:10px"></tr>
              <tr><td>
                <table border="0" cellpadding="0" cellspacing="0">
                  <tr>
                    <td id="rank" align="right" valign="top">1.</td>
                    <td id="vote" valign="top">^</td>
                    <td id="title">Example story title for layout</td>
                  </tr>
                  <tr>
                    <td colspan="2"></td>
                    <td id="sub">128 points by user</td>
                  </tr>
                </table>
              </td></tr>
            </table>
            </center>
        "##;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 1024, 720);
        let rank = box_by_id(&doc, &layout, "rank");
        let vote = box_by_id(&doc, &layout, "vote");
        let title = box_by_id(&doc, &layout, "title");
        let sub = box_by_id(&doc, &layout, "sub");
        assert_eq!(rank.y, vote.y);
        assert_eq!(vote.y, title.y);
        assert!(vote.x > rank.x);
        assert!(title.x > vote.x);
        assert!(
            rank.width < title.width && vote.width < title.width,
            "rank/vote columns should stay narrower than the title: rank={} vote={} title={}",
            rank.width,
            vote.width,
            title.width
        );
        assert!(sub.y > title.y, "subtext should sit on the following row");
        assert!(
            sub.x >= title.x - 2,
            "subtext should align under the title column, sub={:?} title={:?}",
            sub,
            title
        );
        let texts: String = text_commands(&layout).into_iter().map(|t| t.2).collect::<Vec<_>>().join(" ");
        assert!(texts.contains("Hacker") && texts.contains("News"), "texts={}", texts);
        assert!(
            texts.contains("Example") && texts.contains("story") && texts.contains("title"),
            "texts={}",
            texts
        );
        assert!(
            !texts.contains("[img:"),
            "tiny SVG logo should not become a large placeholder, texts={}",
            texts
        );
        let hn = box_by_id(&doc, &layout, "hnmain");
        assert!(hn.width > 700 && hn.width < 950, "85% table width, got {}", hn.width);
    }

    #[test]
    fn table_header_body_footer_groups() {
        let html = r#"
            <table id="t" cellpadding="2" cellspacing="0" border="1">
              <thead><tr><th id="h1">Name</th><th id="h2">Value</th></tr></thead>
              <tbody><tr><td id="b1">Alpha</td><td id="b2">1</td></tr></tbody>
              <tfoot><tr><td id="f1">Total</td><td id="f2">1</td></tr></tfoot>
            </table>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 480, 240);
        let h1 = box_by_id(&doc, &layout, "h1");
        let h2 = box_by_id(&doc, &layout, "h2");
        let b1 = box_by_id(&doc, &layout, "b1");
        let f1 = box_by_id(&doc, &layout, "f1");
        assert_eq!(h1.y, h2.y);
        assert!(h2.x > h1.x);
        assert!(b1.y > h1.y);
        assert!(f1.y > b1.y, "footer should follow body: f1={:?} b1={:?}", f1, b1);
        assert_eq!(h1.x, b1.x);
    }

    #[test]
    fn hidden_visibility_and_collapsed_boxes_are_skipped() {
        let html = r#"
            <p>KeepMe</p>
            <div hidden>HiddenAttr</div>
            <div style="display:none">DisplayNone</div>
            <div style="visibility:hidden">VisHidden</div>
            <div style="width:0;height:0;overflow:hidden">Collapsed</div>
            <p>AfterHidden</p>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 500, 240);
        let joined: String = text_commands(&layout)
            .into_iter()
            .map(|t| t.2)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("KeepMe"));
        assert!(joined.contains("AfterHidden"));
        assert!(!joined.contains("HiddenAttr"));
        assert!(!joined.contains("DisplayNone"));
        assert!(!joined.contains("VisHidden"));
        assert!(!joined.contains("Collapsed"));
    }

    #[test]
    fn tiny_svg_and_spacer_images_do_not_use_large_placeholders() {
        let html = r#"
            <p>Before</p>
            <img src="y18.svg" width="18" height="18" alt="logo">
            <img src="pixel.gif" width="1" height="1" alt="">
            <img alt="logo">
            <p>After</p>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let texts: Vec<&str> = text_commands(&layout).into_iter().map(|t| t.2).collect();
        assert!(texts.iter().any(|t| *t == "Before"));
        assert!(texts.iter().any(|t| *t == "After"));
        assert!(texts.iter().any(|t| *t == "[img: logo]"));
        assert!(
            !texts.iter().any(|t| t.contains("[img: logo]") && t.len() > 12),
            "unexpected placeholder text: {:?}",
            texts
        );
        let svg_box = layout.boxes.iter().find(|b| {
            doc.tag(b.node_id) == Some("img") && b.width == 18 && b.height == 18
        });
        assert!(svg_box.is_some(), "18x18 SVG should occupy a compact box, boxes={:?}", layout.boxes);
    }

    #[test]
    fn float_right_sidebar_does_not_force_following_block_below_when_space_remains() {
        let html = r#"
            <div id="wrap" style="width:300px;">
              <div id="side" style="float:right; width:80px; height:40px; background:#ccc;">Side</div>
              <p id="main">Main content beside the sidebar.</p>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let side = box_by_id(&doc, &layout, "side");
        let main = box_by_id(&doc, &layout, "main");
        assert!(side.x > main.x, "float:right should sit to the right of in-flow content: side={:?} main={:?}", side, main);
        assert!(
            main.y < side.y + side.height,
            "main content should start beside the float rather than fully below it: side={:?} main={:?}",
            side,
            main
        );
    }

    #[test]
    fn visually_hidden_screen_reader_text_does_not_paint_vertical_skip_link() {
        let html = r##"
            <style>
              .screen-reader-text {
                clip: rect(1px, 1px, 1px, 1px);
                clip-path: inset(50%);
                height: 1px;
                width: 1px;
                overflow: hidden;
                position: absolute;
                word-wrap: normal !important;
              }
            </style>
            <a class="skip-link screen-reader-text" href="#content" style="display:block">Skip to content</a>
            <p id="visible">Visible home copy</p>
        "##;
        let doc = parse_and_style_viewport(html, 1280.0);
        let layout = layout_document(&doc, 1280, 720);
        let texts: Vec<&str> = text_commands(&layout).into_iter().map(|t| t.2).collect();
        let joined = texts.join(" ");
        assert!(
            joined.contains("Visible"),
            "visible copy should still paint, texts={:?}",
            texts
        );
        assert!(
            !joined.to_ascii_lowercase().contains("skip"),
            "screen-reader skip link must not paint visible text, texts={:?}",
            texts
        );
        let skip_ys: Vec<i32> = text_commands(&layout)
            .into_iter()
            .filter(|t| t.2.len() == 1 && "Skip to content".contains(t.2))
            .map(|t| t.1)
            .collect();
        assert!(
            skip_ys.len() < 4,
            "skip link must not wrap one character per line, ys={:?}",
            skip_ys
        );
    }

    #[test]
    fn wordpress_bootstrap_nav_and_two_column_layout_at_desktop() {
        let html = r#"
            <style>
              .main-navigation { display:block; text-align:center; width:100%; }
              .site-header-menu { display:none; }
              .sf-menu, .sf-menu * { margin:0; padding:0; list-style:none; }
              .sf-menu > li { display:inline-block; }
              .sf-menu a { display:block; }
              .row { display:flex; flex-wrap:wrap; }
              .col-side, .col-main { flex: 0 0 100%; max-width: 100%; }
              @media (min-width: 992px) {
                .site-header-menu { display:block; }
                .col-side { flex: 0 0 37.5%; max-width: 37.5%; }
                .col-main { flex: 0 0 62.5%; max-width: 62.5%; }
              }
            </style>
            <header>
              <nav class="main-navigation">
                <div class="site-header-menu">
                  <ul id="menu" class="sf-menu">
                    <li id="nav-schedule"><a href="/schedule">Schedule</a></li>
                    <li id="nav-shows"><a href="/shows">Shows</a></li>
                    <li id="nav-pack"><a href="/xdcc">Packlist</a></li>
                    <li id="nav-rss"><a href="/rss">RSS</a></li>
                  </ul>
                </div>
              </nav>
            </header>
            <div class="row">
              <div id="sidebar" class="col-side"><h2>Airtime today</h2><p>PSYREN</p></div>
              <div id="primary" class="col-main"><h2>New and hot</h2><p>Latest release</p></div>
            </div>
        "#;
        let doc = parse_and_style_viewport(html, 1280.0);
        let layout = layout_document(&doc, 1280, 720);
        let schedule = box_by_id(&doc, &layout, "nav-schedule");
        let shows = box_by_id(&doc, &layout, "nav-shows");
        let pack = box_by_id(&doc, &layout, "nav-pack");
        let rss = box_by_id(&doc, &layout, "nav-rss");
        assert_eq!(
            schedule.y, shows.y,
            "nav items should share a top edge: schedule={:?} shows={:?}",
            schedule, shows
        );
        assert_eq!(shows.y, pack.y, "nav items should stay on one bar");
        assert_eq!(pack.y, rss.y, "nav items should stay on one bar");
        assert!(shows.x > schedule.x, "nav should run left-to-right");
        assert!(pack.x > shows.x);
        assert!(rss.x > pack.x);
        assert!(
            schedule.width > 20 && shows.width > 20,
            "inline-block nav items should shrink-to-fit, not collapse: schedule={} shows={}",
            schedule.width,
            shows.width
        );

        let sidebar = box_by_id(&doc, &layout, "sidebar");
        let primary = box_by_id(&doc, &layout, "primary");
        assert!(
            (sidebar.y - primary.y).abs() <= 8,
            "sidebar and main should sit on the same row: side={:?} main={:?}",
            sidebar,
            primary
        );
        assert!(
            sidebar.x + sidebar.width <= primary.x + 8 || primary.x + primary.width <= sidebar.x + 8,
            "columns should sit side-by-side: side={:?} main={:?}",
            sidebar,
            primary
        );
        assert!(
            sidebar.width > 200 && primary.width > 300,
            "desktop columns should keep substantial widths: side={} main={}",
            sidebar.width,
            primary.width
        );
        assert!(
            sidebar.x + sidebar.width + primary.width <= 1280 + 16,
            "two columns should fit the 1280px viewport"
        );
    }

    #[test]
    fn css_grid_fr_repeat_and_gap() {
        let html = r#"
            <div id="g" style="display:grid; grid-template-columns: 1fr 1fr; column-gap:10px; row-gap:8px; width:210px;">
              <div id="a" style="height:20px; background:#f00;"></div>
              <div id="b" style="height:20px; background:#0f0;"></div>
              <div id="c" style="height:20px; background:#00f;"></div>
            </div>
            <div id="r" style="display:grid; grid-template-columns: repeat(3, 40px); column-gap:6px; width:200px;">
              <div id="r1" style="height:12px;"></div>
              <div id="r2" style="height:12px;"></div>
              <div id="r3" style="height:12px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        let c = box_by_id(&doc, &layout, "c");
        assert_eq!(a.y, b.y, "first grid row should share a top edge");
        assert!(b.x >= a.x + a.width + 8, "column-gap should separate fr tracks: a={:?} b={:?}", a, b);
        assert!(c.y >= a.y + a.height + 6, "third item should wrap to the next row: c={:?} a={:?}", c, a);
        assert_eq!(c.x, a.x);
        assert!(
            (a.width as i32 - b.width as i32).abs() <= 2,
            "1fr 1fr should split leftover space evenly: a={} b={}",
            a.width,
            b.width
        );

        let r1 = box_by_id(&doc, &layout, "r1");
        let r2 = box_by_id(&doc, &layout, "r2");
        let r3 = box_by_id(&doc, &layout, "r3");
        assert_eq!(r1.y, r2.y);
        assert_eq!(r2.y, r3.y);
        assert!((r1.width - 40).abs() <= 2, "repeat(3, 40px) width, got {}", r1.width);
        assert_eq!(r2.x, r1.x + r1.width + 6);
        assert_eq!(r3.x, r2.x + r2.width + 6);
    }

    #[test]
    fn css_grid_span_and_minmax_autofill() {
        let html = r#"
            <div id="g" style="display:grid; grid-template-columns: repeat(auto-fill, minmax(60px, 1fr)); column-gap:8px; width:200px;">
              <div id="wide" style="grid-column: span 2; height:16px; background:#333;"></div>
              <div id="n" style="height:16px;"></div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let wide = box_by_id(&doc, &layout, "wide");
        let n = box_by_id(&doc, &layout, "n");
        assert!(
            wide.width >= 120,
            "span 2 should cover two minmax tracks, got {}",
            wide.width
        );
        assert!(n.y >= wide.y, "following item should occupy remaining grid space");
    }

    #[test]
    fn position_absolute_does_not_shift_siblings_and_respects_containing_block() {
        let html = r#"
            <div id="before" style="height:18px;">Before</div>
            <div id="cb" style="position:relative; width:200px; height:80px; background:#eee;">
              <div id="abs" style="position:absolute; top:10px; left:20px; width:40px; height:16px; background:#f00;">Abs</div>
              <div id="flow" style="height:18px;">Flow</div>
            </div>
            <div id="after" style="height:18px;">After</div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let before = box_by_id(&doc, &layout, "before");
        let flow = box_by_id(&doc, &layout, "flow");
        let after = box_by_id(&doc, &layout, "after");
        let abs = box_by_id(&doc, &layout, "abs");
        let cb = box_by_id(&doc, &layout, "cb");
        assert!(flow.y >= before.y + before.height - 2, "in-flow sibling should stay in normal flow");
        assert!(after.y >= flow.y, "following block should not be displaced by absolute child");
        assert!(
            (abs.x - (cb.x + 20)).abs() <= 2,
            "absolute left should be relative to the positioned ancestor: abs={:?} cb={:?}",
            abs,
            cb
        );
        assert!(
            (abs.y - (cb.y + 10)).abs() <= 2,
            "absolute top should be relative to the positioned ancestor: abs={:?} cb={:?}",
            abs,
            cb
        );
    }

    #[test]
    fn position_fixed_and_z_index_paints_overlay_on_top() {
        let html = r#"
            <div id="base" style="width:80px; height:40px; background:#00aa00;">Base</div>
            <div id="low" style="position:absolute; top:12px; left:12px; width:50px; height:30px; background:#0000ff; z-index:1;"></div>
            <div id="high" style="position:fixed; top:16px; left:16px; width:40px; height:24px; background:#ff0000; z-index:5;"></div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 200, 120);
        let high = box_by_id(&doc, &layout, "high");
        assert!(high.y <= 20, "fixed element should sit near the viewport top, got {:?}", high);
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let px = fb.get_pixel(high.x + 4, high.y + 4).expect("pixel");
        assert!(
            px.r > 180 && px.g < 80 && px.b < 80,
            "higher z-index overlay should paint red on top, got {:?}",
            px
        );
    }

    #[test]
    fn box_sizing_border_box_vs_content_box() {
        let html = r#"
            <div id="content" style="box-sizing:content-box; width:100px; padding:10px; height:20px; background:#ccc;"></div>
            <div id="border" style="box-sizing:border-box; width:100px; padding:10px; height:20px; background:#ccc;"></div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let content = box_by_id(&doc, &layout, "content");
        let border = box_by_id(&doc, &layout, "border");
        assert!(
            (content.width - 120).abs() <= 2,
            "content-box width should add padding, got {}",
            content.width
        );
        assert!(
            (border.width - 100).abs() <= 2,
            "border-box width should include padding, got {}",
            border.width
        );
        assert!(content.width > border.width);
    }

    #[test]
    fn border_radius_and_opacity_affect_raster() {
        let html = r#"
            <div id="pill" style="width:40px; height:40px; background:#ff0000; border-radius:50%;"></div>
            <div id="fade" style="width:30px; height:20px; background:#0000ff; opacity:0.5;"></div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 200, 160);
        let pill = box_by_id(&doc, &layout, "pill");
        let fade = box_by_id(&doc, &layout, "fade");
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let corner = fb.get_pixel(pill.x, pill.y).expect("corner");
        let center = fb
            .get_pixel(pill.x + pill.width / 2, pill.y + pill.height / 2)
            .expect("center");
        assert!(
            center.r > 180 && center.g < 80,
            "circle center should stay red, got {:?}",
            center
        );
        assert!(
            corner.r > 200 && corner.g > 200 && corner.b > 200,
            "50% radius should leave the corner unfilled, got {:?}",
            corner
        );
        let faded = fb.get_pixel(fade.x + 4, fade.y + 4).expect("fade");
        assert!(
            faded.b > 200 && faded.r > 80 && faded.r < 180 && faded.g > 80 && faded.g < 180,
            "opacity 0.5 blue over white should blend toward gray-blue, got {:?}",
            faded
        );
    }

    #[test]
    fn inline_svg_rasterizes_shapes_instead_of_empty_box() {
        let html = r##"
            <svg id="icon" width="24" height="24" viewBox="0 0 24 24">
              <rect x="0" y="0" width="24" height="24" fill="#1122ee"/>
              <circle cx="12" cy="12" r="6" fill="#ffffff"/>
              <path d="M 2 2 L 8 2 L 8 8 Z" fill="#ff0000"/>
            </svg>
        "##;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 200, 120);
        assert!(
            layout.commands.iter().any(|c| matches!(c, RenderCommand::BlitImage { w, h, .. } if *w == 24 && *h == 24)),
            "inline SVG should emit a blit, commands={:?}",
            layout.commands
        );
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let blue = fb.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80);
        let white_center = fb.pixels.chunks_exact(4).any(|p| p[0] > 240 && p[1] > 240 && p[2] > 240);
        assert!(blue, "SVG fill should rasterize blue pixels");
        assert!(white_center, "SVG circle should paint a light center");
        let texts: String = text_commands(&layout).into_iter().map(|t| t.2).collect();
        assert!(!texts.contains("[img:"), "inline SVG should not fall back to a placeholder");
    }

    #[test]
    fn style_tag_grid_rules_place_items_in_columns() {
        let html = r#"
            <style>
              .grid { display: grid; grid-template-columns: 1fr 1fr 1fr; column-gap: 10px; }
              .card { height: 40px; background: #eef; }
            </style>
            <div class="grid">
              <div class="card" id="a">A</div>
              <div class="card" id="b">B</div>
              <div class="card" id="c">C</div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 800, 400);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        let c = box_by_id(&doc, &layout, "c");
        assert_eq!(a.y, b.y);
        assert_eq!(b.y, c.y);
        assert!(b.x > a.x && c.x > b.x, "style-tag grid should place cards in columns: a={:?} b={:?} c={:?}", a, b, c);
    }

    #[test]
    fn external_stylesheet_grid_gap_box_sizing_and_visuals() {
        let html = r#"
            <div id="g" class="grid">
              <div id="a" class="card">A</div>
              <div id="b" class="card">B</div>
            </div>
            <div id="box" class="sized">Box</div>
            <div id="pill" class="pill"></div>
            <div id="fade" class="fade"></div>
        "#;
        let css = r#"
            .grid { display: grid; grid-template-columns: 1fr 1fr; column-gap: 10px; width: 210px; }
            .card { height: 20px; background: #eef; }
            .sized { box-sizing: border-box; width: 100px; padding: 10px; height: 20px; background: #ccc; }
            .pill { width: 40px; height: 40px; background: #ff0000; border-radius: 50%; }
            .fade { width: 30px; height: 20px; background: #0000ff; opacity: 0.5; }
        "#;
        let doc = parse_and_style_sheets(html, &[css], 1024.0);
        let layout = layout_document(&doc, 400, 240);
        let a = box_by_id(&doc, &layout, "a");
        let b = box_by_id(&doc, &layout, "b");
        assert_eq!(a.y, b.y, "external grid should place items on one row");
        assert!(b.x >= a.x + a.width + 8, "external column-gap should separate tracks: a={:?} b={:?}", a, b);

        let sized = box_by_id(&doc, &layout, "box");
        assert!(
            (sized.width - 100).abs() <= 2,
            "external box-sizing:border-box should include padding, got {}",
            sized.width
        );

        let pill = box_by_id(&doc, &layout, "pill");
        let fade = box_by_id(&doc, &layout, "fade");
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let corner = fb.get_pixel(pill.x, pill.y).expect("corner");
        let center = fb
            .get_pixel(pill.x + pill.width / 2, pill.y + pill.height / 2)
            .expect("center");
        assert!(center.r > 180 && center.g < 80, "circle center should stay red, got {:?}", center);
        assert!(
            corner.r > 200 && corner.g > 200 && corner.b > 200,
            "external border-radius should leave the corner unfilled, got {:?}",
            corner
        );
        let faded = fb.get_pixel(fade.x + 4, fade.y + 4).expect("fade");
        assert!(
            faded.b > 200 && faded.r > 80 && faded.r < 180,
            "external opacity should blend blue over white, got {:?}",
            faded
        );
    }

    #[test]
    fn external_media_flex_order_swaps_columns() {
        let html = r#"
            <div class="row">
              <div id="side" class="order-md-2" style="width:80px; height:20px;">Side</div>
              <div id="main" class="order-md-1" style="width:120px; height:20px;">Main</div>
            </div>
        "#;
        let css = r#"
            .row { display: flex; width: 300px; }
            @media (min-width: 768px) {
              .order-md-1 { order: 1; }
              .order-md-2 { order: 2; }
            }
        "#;
        let desktop = parse_and_style_sheets(html, &[css], 1280.0);
        let layout = layout_document(&desktop, 1280, 240);
        let side = box_by_id(&desktop, &layout, "side");
        let main = box_by_id(&desktop, &layout, "main");
        assert!(
            main.x < side.x,
            "order-md-1 should place main before sidebar on desktop: main={:?} side={:?}",
            main,
            side
        );

        let mobile = parse_and_style_sheets(html, &[css], 500.0);
        let mobile_layout = layout_document(&mobile, 500, 240);
        let side_m = box_by_id(&mobile, &mobile_layout, "side");
        let main_m = box_by_id(&mobile, &mobile_layout, "main");
        assert!(
            side_m.x < main_m.x,
            "without the min-width order rules, source order should keep sidebar first: side={:?} main={:?}",
            side_m,
            main_m
        );
    }

    #[test]
    fn external_stylesheet_absolute_fixed_and_z_index() {
        let html = r#"
            <div id="base" class="base">Base</div>
            <div id="low" class="low"></div>
            <div id="high" class="high"></div>
        "#;
        let css = r#"
            .base { width: 80px; height: 40px; background: #00aa00; }
            .low { position: absolute; top: 12px; left: 12px; width: 50px; height: 30px; background: #0000ff; z-index: 1; }
            .high { position: fixed; top: 16px; left: 16px; width: 40px; height: 24px; background: #ff0000; z-index: 5; }
        "#;
        let doc = parse_and_style_sheets(html, &[css], 1024.0);
        let layout = layout_document(&doc, 200, 120);
        let high = box_by_id(&doc, &layout, "high");
        assert!(high.y <= 20, "external position:fixed should sit near the viewport top, got {:?}", high);
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let px = fb.get_pixel(high.x + 4, high.y + 4).expect("pixel");
        assert!(
            px.r > 180 && px.g < 80 && px.b < 80,
            "external z-index overlay should paint red on top, got {:?}",
            px
        );
    }

    #[test]
    fn grid_items_honor_css_order() {
        let html = r#"
            <style>
              .grid { display: grid; grid-template-columns: 1fr 1fr; width: 200px; }
              #second { order: -1; height: 16px; }
              #first { order: 0; height: 16px; }
            </style>
            <div class="grid">
              <div id="first">First</div>
              <div id="second">Second</div>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 200);
        let first = box_by_id(&doc, &layout, "first");
        let second = box_by_id(&doc, &layout, "second");
        assert!(
            second.x < first.x,
            "negative order should place the second source item first: first={:?} second={:?}",
            first,
            second
        );
        assert_eq!(first.y, second.y);
    }

    #[test]
    fn author_link_styles_and_text_transform_are_honored() {
        let html = r#"
            <style>
              a { color: #020202; text-decoration: none; }
              h1 { text-transform: uppercase; }
            </style>
            <h1 id="brand"><a href="/">SubsPlease</a></h1>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 640, 200);
        let texts = text_commands(&layout);
        let joined: String = texts.iter().map(|t| t.2).collect::<Vec<_>>().join(" ");
        assert!(
            joined.contains("SUBSPLEASE"),
            "text-transform:uppercase should paint SUBSPLEASE, got {joined}"
        );
        let link = texts.iter().find(|t| t.2.contains("SUBSPLEASE")).expect("brand text");
        assert!(!link.5, "author text-decoration:none should suppress link underline");
        let color_cmd = layout.commands.iter().find_map(|cmd| match cmd {
            RenderCommand::DrawText { text, color, .. } if text.contains("SUBSPLEASE") => Some(*color),
            _ => None,
        });
        assert_eq!(color_cmd, Some(Color::rgb(2, 2, 2)));
    }

    #[test]
    fn flex_percent_widths_keep_header_brand_on_one_line() {
        let html = r#"
            <style>
              .header { display: flex; width: 800px; }
              .brand { width: 30%; }
              .nav { width: 70%; }
              .brand a { font-size: 30px; letter-spacing: 2px; text-transform: uppercase; }
            </style>
            <div class="header">
              <div class="brand" id="brand"><a href="/">SubsPlease</a><p>One stop shop for new anime</p></div>
              <div class="nav" id="nav">SCHEDULE SHOWS PACKLIST IRC DISCORD RSS</div>
            </div>
        "#;
        let doc = parse_and_style_viewport(html, 800.0);
        let layout = layout_document(&doc, 800, 240);
        let brand = box_by_id(&doc, &layout, "brand");
        let nav = box_by_id(&doc, &layout, "nav");
        assert!(brand.width >= 200, "30% of 800 should not collapse, got {}", brand.width);
        assert!(nav.x >= brand.x + brand.width - 2, "nav should sit beside brand");
        let brand_cmds: Vec<_> = text_commands(&layout)
            .into_iter()
            .filter(|t| t.0 >= brand.x && t.0 < brand.x + brand.width && t.1 >= brand.y && t.1 < brand.y + brand.height)
            .collect();
        let joined: String = brand_cmds.iter().map(|t| t.2).collect();
        assert!(
            joined.contains("SUBSPLEASE"),
            "brand should paint uppercase title, got {joined}"
        );
        let title_ys: Vec<i32> = brand_cmds
            .iter()
            .filter(|t| "SUBSPLEASE".contains(t.2) || t.2.contains("SUBSPLEASE"))
            .map(|t| t.1)
            .collect();
        assert!(
            title_ys.windows(2).all(|w| (w[0] - w[1]).abs() <= 2),
            "brand title should stay on one line, ys={title_ys:?}"
        );
    }

    #[test]
    fn table_cells_honor_right_alignment_for_dates() {
        let html = r#"
            <table style="width: 300px" cellpadding="0" cellspacing="0">
              <tr>
                <td>Hello, world!</td>
                <td id="date" style="text-align: right">Nov 28</td>
              </tr>
            </table>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 120);
        let date_box = box_by_id(&doc, &layout, "date");
        let date_text = text_commands(&layout)
            .into_iter()
            .find(|t| t.2.contains("Nov"))
            .expect("date text");
        assert!(
            date_text.0 + 8 >= date_box.x + date_box.width / 2,
            "right-aligned date should sit toward the cell's right edge, text_x={} cell={:?}",
            date_text.0,
            date_box
        );
    }

    #[cfg(feature = "visual")]
    #[test]
    fn visual_font_fallback_draws_emoji_without_tofu() {
        assert!(crate::metrics::using_visual_fonts());
        let html = r#"<p id="hot" style="font-size: 24px;">New and hot 🔥</p>"#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 80);
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let colored = fb.pixels.chunks_exact(4).any(|p| {
            let (r, g, b) = (p[0], p[1], p[2]);
            r > 180 && g > 60 && g < 180 && b < 80
        });
        let blue_swapped = fb.pixels.chunks_exact(4).any(|p| {
            let (r, g, b) = (p[0], p[1], p[2]);
            b > 180 && g > 60 && g < 180 && r < 80
        });
        let ink = fb.pixels.chunks_exact(4).filter(|p| p[0] < 250 || p[1] < 250 || p[2] < 250).count();
        assert!(ink > 20, "emoji fallback should paint visible pixels");
        assert!(
            colored,
            "fire emoji should paint orange/red after BGRA-to-RGBA conversion"
        );
        assert!(
            !blue_swapped,
            "fire emoji must not keep FreeType BGRA channel order"
        );
    }

    #[cfg(feature = "visual")]
    #[test]
    fn bgra_color_glyph_channels_become_rgba() {
        // Opaque FreeType BGRA pixel for a red/orange sample: B=16, G=96, R=240, A=255.
        let opaque = crate::visual::bgra_premul_to_rgba(16, 96, 240, 255);
        assert_eq!(opaque, Color { r: 240, g: 96, b: 16, a: 255 });

        // Premultiplied half-alpha orange must un-premultiply after the channel swap.
        let premul = crate::visual::bgra_premul_to_rgba(8, 48, 120, 128);
        assert_eq!(premul.a, 128);
        assert!(premul.r > premul.b, "red channel should stay ahead of blue, got {premul:?}");
        assert!(premul.r >= 230 && premul.g >= 90 && premul.b <= 20, "unexpected un-premultiplied color {premul:?}");

        let transparent = crate::visual::bgra_premul_to_rgba(10, 20, 30, 0);
        assert_eq!(transparent, Color { r: 0, g: 0, b: 0, a: 0 });
    }

    #[test]
    fn inline_block_badges_shrink_and_share_a_row() {
        let html = r#"
            <style>
              .badge { background: #ebebeb; padding: 2px 5px; display: inline-block; margin-right: 10px; }
              .new { background: #34d487; color: #fff; padding: 10px; }
            </style>
            <div id="wrap">
              <span class="badge" id="b1">480p</span>
              <span class="badge" id="b2">720p</span>
              <span class="new" id="n1">New!</span>
            </div>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 640, 160);
        let b1 = box_by_id(&doc, &layout, "b1");
        let b2 = box_by_id(&doc, &layout, "b2");
        let n1 = box_by_id(&doc, &layout, "n1");
        assert!(b1.width < 120, "badge should shrink to its label, got {}", b1.width);
        assert_eq!(b1.y, b2.y, "inline-block badges should share a row");
        assert!(b2.x >= b1.x + b1.width, "second badge should sit beside the first");
        assert!(n1.width < 120, "padded inline badge should shrink, got {}", n1.width);
        let bg = Color { r: 255, g: 255, b: 255, a: 255 };
        let fb = render_layout(&layout, 0, bg);
        let green = fb.pixels.chunks_exact(4).any(|p| p[1] > 160 && p[0] < 80 && p[2] < 160);
        assert!(green, "New! badge background should paint");
    }

    #[test]
    fn flex_form_columns_keep_search_controls_on_one_row() {
        let html = r#"
            <style>
              .row { display: flex; flex-wrap: wrap; width: 480px; }
              .col-10 { flex: 0 0 62.5%; max-width: 62.5%; }
              .col-6 { flex: 0 0 37.5%; max-width: 37.5%; }
              button { background: #b3b3b3; color: #fff; text-transform: uppercase; padding: 12px 24px; border: none; }
            </style>
            <form class="row">
              <input id="q" class="col-10" placeholder="Kami">
              <button id="go" class="col-6" type="submit">Search</button>
            </form>
        "#;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 640, 160);
        let q = box_by_id(&doc, &layout, "q");
        let go = box_by_id(&doc, &layout, "go");
        assert!(
            (q.y - go.y).abs() <= 8,
            "search input and button should share a row: q={:?} go={:?}",
            q,
            go
        );
        assert!(go.x >= q.x + q.width - 4, "button should sit beside the input");
        let label = text_commands(&layout)
            .into_iter()
            .map(|t| t.2)
            .collect::<Vec<_>>()
            .join("");
        assert!(label.contains("SEARCH"), "button label should honor text-transform, got {label}");
    }

    #[test]
    fn nested_flex_form_keeps_controls_on_one_row() {
        let html = r#"
            <style>
              .row { display:flex; flex-wrap:wrap; }
              .col-sm-8 { flex: 0 0 50%; max-width: 50%; }
              .col-10 { flex: 0 0 62.5%; max-width: 62.5%; }
              .col-6 { flex: 0 0 37.5%; max-width: 37.5%; }
            </style>
            <div class="row">
              <h2 class="col-sm-8">New and hot</h2>
              <form class="col-sm-8 row" id="f">
                <input class="col-10" id="q">
                <button class="col-6" id="go">Search</button>
              </form>
            </div>
        "#;
        let doc = parse_and_style_viewport(html, 1280.0);
        let form = doc.get(doc.query_selector("#f").unwrap()).unwrap().computed().unwrap();
        assert_eq!(form.display, orvix_dom::Display::Flex);
        let input = doc.get(doc.query_selector("#q").unwrap()).unwrap().computed().unwrap();
        assert_eq!(input.flex_basis, orvix_dom::FlexBasis::Percent(62.5));
        let layout = layout_document(&doc, 1280, 400);
        let q = box_by_id(&doc, &layout, "q");
        let go = box_by_id(&doc, &layout, "go");
        assert!(
            (q.y - go.y).abs() <= 8,
            "nested form controls should share a row: q={:?} go={:?} form_display={:?}",
            q,
            go,
            form.display
        );
    }

    #[test]
    fn sidebar_tables_keep_dates_and_times_on_the_right() {
        let html = r##"
            <style>
              table { width: 100%; border-collapse: collapse; min-width: 100%; }
              td { padding: 8px; }
              .news-date { text-align: right; }
              .schedule-widget-time { text-align: right; white-space: nowrap; }
            </style>
            <div style="width: 360px">
              <table id="news">
                <tr>
                  <td class="news-title"><a href="#">We care! Batches, VRV, and more</a></td>
                  <td class="news-date" id="d1">Jan 03</td>
                </tr>
                <tr>
                  <td class="news-title"><a href="#">Hello, world!</a></td>
                  <td class="news-date" id="d2">Nov 28</td>
                </tr>
              </table>
              <table id="sched">
                <tr>
                  <td class="schedule-widget-show">PSYREN</td>
                  <td class="schedule-widget-time" id="t1">14:30</td>
                </tr>
              </table>
            </div>
        "##;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let d1 = box_by_id(&doc, &layout, "d1");
        let d2 = box_by_id(&doc, &layout, "d2");
        let t1 = box_by_id(&doc, &layout, "t1");
        assert!(d1.width >= 48, "date column should fit 'Jan 03', got {}", d1.width);
        assert!(d2.width >= 48, "date column should fit 'Nov 28', got {}", d2.width);
        assert!(t1.width >= 40, "time column should fit '14:30', got {}", t1.width);
        assert!(d1.x > 140, "date should sit on the right, x={}", d1.x);
        assert!(t1.x > 80, "time should sit on the right, x={}", t1.x);
        let date_cmds: Vec<_> = text_commands(&layout)
            .into_iter()
            .filter(|t| t.2.contains("Jan") || t.2.contains("Nov") || t.2.contains("03") || t.2.contains("28"))
            .collect();
        let jan_y = date_cmds.iter().find(|t| t.2.contains("Jan") || t.2.contains("03")).map(|t| t.1);
        let nov_y = date_cmds.iter().find(|t| t.2.contains("Nov") || t.2.contains("28")).map(|t| t.1);
        if let (Some(a), Some(b)) = (jan_y, nov_y) {
            assert!(b > a + 8, "date rows should not overlap: jan_y={a} nov_y={b}");
        }
    }

    #[test]
    fn flex_col_button_uses_container_width_and_empty_button_skips_placeholder_text() {
        let html = r##"
            <style>
              .col { display: flex; flex-direction: column; width: 320px; }
              #next { width: 100%; }
              #dot { width: 6px; height: 6px; }
            </style>
            <div class="col">
              <button id="next">NEXT</button>
              <button id="dot" aria-label="Slide 1"></button>
            </div>
        "##;
        let doc = parse_and_style(html);
        let layout = layout_document(&doc, 400, 240);
        let next = box_by_id(&doc, &layout, "next");
        let dot = box_by_id(&doc, &layout, "dot");
        assert!(
            next.width >= 300,
            "flex-col w-full button should use container width, got {}",
            next.width
        );
        assert!(
            dot.width <= 12 && dot.height <= 12,
            "empty sized button should preserve dimensions, got {}x{}",
            dot.width,
            dot.height
        );
        assert!(
            !text_commands(&layout).iter().any(|t| t.2 == "Button"),
            "empty button must not render literal 'Button' placeholder text"
        );
    }
}
