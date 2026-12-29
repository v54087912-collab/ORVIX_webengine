use crate::css::ComputedStyle;
use crate::dom::{Document, NodeId, NodeKind};

/// Parses an HTML document into a compact arena-based [`Document`].
/// Never panics on malformed HTML, truncated tags, invalid entities, or deep nesting.
pub fn parse_html(input: &str) -> Document {
    let mut doc = Document::with_capacity((input.len() / 32).clamp(16, 8192));
    let mut stack: Vec<(NodeId, String)> = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut pos = 0;

    // Strip UTF-8 BOM if present.
    if input.starts_with('\u{feff}') {
        pos = '\u{feff}'.len_utf8();
    }

    while pos < len {
        if bytes[pos] == b'<' {
            // Comment: <!-- ... -->
            if input[pos..].starts_with("<!--") {
                let start = pos + 4;
                if let Some(rel_end) = input[start..].find("-->") {
                    let comment = &input[start..start + rel_end];
                    let parent = current_parent(&doc, &stack);
                    doc.add_node(Some(parent), NodeKind::Comment(comment.to_string()));
                    pos = start + rel_end + 3;
                } else {
                    let comment = &input[start..];
                    let parent = current_parent(&doc, &stack);
                    doc.add_node(Some(parent), NodeKind::Comment(comment.to_string()));
                    pos = len;
                }
                continue;
            }

            // CDATA: <![CDATA[ ... ]]>
            if input[pos..].starts_with("<![CDATA[") {
                let start = pos + 9;
                if let Some(rel_end) = input[start..].find("]]>") {
                    let text = &input[start..start + rel_end];
                    append_text(&mut doc, &stack, text);
                    pos = start + rel_end + 3;
                } else {
                    append_text(&mut doc, &stack, &input[start..]);
                    pos = len;
                }
                continue;
            }

            // Doctype / declaration / processing instruction: <!...> or <?...>
            if pos + 1 < len && (bytes[pos + 1] == b'!' || bytes[pos + 1] == b'?') {
                if let Some(rel_end) = input[pos..].find('>') {
                    pos = pos + rel_end + 1;
                } else {
                    pos = len;
                }
                continue;
            }

            // Closing tag: </tagname ...>
            if pos + 1 < len && bytes[pos + 1] == b'/' {
                let name_start = pos + 2;
                let mut i = name_start;
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let tag_start = i;
                while i < len && is_tag_name_char(bytes[i]) {
                    i += 1;
                }
                if i == tag_start {
                    // Bogus closing tag like "</>" or "</ 1>" -> consume until '>' or emit '<'
                    if let Some(rel_end) = input[pos..].find('>') {
                        pos = pos + rel_end + 1;
                    } else {
                        append_text(&mut doc, &stack, "<");
                        pos += 1;
                    }
                    continue;
                }
                let tag = &input[tag_start..i];
                if let Some(rel_end) = input[i..].find('>') {
                    pos = i + rel_end + 1;
                } else {
                    pos = len;
                }
                close_tag(&mut stack, tag);
                continue;
            }

            // Opening tag: <tagname attrs...>
            if pos + 1 < len && bytes[pos + 1].is_ascii_alphabetic() {
                let (tag, attrs, self_closing, next_pos) = parse_open_tag(input, pos);
                pos = next_pos;

                apply_optional_close(&mut stack, &tag);

                let parent = current_parent(&doc, &stack);
                let node_id = doc.add_node(
                    Some(parent),
                    NodeKind::Element {
                        tag: tag.clone(),
                        attrs,
                        computed: Box::new(ComputedStyle::default()),
                    },
                );

                if is_void_element(&tag) || (self_closing && is_self_closable_foreign(&tag)) {
                    continue;
                }

                // Raw text / escapable raw text elements.
                if is_raw_text_element(&tag) {
                    let (content, after_pos) = read_raw_text(input, pos, &tag);
                    pos = after_pos;
                    if !content.is_empty() {
                        let text = if matches!(tag.as_str(), "title" | "textarea") {
                            decode_entities(&content)
                        } else {
                            content.to_string()
                        };
                        doc.add_node(Some(node_id), NodeKind::Text(text));
                    }
                    continue;
                }

                // Guard against pathological nesting depth (e.g. 100k unclosed <div>s).
                if stack.len() < 512 {
                    stack.push((node_id, tag));
                }
                continue;
            }

            // Stray '<' not starting a tag -> treat as literal text.
            append_text(&mut doc, &stack, "<");
            pos += 1;
        } else {
            // Read text until next '<'
            let next_lt = input[pos..].find('<').map(|i| pos + i).unwrap_or(len);
            let raw = &input[pos..next_lt];
            let decoded = decode_entities(raw);
            append_text(&mut doc, &stack, &decoded);
            pos = next_lt;
        }
    }

    doc.upgrade_declarative_shadow_roots();
    doc
}

/// Parses an HTML fragment into a [`Document`] without adding implicit `<html>`/`<body>` wrappers.
pub fn parse_html_fragment(html: &str) -> Document {
    // parse_html upgrades declarative shadow roots after tree construction.
    parse_html(html)
}

#[inline]
fn current_parent(doc: &Document, stack: &[(NodeId, String)]) -> NodeId {
    stack.last().map(|(id, _)| *id).unwrap_or(doc.root)
}

fn append_text(doc: &mut Document, stack: &[(NodeId, String)], text: &str) {
    if text.is_empty() {
        return;
    }
    let parent = current_parent(doc, stack);
    // Merge adjacent Text nodes to keep the arena compact.
    if let Some(&last_child) = doc.children(parent).last() {
        if let Some(NodeKind::Text(existing)) = doc.get_mut(last_child).map(|n| &mut n.kind) {
            existing.push_str(text);
            return;
        }
    }
    doc.add_node(Some(parent), NodeKind::Text(text.to_string()));
}

#[inline]
fn is_tag_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':'
}

fn parse_open_tag(input: &str, start: usize) -> (String, Vec<(String, String)>, bool, usize) {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = start + 1;
    let name_start = i;
    while i < len && is_tag_name_char(bytes[i]) {
        i += 1;
    }
    let tag = lowercase_ascii_fast(&input[name_start..i]);
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut self_closing = false;

    while i < len {
        // Skip whitespace
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            self_closing = true;
            i += 1;
            if i < len && bytes[i] == b'>' {
                i += 1;
                break;
            }
            continue;
        }

        // Attribute name (advance safely across UTF-8 if needed).
        let attr_start = i;
        while i < len {
            let b = bytes[i];
            if b.is_ascii_whitespace() || b == b'=' || b == b'>' || b == b'/' {
                break;
            }
            i += 1;
        }
        if i == attr_start {
            // Advance one character to avoid infinite loop on unexpected bytes.
            if let Some(ch) = input[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                i = len;
            }
            continue;
        }
        let attr_name = lowercase_ascii_fast(&input[attr_start..i]);
        self_closing = false;

        // Skip whitespace before '='
        let mut j = i;
        while j < len && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let attr_val = if j < len && bytes[j] == b'=' {
            i = j + 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                String::new()
            } else if bytes[i] == b'"' || bytes[i] == b'\'' {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let raw = &input[val_start..i];
                if i < len && bytes[i] == quote {
                    i += 1;
                }
                decode_entities(raw)
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    // Only treat '/' as end if immediately followed by '>'
                    if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>' {
                        break;
                    }
                    i += 1;
                }
                decode_entities(&input[val_start..i])
            }
        } else {
            String::new()
        };

        // Keep first occurrence per HTML5 duplicate-attribute rule.
        if !attrs.iter().any(|(k, _)| *k == attr_name) {
            attrs.push((attr_name, attr_val));
        }
    }

    (tag, attrs, self_closing, i)
}

#[inline]
fn lowercase_ascii_fast(s: &str) -> String {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        s.to_ascii_lowercase()
    } else {
        s.to_string()
    }
}

fn close_tag(stack: &mut Vec<(NodeId, String)>, tag: &str) {
    // Search upward for matching open tag.
    if let Some(idx) = stack.iter().rposition(|(_, t)| t.eq_ignore_ascii_case(tag)) {
        // Avoid closing across major table/document boundaries for stray tags inside malformed markup.
        stack.truncate(idx);
    }
}

fn apply_optional_close(stack: &mut Vec<(NodeId, String)>, new_tag: &str) {
    // <p> is implicitly closed by another <p> or any block-level flow section element.
    if is_p_closing_element(new_tag) {
        if let Some(pos) = find_in_scope(stack, "p", &["table", "td", "th", "form", "body", "html"])
        {
            stack.truncate(pos);
        }
    }

    match new_tag {
        "li" => {
            if let Some(pos) = find_in_scope(stack, "li", &["ul", "ol", "menu"]) {
                stack.truncate(pos);
            }
        }
        "dt" | "dd" => {
            if let Some(pos) = find_top_any_in_scope(stack, &["dt", "dd"], &["dl"]) {
                stack.truncate(pos);
            }
        }
        "option" => {
            if let Some(pos) = find_in_scope(stack, "option", &["select", "optgroup", "datalist"]) {
                stack.truncate(pos);
            }
        }
        "optgroup" => {
            if let Some(pos) = find_top_any_in_scope(stack, &["option", "optgroup"], &["select"]) {
                stack.truncate(pos);
            }
        }
        "td" | "th" => {
            if let Some(pos) = find_top_any_in_scope(stack, &["td", "th"], &["tr", "table"]) {
                stack.truncate(pos);
            }
        }
        "tr" => {
            if let Some(pos) =
                find_top_any_in_scope(stack, &["td", "th", "tr"], &["thead", "tbody", "tfoot", "table"])
            {
                stack.truncate(pos);
            }
        }
        "thead" | "tbody" | "tfoot" => {
            if let Some(pos) = find_top_any_in_scope(
                stack,
                &["td", "th", "tr", "thead", "tbody", "tfoot"],
                &["table"],
            ) {
                stack.truncate(pos);
            }
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            if let Some(pos) = find_top_any_in_scope(
                stack,
                &["h1", "h2", "h3", "h4", "h5", "h6"],
                &["body", "main", "section", "article", "div", "td", "th"],
            ) {
                stack.truncate(pos);
            }
        }
        "a" => {
            if let Some(pos) = find_in_scope(stack, "a", &["table", "td", "th", "div", "p", "li", "nav"]) {
                stack.truncate(pos);
            }
        }
        _ => {}
    }
}

fn find_in_scope(stack: &[(NodeId, String)], target: &str, barriers: &[&str]) -> Option<usize> {
    for (i, (_, tag)) in stack.iter().enumerate().rev() {
        if tag == target {
            return Some(i);
        }
        if barriers.contains(&tag.as_str()) {
            return None;
        }
    }
    None
}

fn find_top_any_in_scope(
    stack: &[(NodeId, String)],
    targets: &[&str],
    barriers: &[&str],
) -> Option<usize> {
    let mut earliest: Option<usize> = None;
    for (i, (_, tag)) in stack.iter().enumerate().rev() {
        if targets.contains(&tag.as_str()) {
            earliest = Some(i);
        } else if barriers.contains(&tag.as_str()) {
            break;
        }
    }
    earliest
}

#[inline]
fn is_p_closing_element(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "address"
            | "article"
            | "aside"
            | "blockquote"
            | "details"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

#[inline]
pub(crate) fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

#[inline]
fn is_self_closable_foreign(tag: &str) -> bool {
    matches!(
        tag,
        "path" | "circle" | "rect" | "line" | "polygon" | "polyline" | "ellipse" | "use" | "stop" | "image"
    )
}

#[inline]
pub(crate) fn is_raw_text_element(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "textarea" | "title")
}

/// Reads until a matching closing tag `</tag...>` (case-insensitive).
fn read_raw_text<'a>(input: &'a str, start: usize, tag: &str) -> (&'a str, usize) {
    let bytes = input.as_bytes();
    let tag_bytes = tag.as_bytes();
    let len = bytes.len();
    let mut i = start;
    while i + 2 + tag_bytes.len() <= len {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let after_slash = i + 2;
            if bytes[after_slash..after_slash + tag_bytes.len()].eq_ignore_ascii_case(tag_bytes) {
                let end_name = after_slash + tag_bytes.len();
                if end_name == len
                    || bytes[end_name] == b'>'
                    || bytes[end_name].is_ascii_whitespace()
                    || bytes[end_name] == b'/'
                {
                    let content = &input[start..i];
                    let close_end = input[end_name..]
                        .find('>')
                        .map(|rel| end_name + rel + 1)
                        .unwrap_or(len);
                    return (content, close_end);
                }
            }
        }
        i += 1;
    }
    (&input[start..], len)
}

/// Decodes common named and numeric (`&#NNN;`, `&#xHHH;`) HTML entities.
pub fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        // Find ';' within a reasonable entity length (max 16 bytes)
        let semi_limit = after_amp.len().min(16);
        if let Some(semi) = after_amp.as_bytes()[..semi_limit]
            .iter()
            .position(|&b| b == b';')
        {
            let entity = &after_amp[..semi];
            if let Some(decoded) = decode_single_entity(entity) {
                out.push_str(&decoded);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        let ch = numeric_code_point(code);
        return Some(ch.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        let ch = numeric_code_point(code);
        return Some(ch.to_string());
    }
    let s = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00a0}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "bull" => "•",
        "middot" => "·",
        "laquo" => "«",
        "raquo" => "»",
        "times" => "×",
        "divide" => "÷",
        "plusmn" => "±",
        "deg" => "°",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        "sect" => "§",
        "para" => "¶",
        "iexcl" => "¡",
        "iquest" => "¿",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        "harr" => "↔",
        "spades" => "♠",
        "clubs" => "♣",
        "hearts" => "♥",
        "diams" => "♦",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "thinsp" => "\u{2009}",
        "shy" => "\u{00ad}",
        _ => return None,
    };
    Some(s.to_string())
}

fn numeric_code_point(code: u32) -> char {
    if code == 0 || (0xD800..=0xDFFF).contains(&code) || code > 0x10FFFF {
        '\u{FFFD}'
    } else {
        // Windows-1252 common remappings used in HTML5 for 0x80..=0x9F
        match code {
            0x80 => '€',
            0x82 => '‚',
            0x84 => '„',
            0x85 => '…',
            0x91 => '‘',
            0x92 => '’',
            0x93 => '“',
            0x94 => '”',
            0x95 => '•',
            0x96 => '–',
            0x97 => '—',
            0x99 => '™',
            _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_structure_and_lowercase() {
        let doc = parse_html("<!DOCTYPE html><HTML><BODY><DIV ID=\"x\" Disabled>Hello</DIV></BODY></HTML>");
        let div = doc.query_selector("#x").expect("missing div#x");
        assert_eq!(doc.tag(div), Some("div"));
        assert_eq!(doc.attr(div, "disabled"), Some(""));
        assert_eq!(doc.text_content(div), "Hello");
    }

    #[test]
    fn handles_void_and_raw_text_elements() {
        let doc = parse_html(
            r#"<html><head>
            <meta charset="utf-8">
            <link rel="stylesheet" href="a.css">
            <title>A &amp; B</title>
            </head><body>
            <p>Line1<br>Line2<hr><img src="x.png" alt="pic"><input name=q type="text"></p>
            <script>if (a < b && c > d) { const s = "</p>"; }</script>
            <textarea>1 &lt; 2</textarea>
            </body></html>"#,
        );
        assert_eq!(doc.title(), "A & B");
        assert_eq!(doc.find_all_by_tag("br").len(), 1);
        assert_eq!(doc.find_all_by_tag("hr").len(), 1);
        assert_eq!(doc.find_all_by_tag("img").len(), 1);
        let input = doc.query_selector("input").unwrap();
        assert_eq!(doc.attr(input, "name"), Some("q"));
        assert_eq!(doc.attr(input, "type"), Some("text"));
        // Raw script should not close </p> or break DOM.
        assert_eq!(doc.find_all_by_tag("script").len(), 1);
        let ta = doc.query_selector("textarea").unwrap();
        assert_eq!(doc.text_content(ta), "1 < 2");
    }

    #[test]
    fn handles_optional_closing_tags() {
        let doc = parse_html(
            r#"<p>First<p>Second<div>Block</div>
            <ul><li>One<li>Two<li>Three</ul>
            <table><tr><td>A<td>B<tr><th>C<th>D</table>
            <select><option>1<option selected>2</select>"#,
        );
        assert_eq!(doc.find_all_by_tag("p").len(), 2);
        let p0 = doc.find_all_by_tag("p")[0];
        assert_eq!(doc.text_content(p0), "First");
        let lis = doc.find_all_by_tag("li");
        assert_eq!(lis.len(), 3);
        assert_eq!(doc.text_content(lis[0]), "One");
        assert_eq!(doc.text_content(lis[1]), "Two");
        assert_eq!(doc.find_all_by_tag("tr").len(), 2);
        assert_eq!(doc.find_all_by_tag("td").len(), 2);
        assert_eq!(doc.find_all_by_tag("th").len(), 2);
        assert_eq!(doc.find_all_by_tag("option").len(), 2);
    }

    #[test]
    fn decodes_named_and_numeric_entities() {
        assert_eq!(
            decode_entities("&amp; &lt; &gt; &quot; &#39; &apos; &nbsp; &#65; &#x42; &mdash; &unknown;"),
            "& < > \" ' ' \u{00a0} A B — &unknown;"
        );
        assert_eq!(decode_entities("&#x1F600; &#999999999; &#xD800;"), "😀 \u{FFFD} \u{FFFD}");
        assert_eq!(decode_entities("a & b"), "a & b");
        // Multi-byte UTF-8 char straddling the 16-byte lookahead boundary must not panic.
        assert_eq!(decode_entities("a & 1234567890123—;ok"), "a & 1234567890123—;ok");
        assert_eq!(decode_entities("&123456789012345😀; &amp;"), "&123456789012345😀; &");
        assert_eq!(decode_entities("Cloudflare & MDN — docs 😀"), "Cloudflare & MDN — docs 😀");
    }

    #[test]
    fn malformed_html_never_panics() {
        let cases = [
            "",
            "<<<>>>",
            "</div",
            "<div attr=\"unclosed",
            "<!-- unclosed comment",
            "<script>unclosed script",
            "<div><span></div></span>",
            "<!doctype",
            "<?xml version='1.0'?>",
            "<a href=foo/bar/baz>link",
            "<div class='a' class='b'>dup</div>",
            "<div 😀='utf8'>ok</div>",
        ];
        for html in cases {
            let doc = parse_html(html);
            let _ = doc.text_content(doc.root);
        }
        // Deep nesting stress test
        let deep = format!("{}hi{}", "<div>".repeat(2000), "</div>".repeat(2000));
        let doc = parse_html(&deep);
        assert!(doc.text_content(doc.root).contains("hi"));
    }

    #[test]
    fn attributes_quoted_unquoted_boolean() {
        let doc = parse_html(r#"<input type="text" name='user' value=alice readonly data-x=1/2 />"#);
        let inp = doc.query_selector("input").unwrap();
        assert_eq!(doc.attr(inp, "type"), Some("text"));
        assert_eq!(doc.attr(inp, "name"), Some("user"));
        assert_eq!(doc.attr(inp, "value"), Some("alice"));
        assert_eq!(doc.attr(inp, "readonly"), Some(""));
        assert_eq!(doc.attr(inp, "data-x"), Some("1/2"));
    }
}
