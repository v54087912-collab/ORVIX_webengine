//! HTML/text charset detection and decoding.
//!
//! Precedence follows common browser practice: BOM, then HTTP `Content-Type`
//! charset, then HTML `<meta charset>` / `<meta http-equiv="Content-Type">`,
//! then UTF-8. Supported labels: UTF-8, ISO-8859-1/Latin-1, Windows-1252.
//! Unknown or invalid sequences fall back to UTF-8 lossy decoding.

/// Decode response bytes to Unicode text using HTTP and HTML charset clues.
pub fn decode_text(body: &[u8], content_type: &str) -> String {
    if body.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return decode_with_label(&body[3..], "utf-8");
    }
    if body.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&body[2..], true);
    }
    if body.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&body[2..], false);
    }

    if let Some(label) = charset_from_content_type(content_type) {
        return decode_with_label(body, &label);
    }
    if let Some(label) = charset_from_html_meta(body) {
        return decode_with_label(body, &label);
    }
    decode_with_label(body, "utf-8")
}

/// Extract a charset label from a `Content-Type` header value.
pub fn charset_from_content_type(content_type: &str) -> Option<String> {
    for part in content_type.split(';').skip(1) {
        let part = part.trim();
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("charset") {
            let label = value.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if !label.is_empty() {
                return Some(label.to_ascii_lowercase());
            }
        }
    }
    None
}

fn charset_from_html_meta(body: &[u8]) -> Option<String> {
    let preview_len = body.len().min(1024);
    let preview = latin1_preview(&body[..preview_len]).to_ascii_lowercase();

    if let Some(label) = find_meta_charset_attr(&preview) {
        return Some(label);
    }
    find_http_equiv_content_type_charset(&preview)
}

fn latin1_preview(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn find_meta_charset_attr(preview: &str) -> Option<String> {
    let mut search = preview;
    while let Some(idx) = search.find("<meta") {
        let rest = &search[idx..];
        let tag_end = rest.find('>');
        let tag = &rest[..tag_end.unwrap_or(rest.len())];
        if let Some(label) = attr_value(tag, "charset") {
            if !label.is_empty() {
                return Some(label);
            }
        }
        match tag_end {
            Some(gt) => search = &rest[gt + 1..],
            None => break,
        }
    }
    None
}

fn find_http_equiv_content_type_charset(preview: &str) -> Option<String> {
    let mut search = preview;
    while let Some(idx) = search.find("<meta") {
        let rest = &search[idx..];
        let tag_end = rest.find('>');
        let tag = &rest[..tag_end.unwrap_or(rest.len())];
        if attr_value(tag, "http-equiv")
            .map(|v| v.eq_ignore_ascii_case("content-type"))
            .unwrap_or(false)
        {
            if let Some(content) = attr_value(tag, "content") {
                if let Some(label) = charset_from_content_type(&format!("text/html;{}", content)) {
                    return Some(label);
                }
                if let Some(label) = charset_from_content_type(&content) {
                    return Some(label);
                }
            }
        }
        match tag_end {
            Some(gt) => search = &rest[gt + 1..],
            None => break,
        }
    }
    None
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(name) {
        let idx = from + rel;
        let before_ok = idx == 0
            || (!lower.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && lower.as_bytes()[idx - 1] != b'-');
        let after = idx + name.len();
        let after_ok = after >= lower.len()
            || (!lower.as_bytes()[after].is_ascii_alphanumeric()
                && lower.as_bytes()[after] != b'-');
        if before_ok && after_ok {
            let rest = tag[after..].trim_start();
            if let Some(stripped) = rest.strip_prefix('=') {
                let value = stripped.trim_start();
                let parsed = if let Some(v) = value.strip_prefix('"') {
                    v.split('"').next().unwrap_or("").trim()
                } else if let Some(v) = value.strip_prefix('\'') {
                    v.split('\'').next().unwrap_or("").trim()
                } else {
                    value
                        .split(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                        .next()
                        .unwrap_or("")
                        .trim()
                };
                if !parsed.is_empty() {
                    return Some(parsed.to_ascii_lowercase());
                }
            }
        }
        from = idx + name.len();
        if from >= lower.len() {
            break;
        }
    }
    None
}

fn decode_with_label(body: &[u8], label: &str) -> String {
    match canonical_charset(label) {
        Charset::Utf8 => String::from_utf8_lossy(body).into_owned(),
        Charset::Latin1 => body.iter().map(|&b| b as char).collect(),
        Charset::Windows1252 => body.iter().map(|&b| windows_1252_char(b)).collect(),
        Charset::Utf16Be => decode_utf16(body, true),
        Charset::Utf16Le => decode_utf16(body, false),
    }
}

#[derive(Clone, Copy)]
enum Charset {
    Utf8,
    Latin1,
    Windows1252,
    Utf16Be,
    Utf16Le,
}

fn canonical_charset(label: &str) -> Charset {
    let normalized: String = label
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect::<String>()
        .to_ascii_lowercase();
    match normalized.as_str() {
        "utf-8" | "utf8" | "unicode-1-1-utf-8" => Charset::Utf8,
        "iso-8859-1" | "iso8859-1" | "iso88591" | "latin1" | "latin-1" | "l1" | "csisolatin1"
        | "ibm819" | "cp819" => Charset::Latin1,
        "windows-1252" | "windows1252" | "cp1252" | "cp-1252" | "x-cp1252" => Charset::Windows1252,
        "utf-16be" | "utf16be" => Charset::Utf16Be,
        "utf-16le" | "utf16le" | "utf-16" | "utf16" => Charset::Utf16Le,
        "us-ascii" | "ascii" | "ansi_x3.4-1968" => Charset::Utf8,
        _ => Charset::Utf8,
    }
}

fn windows_1252_char(b: u8) -> char {
    match b {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        other => other as char,
    }
}

fn decode_utf16(body: &[u8], big_endian: bool) -> String {
    let mut units = Vec::with_capacity(body.len() / 2);
    let mut i = 0;
    while i + 1 < body.len() {
        let unit = if big_endian {
            u16::from_be_bytes([body[i], body[i + 1]])
        } else {
            u16::from_le_bytes([body[i], body[i + 1]])
        };
        units.push(unit);
        i += 2;
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_http_and_meta_charsets() {
        assert_eq!(
            charset_from_content_type("text/html; charset=ISO-8859-1"),
            Some("iso-8859-1".into())
        );
        assert_eq!(
            decode_text(b"caf\xe9", "text/html; charset=iso-8859-1"),
            "café"
        );
        assert_eq!(
            decode_text(b"\x80euro", "text/plain; charset=windows-1252"),
            "€euro"
        );

        let meta = b"<html><head><meta charset=\"windows-1252\"></head><body>\x93hi\x94</body></html>";
        let decoded = decode_text(meta, "text/html");
        assert!(decoded.contains('\u{201C}'), "got: {decoded}");
        assert!(decoded.contains('\u{201D}'), "got: {decoded}");

        let http_equiv = b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=iso-8859-1\"><p>caf\xe9</p>";
        assert!(decode_text(http_equiv, "text/html").contains("café"));
    }

    #[test]
    fn bom_beats_http_charset_and_utf8_lossy_fallback() {
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("snowman \u{2603}".as_bytes());
        assert_eq!(
            decode_text(&bom, "text/html; charset=iso-8859-1"),
            "snowman ☃"
        );

        let invalid_utf8 = decode_text(&[0xFF, b'a'], "text/plain");
        assert!(invalid_utf8.contains('a'));
        assert!(invalid_utf8.contains('\u{FFFD}'));
    }

    #[test]
    fn unclosed_meta_tag_with_trailing_latin1_never_panics() {
        // Reproduces panic from https://www.hyogo-park.or.jp where an unclosed `<meta`
        // tag ends on a 2-byte UTF-8 sequence (e.g. Latin-1 0xE3 -> 'ã') inside preview.
        let mut body = b"<meta name=\"description\" content=\"".to_vec();
        body.extend(std::iter::repeat_n(b'a', 180));
        body.push(0xE3);
        let decoded = decode_text(&body, "text/html");
        assert!(decoded.contains('\u{FFFD}'), "got: {decoded}");

        let mut equiv = b"<meta http-equiv=\"Content-Type\" content=\"foo".to_vec();
        equiv.push(0xE3);
        let decoded2 = decode_text(&equiv, "text/html");
        assert!(decoded2.contains('\u{FFFD}'), "got: {decoded2}");
    }
}
