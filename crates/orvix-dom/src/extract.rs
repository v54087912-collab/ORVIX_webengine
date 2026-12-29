use crate::css::Display;
use crate::dom::{collapse_whitespace, Document, NodeId, NodeKind};

/// Interactive element reference exposed to AI agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementRef {
    pub ref_id: usize,
    pub node_id: NodeId,
    pub role: String,
    pub tag: String,
    pub text: String,
    pub href: Option<String>,
    pub name: Option<String>,
    pub input_type: Option<String>,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    pub form_id: Option<NodeId>,
    pub checked: bool,
}

/// Field belonging to an HTML `<form>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormField {
    pub node_id: NodeId,
    pub name: String,
    pub input_type: String,
    pub value: String,
    pub checked: bool,
    pub is_submit: bool,
}

/// Extracted metadata for an HTML `<form>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormInfo {
    pub node_id: NodeId,
    pub action: String,
    pub method: String,
    pub fields: Vec<FormField>,
}

/// Token-efficient representation of a parsed web page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub text: String,
    pub markdown: String,
    pub elements: Vec<ElementRef>,
    pub links: Vec<(String, String)>,
    pub forms: Vec<FormInfo>,
}

/// Resolves `href` relative to `base` following standard RFC 3986 rules.
pub fn resolve_url(base: &str, href: &str) -> String {
    let href = href.trim();
    let base = base.trim();
    if href.is_empty() {
        return strip_fragment(base).to_string();
    }
    if has_scheme(href) {
        return href.to_string();
    }
    if base.is_empty() {
        return href.to_string();
    }
    if href.starts_with('#') {
        return format!("{}{}", strip_fragment(base), href);
    }
    if href.starts_with('?') {
        return format!("{}{}", strip_query_and_fragment(base), href);
    }
    if href.starts_with("//") {
        let scheme = base.split_once(':').map(|(s, _)| s).unwrap_or("https");
        return format!("{}:{}", scheme, href);
    }

    let (scheme_auth, base_path) = split_scheme_authority_and_path(base);
    if href.starts_with('/') {
        let (path_part, suffix) = split_path_and_suffix(href);
        let norm = normalize_path(path_part);
        return format!("{}{}{}", scheme_auth, norm, suffix);
    }

    let base_dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    let (href_path, suffix) = split_path_and_suffix(href);
    let combined = format!("{}{}", base_dir, href_path);
    let norm = normalize_path(&combined);
    format!("{}{}{}", scheme_auth, norm, suffix)
}

fn has_scheme(url: &str) -> bool {
    let bytes = url.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' {
            return i > 0;
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.') {
            return false;
        }
    }
    false
}

fn strip_fragment(url: &str) -> &str {
    url.split_once('#').map(|(u, _)| u).unwrap_or(url)
}

fn strip_query_and_fragment(url: &str) -> &str {
    let no_frag = strip_fragment(url);
    no_frag.split_once('?').map(|(u, _)| u).unwrap_or(no_frag)
}

fn split_path_and_suffix(url: &str) -> (&str, &str) {
    let q = url.find('?');
    let f = url.find('#');
    let split = match (q, f) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match split {
        Some(idx) => (&url[..idx], &url[idx..]),
        None => (url, ""),
    }
}

fn split_scheme_authority_and_path(url: &str) -> (&str, &str) {
    let no_suffix = strip_query_and_fragment(url);
    if let Some(idx) = no_suffix.find("://") {
        let after_scheme = idx + 3;
        if let Some(slash_rel) = no_suffix[after_scheme..].find('/') {
            let split = after_scheme + slash_rel;
            (&no_suffix[..split], &no_suffix[split..])
        } else {
            (no_suffix, "/")
        }
    } else if let Some(slash) = no_suffix.find('/') {
        (&no_suffix[..slash], &no_suffix[slash..])
    } else {
        ("", no_suffix)
    }
}

fn normalize_path(path: &str) -> String {
    let leading_slash = path.starts_with('/');
    let trailing_slash = path.ends_with('/') && path.len() > 1;
    let mut segments: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            s => segments.push(s),
        }
    }
    let mut out = String::new();
    if leading_slash {
        out.push('/');
    }
    out.push_str(&segments.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() && leading_slash {
        out.push('/');
    }
    out
}

/// Percent-encodes a string for URL queries / `application/x-www-form-urlencoded` bodies.
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

#[inline]
fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}

/// Encodes key/value pairs into `k1=v1&k2=v2`.
pub fn encode_form_fields(fields: &[(String, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Controls which text buffers [`build_snapshot_with_options`] populates.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ExtractMode {
    #[default]
    Both,
    MarkdownOnly,
    TextOnly,
}

/// Options controlling DOM-to-snapshot extraction for AI/scraping workflows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractOptions {
    /// Strip boilerplate chrome (`<nav>`, `<footer>`, `<aside>`, `aria-hidden`, nav roles)
    /// and prefer `<main>` or the largest `<article>` when present.
    pub main_only: bool,
    /// Skip allocating interactive `ElementRef` and `FormInfo` vectors (AI scraping fast path).
    pub skip_interactive: bool,
    /// Skip building unused `text` or `markdown` buffer in single-output modes.
    pub mode: ExtractMode,
}

/// Zero-JS structured metadata extracted directly from HTML tags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructuredData {
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub og: Vec<(String, String)>,
    pub json_ld: Vec<String>,
    pub embedded_json: Vec<(String, String)>,
}

/// Builds a [`PageSnapshot`] containing clean text, markdown, numbered interactive elements,
/// links, and form metadata.
pub fn build_snapshot(doc: &Document, base_url: &str) -> PageSnapshot {
    build_snapshot_with_options(doc, base_url, ExtractOptions::default())
}

/// Builds a [`PageSnapshot`] with configurable extraction options (such as `main_only`).
pub fn build_snapshot_with_options(
    doc: &Document,
    base_url: &str,
    options: ExtractOptions,
) -> PageSnapshot {
    let effective_base = match doc.base_url() {
        Some(ref b) => resolve_url(base_url, b),
        None => base_url.to_string(),
    };
    let title = doc.title();
    let root_id = if options.main_only {
        find_main_content_root(doc).unwrap_or(doc.root)
    } else {
        doc.root
    };

    let mut text_buf = String::new();
    let mut md_buf = String::new();
    let mut elements = Vec::new();
    let mut links = Vec::new();
    let mut list_stack: Vec<ListKind> = Vec::new();
    let mut form_stack: Vec<NodeId> = Vec::new();
    let emit_text = matches!(options.mode, ExtractMode::Both | ExtractMode::TextOnly);
    let emit_md = matches!(options.mode, ExtractMode::Both | ExtractMode::MarkdownOnly);
    let mut ctx = ExtractCtx {
        doc,
        base_url: &effective_base,
        text: &mut text_buf,
        md: &mut md_buf,
        elements: &mut elements,
        links: &mut links,
        list_stack: &mut list_stack,
        form_stack: &mut form_stack,
        blockquote_depth: 0,
        in_pre: false,
        main_only: options.main_only,
        skip_interactive: options.skip_interactive,
        emit_text,
        emit_md,
    };

    extract_node(&mut ctx, root_id);

    let forms = if options.skip_interactive {
        Vec::new()
    } else {
        extract_forms(doc, &effective_base)
    };

    PageSnapshot {
        url: base_url.to_string(),
        title,
        text: if emit_text { clean_multiline(&text_buf) } else { String::new() },
        markdown: if emit_md { clean_multiline(&md_buf) } else { String::new() },
        elements,
        links,
        forms,
    }
}

/// Truncates `s` to at most `max_chars` Unicode scalar values on a valid UTF-8 boundary,
/// appending a compact marker when truncated.
pub fn truncate_to_chars(s: &str, max_chars: usize) -> String {
    const MARKER: &str = "\n…[truncated]";
    if max_chars == 0 {
        return String::new();
    }
    let mut count = 0usize;
    for (idx, _) in s.char_indices() {
        if count == max_chars {
            let mut out = String::with_capacity(idx + MARKER.len());
            out.push_str(s[..idx].trim_end());
            out.push_str(MARKER);
            return out;
        }
        count += 1;
    }
    s.to_string()
}

/// Splits Markdown into RAG-friendly chunks of up to `max_chars` characters,
/// preferring heading boundaries (`# `..`###### `) and paragraph breaks.
pub fn chunk_markdown(md: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || md.trim().is_empty() {
        return Vec::new();
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;

    for block in md.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let block_len = block.chars().count();
        let is_heading = block.starts_with('#')
            && block
                .bytes()
                .take_while(|&b| b == b'#')
                .count()
                <= 6
            && block.as_bytes().get(block.bytes().take_while(|&b| b == b'#').count()) == Some(&b' ');

        let sep_len = if current.is_empty() { 0 } else { 2 };
        let should_flush = !current.is_empty()
            && ((is_heading && current_len >= max_chars / 3)
                || current_len + sep_len + block_len > max_chars);

        if should_flush {
            chunks.push(current.trim().to_string());
            current.clear();
            current_len = 0;
        }

        if block_len > max_chars && current.is_empty() {
            // Hard-split oversized single blocks on UTF-8 char boundaries.
            let mut start = 0usize;
            let mut chars_in_slice = 0usize;
            for (idx, ch) in block.char_indices() {
                if chars_in_slice == max_chars {
                    let piece = block[start..idx].trim();
                    if !piece.is_empty() {
                        chunks.push(piece.to_string());
                    }
                    start = idx;
                    chars_in_slice = 0;
                }
                let _ = ch;
                chars_in_slice += 1;
            }
            let tail = block[start..].trim();
            if !tail.is_empty() {
                current.push_str(tail);
                current_len = tail.chars().count();
            }
        } else {
            if !current.is_empty() {
                current.push_str("\n\n");
                current_len += 2;
            }
            current.push_str(block);
            current_len += block_len;
        }
    }

    if !current.trim().is_empty() {
        chunks.push(current.trim().to_string());
    }
    chunks
}

/// Extracts all `<loc>...</loc>` URLs from an XML sitemap or sitemap index.
/// Handles XML comments, CDATA sections, and standard XML entities (`&amp;`, etc.).
pub fn extract_sitemap_urls(xml: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let mut rest = xml;
    while !rest.is_empty() {
        // Skip XML comments so commented-out `<loc>` entries are ignored.
        if let Some(comment_pos) = rest.find("<!--") {
            let loc_pos = find_ascii_ci(rest, "<loc");
            if loc_pos.map(|lp| comment_pos < lp).unwrap_or(true) {
                rest = match rest[comment_pos + 4..].find("-->") {
                    Some(end) => &rest[comment_pos + 4 + end + 3..],
                    None => break,
                };
                continue;
            }
        }
        let Some(open_start) = find_ascii_ci(rest, "<loc") else {
            break;
        };
        let after_tag = &rest[open_start + 4..];
        let Some(first_ch) = after_tag.as_bytes().first().copied() else {
            break;
        };
        if !matches!(first_ch, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
            rest = after_tag;
            continue;
        }
        let Some(gt) = after_tag.find('>') else {
            break;
        };
        let inner_start = &after_tag[gt + 1..];
        let Some(close_pos) = find_ascii_ci(inner_start, "</loc>") else {
            break;
        };
        let raw_inner = inner_start[..close_pos].trim();
        let un_cdata = raw_inner
            .strip_prefix("<![CDATA[")
            .and_then(|s| s.strip_suffix("]]>"))
            .unwrap_or(raw_inner)
            .trim();
        let decoded = unescape_xml_entities(un_cdata);
        if !decoded.is_empty() {
            urls.push(decoded);
        }
        rest = &inner_start[close_pos + 6..];
    }
    urls
}

fn find_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    for i in 0..=(h.len() - n.len()) {
        let mut matched = true;
        for j in 0..n.len() {
            if h[i + j].to_ascii_lowercase() != n[j] {
                matched = false;
                break;
            }
        }
        if matched {
            return Some(i);
        }
    }
    None
}

fn unescape_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Fast-path link extractor that skips building full text, markdown, elements, and forms.
pub fn extract_links_only(
    doc: &Document,
    base_url: &str,
    main_only: bool,
) -> Vec<(String, String)> {
    let effective_base = match doc.base_url() {
        Some(ref b) => resolve_url(base_url, b),
        None => base_url.to_string(),
    };
    let root_id = if main_only {
        find_main_content_root(doc).unwrap_or(doc.root)
    } else {
        doc.root
    };
    let mut links = Vec::new();
    let mut stack = vec![root_id];
    while let Some(id) = stack.pop() {
        if is_hidden_node(doc, id) || (main_only && is_boilerplate_node(doc, id)) {
            continue;
        }
        let Some(node) = doc.get(id) else {
            continue;
        };
        if let NodeKind::Element { tag, .. } = &node.kind {
            if tag == "a" {
                if let Some(href) = doc.attr(id, "href") {
                    let resolved = resolve_url(&effective_base, href);
                    let raw_text = collapse_whitespace(&doc.text_content(id));
                    let label = if raw_text.is_empty() {
                        doc.attr(id, "aria-label")
                            .or_else(|| doc.attr(id, "title"))
                            .unwrap_or("")
                            .to_string()
                    } else {
                        raw_text
                    };
                    links.push((label, resolved));
                }
                continue;
            }
        }
        for &child in doc.children(id).iter().rev() {
            stack.push(child);
        }
    }
    links
}

/// Strips repeated Markdown paragraphs/blocks seen across multiple crawled pages.
/// Blocks shorter than `min_chars` are preserved so short headings/tokens are never dropped.
pub fn strip_repeated_blocks(
    md: &str,
    seen: &mut std::collections::HashMap<u64, usize>,
    min_chars: usize,
    threshold: usize,
) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for block in md.split("\n\n") {
        let trimmed = block.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() < min_chars {
            kept.push(trimmed);
            continue;
        }
        let mut h: u64 = 0xcbf29ce484222325;
        for b in trimmed.bytes() {
            let norm = if b.is_ascii_whitespace() { b' ' } else { b.to_ascii_lowercase() };
            h ^= norm as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let count = seen.entry(h).or_insert(0);
        *count += 1;
        if *count <= threshold {
            kept.push(trimmed);
        }
    }
    kept.join("\n\n")
}

/// Extracts clean `(text, markdown)` exclusively from elements matching `selector`.
pub fn extract_selector_content(
    doc: &Document,
    base_url: &str,
    selector: &str,
    options: ExtractOptions,
) -> (String, String) {
    let effective_base = match doc.base_url() {
        Some(ref b) => resolve_url(base_url, b),
        None => base_url.to_string(),
    };
    let matches = doc.query_selector_all(selector);
    if matches.is_empty() {
        return (String::new(), String::new());
    }
    let mut text_buf = String::new();
    let mut md_buf = String::new();
    let mut elements = Vec::new();
    let mut links = Vec::new();
    let mut list_stack: Vec<ListKind> = Vec::new();
    let mut form_stack: Vec<NodeId> = Vec::new();
    let mut ctx = ExtractCtx {
        doc,
        base_url: &effective_base,
        text: &mut text_buf,
        md: &mut md_buf,
        elements: &mut elements,
        links: &mut links,
        list_stack: &mut list_stack,
        form_stack: &mut form_stack,
        blockquote_depth: 0,
        in_pre: false,
        main_only: options.main_only,
        skip_interactive: true,
        emit_text: matches!(options.mode, ExtractMode::Both | ExtractMode::TextOnly),
        emit_md: matches!(options.mode, ExtractMode::Both | ExtractMode::MarkdownOnly),
    };
    for node_id in matches {
        if ctx.emit_text { ensure_blank_line(ctx.text); }
        if ctx.emit_md { ensure_blank_line(ctx.md); }
        extract_node(&mut ctx, node_id);
    }
    (clean_multiline(&text_buf), clean_multiline(&md_buf))
}

/// Extracts metadata, OpenGraph tags, `<script type="application/ld+json">`, and common
/// embedded JSON state blobs (`__NEXT_DATA__`, `__NUXT_DATA__`, `__INITIAL_STATE__`)
/// directly from HTML without running JavaScript.
pub fn extract_structured_data(doc: &Document, base_url: &str) -> StructuredData {
    let mut data = StructuredData::default();
    let mut stack = vec![doc.root];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get(id) else {
            continue;
        };
        if let NodeKind::Element { tag, attrs, .. } = &node.kind {
            match tag.as_str() {
                "meta" => {
                    let content = attrs
                        .iter()
                        .find(|(k, _)| k == "content")
                        .map(|(_, v)| v.trim())
                        .filter(|v| !v.is_empty());
                    if let Some(content) = content {
                        let name = attrs
                            .iter()
                            .find(|(k, _)| k == "name")
                            .map(|(_, v)| v.to_ascii_lowercase());
                        let prop = attrs
                            .iter()
                            .find(|(k, _)| k == "property")
                            .map(|(_, v)| v.to_ascii_lowercase());
                        if let Some(ref n) = name {
                            if n == "description" && data.description.is_none() {
                                data.description = Some(content.to_string());
                            } else if n.starts_with("twitter:") {
                                data.og.push((n.clone(), content.to_string()));
                            }
                        }
                        if let Some(ref p) = prop {
                            if p == "og:description" && data.description.is_none() {
                                data.description = Some(content.to_string());
                            }
                            if p.starts_with("og:") || p.starts_with("article:") {
                                data.og.push((p.clone(), content.to_string()));
                            }
                        }
                    }
                }
                "link" => {
                    if data.canonical.is_none() {
                        let is_canonical = attrs
                            .iter()
                            .find(|(k, _)| k == "rel")
                            .map(|(_, v)| {
                                v.split_ascii_whitespace()
                                    .any(|tok| tok.eq_ignore_ascii_case("canonical"))
                            })
                            .unwrap_or(false);
                        if is_canonical {
                            if let Some((_, href)) = attrs.iter().find(|(k, _)| k == "href") {
                                let trimmed = href.trim();
                                if !trimmed.is_empty() {
                                    data.canonical = Some(resolve_url(base_url, trimmed));
                                }
                            }
                        }
                    }
                }
                "script" => {
                    let stype = attrs
                        .iter()
                        .find(|(k, _)| k == "type")
                        .map(|(_, v)| v.trim().to_ascii_lowercase());
                    let sid = attrs
                        .iter()
                        .find(|(k, _)| k == "id")
                        .map(|(_, v)| v.trim());
                    let base_type = stype
                        .as_deref()
                        .map(|t| t.split(';').next().unwrap_or(t).trim());
                    if base_type == Some("application/ld+json") {
                        let body = raw_element_text(doc, id);
                        let trimmed = body.trim();
                        if !trimmed.is_empty() {
                            data.json_ld.push(trimmed.to_string());
                        }
                    } else if matches!(
                        sid,
                        Some("__NEXT_DATA__") | Some("__NUXT_DATA__") | Some("__INITIAL_STATE__")
                    ) || (base_type == Some("application/json") && sid.is_some())
                    {
                        let key = sid.unwrap_or("json").to_string();
                        let body = raw_element_text(doc, id);
                        let trimmed = body.trim();
                        if !trimmed.is_empty() {
                            data.embedded_json.push((key, trimmed.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }
        let children = doc.children(id);
        for &child in children.iter().rev() {
            stack.push(child);
        }
    }
    data
}

fn raw_element_text(doc: &Document, id: NodeId) -> String {
    let mut out = String::new();
    for &child in doc.children(id) {
        if let Some(NodeKind::Text(t)) = doc.get(child).map(|n| &n.kind) {
            out.push_str(t);
        }
    }
    out
}

/// Heuristic detector for client-rendered SPA shells (very little static text,
/// at least one `<script>`, and a known root mount element).
pub fn is_spa_shell(doc: &Document) -> bool {
    if !doc.has_tag("script") {
        return false;
    }
    let mut has_mount = false;
    let mut visible_chars = 0usize;
    let mut stack = vec![doc.root];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get(id) else {
            continue;
        };
        match &node.kind {
            NodeKind::Element { tag, attrs, .. } => {
                if matches!(
                    tag.as_str(),
                    "head" | "script" | "style" | "meta" | "link" | "title" | "template" | "noscript" | "svg"
                ) {
                    continue;
                }
                if !has_mount {
                    if let Some((_, elem_id)) = attrs.iter().find(|(k, _)| k == "id") {
                        if matches!(
                            elem_id.as_str(),
                            "root" | "app" | "__next" | "__nuxt" | "svelte"
                        ) {
                            has_mount = true;
                        }
                    } else if attrs.iter().any(|(k, _)| k == "ng-version") {
                        has_mount = true;
                    }
                }
                for &child in doc.children(id).iter().rev() {
                    stack.push(child);
                }
            }
            NodeKind::Text(t) => {
                visible_chars += t.chars().filter(|c| !c.is_whitespace()).count();
                if visible_chars >= 120 {
                    return false;
                }
            }
            NodeKind::Document | NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => {
                for &child in doc.children(id).iter().rev() {
                    stack.push(child);
                }
            }
            _ => {}
        }
    }
    has_mount && visible_chars < 120
}

fn find_main_content_root(doc: &Document) -> Option<NodeId> {
    let mut best_main: Option<(NodeId, usize)> = None;
    let mut best_article: Option<(NodeId, usize)> = None;
    let mut stack = vec![doc.root];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get(id) else {
            continue;
        };
        if let NodeKind::Element { tag, .. } = &node.kind {
            if matches!(tag.as_str(), "head" | "script" | "style" | "template") {
                continue;
            }
            if tag == "main" {
                let len = doc.text_content(id).trim().len();
                if len >= 80 && best_main.map(|(_, b)| len > b).unwrap_or(true) {
                    best_main = Some((id, len));
                }
                continue;
            }
            if tag == "article" {
                let len = doc.text_content(id).trim().len();
                if len >= 80 && best_article.map(|(_, b)| len > b).unwrap_or(true) {
                    best_article = Some((id, len));
                }
            }
        }
        for &child in doc.children(id).iter().rev() {
            stack.push(child);
        }
    }
    best_main.or(best_article).map(|(id, _)| id)
}

fn is_boilerplate_node(doc: &Document, id: NodeId) -> bool {
    let Some(node) = doc.get(id) else {
        return false;
    };
    let NodeKind::Element { tag, attrs, .. } = &node.kind else {
        return false;
    };
    if matches!(tag.as_str(), "nav" | "footer" | "aside" | "noscript" | "svg") {
        return true;
    }
    for (k, v) in attrs {
        if k == "aria-hidden" && v.eq_ignore_ascii_case("true") {
            return true;
        }
        if k == "role"
            && matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "navigation" | "banner" | "contentinfo" | "complementary" | "search"
            )
        {
            return true;
        }
    }
    false
}

#[derive(Copy, Clone, Debug)]
enum ListKind {
    Unordered,
    Ordered(usize),
}

struct ExtractCtx<'a> {
    doc: &'a Document,
    base_url: &'a str,
    text: &'a mut String,
    md: &'a mut String,
    elements: &'a mut Vec<ElementRef>,
    links: &'a mut Vec<(String, String)>,
    list_stack: &'a mut Vec<ListKind>,
    form_stack: &'a mut Vec<NodeId>,
    blockquote_depth: usize,
    in_pre: bool,
    main_only: bool,
    skip_interactive: bool,
    emit_text: bool,
    emit_md: bool,
}

fn is_hidden_node(doc: &Document, id: NodeId) -> bool {
    let Some(node) = doc.get(id) else {
        return true;
    };
    match &node.kind {
        NodeKind::Element { tag, computed, attrs } => {
            if computed.display == Display::None {
                return true;
            }
            if matches!(
                tag.as_str(),
                "head" | "script" | "style" | "meta" | "link" | "title" | "template" | "base"
            ) {
                return true;
            }
            if attrs.iter().any(|(k, _)| k == "hidden") {
                return true;
            }
            if let Some((_, style_val)) = attrs.iter().find(|(k, _)| k == "style") {
                if inline_style_hides_element(style_val) {
                    return true;
                }
            }
            false
        }
        NodeKind::Comment(_) => true,
        NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => false,
        _ => false,
    }
}

fn inline_style_hides_element(style: &str) -> bool {
    for decl in style.split(';') {
        if let Some((prop, val)) = decl.split_once(':') {
            if prop.trim().eq_ignore_ascii_case("display")
                && val.trim().eq_ignore_ascii_case("none")
            {
                return true;
            }
        }
    }
    false
}

fn extract_node(ctx: &mut ExtractCtx<'_>, id: NodeId) {
    if is_hidden_node(ctx.doc, id) {
        return;
    }
    if ctx.main_only && is_boilerplate_node(ctx.doc, id) {
        return;
    }
    let Some(node) = ctx.doc.get(id) else {
        return;
    };
    match &node.kind {
        NodeKind::Document | NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => {
            for &child in ctx.doc.children(id) {
                extract_node(ctx, child);
            }
        }
        NodeKind::Text(t) => {
            if ctx.in_pre {
                if ctx.emit_text { ctx.text.push_str(t); }
                if ctx.emit_md { ctx.md.push_str(t); }
            } else {
                if ctx.emit_text { append_inline_text(ctx.text, t); }
                if ctx.emit_md { append_inline_text(ctx.md, t); }
            }
        }
        NodeKind::Comment(_) => {}
        NodeKind::Element { tag, computed, .. } => {
            let tag = tag.as_str();
            let children_owned = ctx.doc.composed_children(id);
            let children = &children_owned;
            let current_form = find_element_form(ctx.doc, id, ctx.form_stack.last().copied());

            match tag {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md {
                        ensure_blank_line(ctx.md);
                        let level = tag.as_bytes()[1].saturating_sub(b'0') as usize;
                        for _ in 0..level {
                            ctx.md.push('#');
                        }
                        ctx.md.push(' ');
                    }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                }
                "br" => {
                    if ctx.emit_text { ctx.text.push('\n'); }
                    if ctx.emit_md { ctx.md.push('\n'); }
                }
                "hr" => {
                    if ctx.emit_text { ensure_blank_line(ctx.text); ctx.text.push_str("---\n"); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); ctx.md.push_str("---\n\n"); }
                }
                "p" => {
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                }
                "ul" => {
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                    ctx.list_stack.push(ListKind::Unordered);
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    ctx.list_stack.pop();
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                }
                "ol" => {
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                    ctx.list_stack.push(ListKind::Ordered(1));
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    ctx.list_stack.pop();
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                }
                "li" => {
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                    let indent = "  ".repeat(ctx.list_stack.len().saturating_sub(1));
                    let bullet = match ctx.list_stack.last_mut() {
                        Some(ListKind::Ordered(n)) => {
                            let b = format!("{}. ", *n);
                            *n += 1;
                            b
                        }
                        _ => "- ".to_string(),
                    };
                    if ctx.emit_text {
                        ctx.text.push_str(&indent);
                        ctx.text.push_str(&bullet);
                    }
                    if ctx.emit_md {
                        ctx.md.push_str(&indent);
                        ctx.md.push_str(&bullet);
                    }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                }
                "blockquote" => {
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                    ctx.blockquote_depth += 1;
                    if ctx.emit_md {
                        for _ in 0..ctx.blockquote_depth {
                            ctx.md.push_str("> ");
                        }
                    }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    ctx.blockquote_depth -= 1;
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md { ensure_blank_line(ctx.md); }
                }
                "pre" => {
                    if ctx.emit_text { ensure_blank_line(ctx.text); }
                    if ctx.emit_md {
                        ensure_blank_line(ctx.md);
                        ctx.md.push_str("```\n");
                    }
                    let prev_pre = ctx.in_pre;
                    ctx.in_pre = true;
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    ctx.in_pre = prev_pre;
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md {
                        ensure_newline(ctx.md);
                        ctx.md.push_str("```\n\n");
                    }
                }
                "form" => {
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                    ctx.form_stack.push(id);
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    ctx.form_stack.pop();
                    if ctx.emit_text { ensure_newline(ctx.text); }
                    if ctx.emit_md { ensure_newline(ctx.md); }
                }
                "a" => {
                    let href_raw = ctx.doc.attr(id, "href");
                    let link_text = collapse_whitespace(&ctx.doc.text_content(id));
                    if let Some(href) = href_raw {
                        let resolved = resolve_url(ctx.base_url, href);
                        let ref_id = ctx.elements.len() + 1;
                        let display_text = if link_text.is_empty() {
                            ctx.doc
                                .attr(id, "aria-label")
                                .or_else(|| ctx.doc.attr(id, "title"))
                                .unwrap_or("")
                                .to_string()
                        } else {
                            link_text.clone()
                        };
                        if !ctx.skip_interactive {
                            ctx.elements.push(ElementRef {
                                ref_id,
                                node_id: id,
                                role: "link".to_string(),
                                tag: "a".to_string(),
                                text: display_text.clone(),
                                href: Some(resolved.clone()),
                                name: ctx.doc.attr(id, "name").map(str::to_string),
                                input_type: None,
                                value: None,
                                placeholder: None,
                                form_id: current_form,
                                checked: false,
                            });
                        }
                        ctx.links.push((display_text.clone(), resolved.clone()));

                        let md_label = if display_text.is_empty() {
                            resolved.as_str()
                        } else {
                            display_text.as_str()
                        };
                        if ctx.emit_text { append_inline_text(ctx.text, &link_text); }
                        if ctx.emit_md {
                            ctx.md.push('[');
                            ctx.md.push_str(md_label);
                            ctx.md.push_str("](");
                            ctx.md.push_str(&resolved);
                            ctx.md.push(')');
                        }
                    } else {
                        for &c in children {
                            extract_node(ctx, c);
                        }
                    }
                }
                "button" => {
                    let btn_text = collapse_whitespace(&ctx.doc.text_content(id));
                    let label = if btn_text.is_empty() {
                        ctx.doc
                            .attr(id, "aria-label")
                            .or_else(|| ctx.doc.attr(id, "value"))
                            .unwrap_or("")
                            .to_string()
                    } else {
                        btn_text
                    };
                    if !ctx.skip_interactive {
                        let ref_id = ctx.elements.len() + 1;
                        ctx.elements.push(ElementRef {
                            ref_id,
                            node_id: id,
                            role: "button".to_string(),
                            tag: "button".to_string(),
                            text: label.clone(),
                            href: None,
                            name: ctx.doc.attr(id, "name").map(str::to_string),
                            input_type: ctx
                                .doc
                                .attr(id, "type")
                                .map(|t| t.to_ascii_lowercase())
                                .or_else(|| Some("submit".to_string())),
                            value: ctx.doc.attr(id, "value").map(str::to_string),
                            placeholder: None,
                            form_id: current_form,
                            checked: false,
                        });
                    }
                    if !label.is_empty() {
                        if ctx.emit_text { append_inline_text(ctx.text, &label); }
                        if ctx.emit_md { append_inline_text(ctx.md, &label); }
                    }
                }
                "input" => {
                    let input_type = ctx
                        .doc
                        .attr(id, "type")
                        .unwrap_or("text")
                        .to_ascii_lowercase();
                    if input_type == "hidden" {
                        return;
                    }
                    let role = match input_type.as_str() {
                        "submit" | "button" | "reset" | "image" => "button",
                        "checkbox" => "checkbox",
                        "radio" => "radio",
                        _ => "textbox",
                    };
                    let value = ctx.doc.attr(id, "value").map(str::to_string);
                    let placeholder = ctx.doc.attr(id, "placeholder").map(str::to_string);
                    let checked = ctx.doc.attr(id, "checked").is_some();
                    let label = ctx
                        .doc
                        .attr(id, "aria-label")
                        .map(str::to_string)
                        .or_else(|| {
                            if role == "button" {
                                value.clone()
                            } else {
                                placeholder.clone()
                            }
                        })
                        .unwrap_or_default();
                    if !ctx.skip_interactive {
                        let ref_id = ctx.elements.len() + 1;
                        ctx.elements.push(ElementRef {
                            ref_id,
                            node_id: id,
                            role: role.to_string(),
                            tag: "input".to_string(),
                            text: label.clone(),
                            href: None,
                            name: ctx.doc.attr(id, "name").map(str::to_string),
                            input_type: Some(input_type),
                            value,
                            placeholder,
                            form_id: current_form,
                            checked,
                        });
                    }
                    if role == "button" && !label.is_empty() {
                        if ctx.emit_text { append_inline_text(ctx.text, &label); }
                        if ctx.emit_md { append_inline_text(ctx.md, &label); }
                    }
                }
                "textarea" => {
                    if !ctx.skip_interactive {
                        let val = ctx.doc.text_content(id);
                        let placeholder = ctx.doc.attr(id, "placeholder").map(str::to_string);
                        let label = ctx
                            .doc
                            .attr(id, "aria-label")
                            .map(str::to_string)
                            .or_else(|| placeholder.clone())
                            .unwrap_or_default();
                        let ref_id = ctx.elements.len() + 1;
                        ctx.elements.push(ElementRef {
                            ref_id,
                            node_id: id,
                            role: "textbox".to_string(),
                            tag: "textarea".to_string(),
                            text: label,
                            href: None,
                            name: ctx.doc.attr(id, "name").map(str::to_string),
                            input_type: Some("textarea".to_string()),
                            value: Some(val),
                            placeholder,
                            form_id: current_form,
                            checked: false,
                        });
                    }
                }
                "select" => {
                    if !ctx.skip_interactive {
                        let selected_val = selected_option_value(ctx.doc, id);
                        let ref_id = ctx.elements.len() + 1;
                        ctx.elements.push(ElementRef {
                            ref_id,
                            node_id: id,
                            role: "select".to_string(),
                            tag: "select".to_string(),
                            text: ctx
                                .doc
                                .attr(id, "aria-label")
                                .unwrap_or("")
                                .to_string(),
                            href: None,
                            name: ctx.doc.attr(id, "name").map(str::to_string),
                            input_type: Some("select".to_string()),
                            value: selected_val,
                            placeholder: None,
                            form_id: current_form,
                            checked: false,
                        });
                    }
                }
                "label" => {
                    if !ctx.skip_interactive {
                        let label_text = collapse_whitespace(&ctx.doc.text_content(id));
                        if !label_text.is_empty() {
                            let ref_id = ctx.elements.len() + 1;
                            ctx.elements.push(ElementRef {
                                ref_id,
                                node_id: id,
                                role: "label".to_string(),
                                tag: "label".to_string(),
                                text: label_text,
                                href: None,
                                name: ctx.doc.attr(id, "for").map(str::to_string),
                                input_type: None,
                                value: None,
                                placeholder: None,
                                form_id: current_form,
                                checked: false,
                            });
                        }
                    }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                }
                "td" | "th" => {
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    if ctx.emit_text && !ctx.text.ends_with('\t') && !ctx.text.ends_with('\n') && !ctx.text.is_empty() {
                        ctx.text.push(' ');
                    }
                    if ctx.emit_md && !ctx.md.ends_with(' ') && !ctx.md.ends_with('\n') && !ctx.md.is_empty() {
                        ctx.md.push(' ');
                    }
                }
                _ => {
                    let is_block = matches!(
                        computed.display,
                        Display::Block
                            | Display::Flex
                            | Display::Grid
                            | Display::InlineGrid
                            | Display::ListItem
                            | Display::Table
                            | Display::InlineTable
                            | Display::TableRow
                            | Display::TableCaption
                    ) || is_semantic_block(tag);
                    if is_block {
                        if ctx.emit_text { ensure_newline(ctx.text); }
                        if ctx.emit_md { ensure_newline(ctx.md); }
                    }
                    for &c in children {
                        extract_node(ctx, c);
                    }
                    if is_block {
                        if ctx.emit_text { ensure_newline(ctx.text); }
                        if ctx.emit_md { ensure_newline(ctx.md); }
                    }
                }
            }
        }
    }
}

fn is_semantic_block(tag: &str) -> bool {
    matches!(
        tag,
        "div" | "section"
            | "article"
            | "nav"
            | "header"
            | "footer"
            | "main"
            | "aside"
            | "table"
            | "tr"
            | "fieldset"
            | "figure"
            | "figcaption"
            | "dl"
            | "dt"
            | "dd"
    )
}

fn append_inline_text(buf: &mut String, raw: &str) {
    let mut last_ws = buf.is_empty() || buf.ends_with('\n') || buf.ends_with(' ') || buf.ends_with('\t');
    for ch in raw.chars() {
        if ch.is_whitespace() || ch == '\u{00a0}' {
            if !last_ws {
                buf.push(' ');
                last_ws = true;
            }
        } else {
            buf.push(ch);
            last_ws = false;
        }
    }
}

fn ensure_newline(buf: &mut String) {
    while buf.ends_with(' ') {
        buf.pop();
    }
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
}

fn ensure_blank_line(buf: &mut String) {
    while buf.ends_with(' ') {
        buf.pop();
    }
    if buf.is_empty() {
        return;
    }
    if buf.ends_with("\n\n") {
        return;
    }
    if buf.ends_with('\n') {
        buf.push('\n');
    } else {
        buf.push_str("\n\n");
    }
}

fn clean_multiline(raw: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut prev_blank = true;
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !prev_blank {
                lines.push("");
                prev_blank = true;
            }
        } else {
            lines.push(trimmed);
            prev_blank = false;
        }
    }
    while lines.last() == Some(&"") {
        lines.pop();
    }
    lines.join("\n")
}

/// Formats a [`PageSnapshot`] into a compact, token-efficient text representation for AI agents.
pub fn format_agent_snapshot(snapshot: &PageSnapshot) -> String {
    let mut out = String::new();
    if !snapshot.title.is_empty() {
        out.push_str("# ");
        out.push_str(&snapshot.title);
        out.push('\n');
    }
    if !snapshot.url.is_empty() {
        out.push_str("URL: ");
        out.push_str(&snapshot.url);
        out.push('\n');
    }
    if !snapshot.elements.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("## Interactive Elements\n");
        for el in &snapshot.elements {
            out.push('[');
            out.push_str(&el.ref_id.to_string());
            out.push_str("] ");
            out.push_str(&el.role);
            if !el.text.is_empty() {
                out.push_str(" \"");
                out.push_str(&el.text);
                out.push('"');
            }
            if let Some(ref name) = el.name {
                out.push_str(" name=");
                out.push_str(name);
            }
            if let Some(ref t) = el.input_type {
                if el.role == "textbox" && t != "text" {
                    out.push_str(" type=");
                    out.push_str(t);
                }
            }
            if let Some(ref v) = el.value {
                if !v.is_empty() && el.role != "button" {
                    out.push_str(" value=\"");
                    out.push_str(v);
                    out.push('"');
                }
            }
            if el.role == "checkbox" || el.role == "radio" {
                out.push_str(if el.checked { " [checked]" } else { " [unchecked]" });
            }
            if let Some(ref href) = el.href {
                out.push_str(" -> ");
                out.push_str(href);
            }
            out.push('\n');
        }
    }
    if !snapshot.text.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("## Content\n");
        out.push_str(&snapshot.text);
        out.push('\n');
    }
    out
}

/// Updates the value of an `<input>`, `<textarea>`, or `<select>` node in place.
pub fn set_input_value(doc: &mut Document, node_id: NodeId, value: &str) {
    let Some(tag) = doc.tag(node_id).map(str::to_string) else {
        return;
    };
    match tag.as_str() {
        "input" => {
            let input_type = doc
                .attr(node_id, "type")
                .unwrap_or("text")
                .to_ascii_lowercase();
            if matches!(input_type.as_str(), "checkbox" | "radio") {
                match value.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "on" | "checked" => doc.set_attr(node_id, "checked", ""),
                    "false" | "0" | "off" | "unchecked" => doc.remove_attr(node_id, "checked"),
                    _ => doc.set_attr(node_id, "value", value),
                }
            } else {
                doc.set_attr(node_id, "value", value);
            }
        }
        "textarea" => {
            // Replace existing children with a single Text node holding `value`.
            if let Some(node) = doc.get_mut(node_id) {
                node.children.clear();
            }
            doc.add_node(Some(node_id), NodeKind::Text(value.to_string()));
        }
        "select" => {
            let options = find_descendants_by_tag(doc, node_id, "option");
            let mut matched = false;
            for &opt in &options {
                let opt_val = doc.attr(opt, "value").map(str::to_string);
                let opt_text = collapse_whitespace(&doc.text_content(opt));
                let is_match = opt_val.as_deref() == Some(value) || opt_text == value;
                if is_match && !matched {
                    doc.set_attr(opt, "selected", "");
                    matched = true;
                } else {
                    doc.remove_attr(opt, "selected");
                }
            }
            if !matched {
                doc.set_attr(node_id, "value", value);
            }
        }
        _ => {}
    }
}

/// Builds `(method, action_url, fields)` for submitting the given `<form>` node.
pub fn build_form_submission(
    doc: &Document,
    form_id: NodeId,
    base_url: &str,
) -> Option<(String, String, Vec<(String, String)>)> {
    if doc.tag(form_id) != Some("form") {
        return None;
    }
    let effective_base = match doc.base_url() {
        Some(ref b) => resolve_url(base_url, b),
        None => base_url.to_string(),
    };
    let action_raw = doc.attr(form_id, "action").unwrap_or("").trim();
    let action = if action_raw.is_empty() {
        effective_base
    } else {
        resolve_url(&effective_base, action_raw)
    };
    let method = doc
        .attr(form_id, "method")
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    let method = if method.is_empty() {
        "GET".to_string()
    } else {
        method
    };

    let mut fields = Vec::new();
    for field in collect_form_fields(doc, form_id) {
        if field.name.is_empty() || field.is_submit {
            continue;
        }
        match field.input_type.as_str() {
            "button" | "reset" | "submit" | "image" | "file" => continue,
            "checkbox" | "radio" => {
                if !field.checked {
                    continue;
                }
                let val = if field.value.is_empty() {
                    "on".to_string()
                } else {
                    field.value
                };
                fields.push((field.name, val));
            }
            _ => {
                fields.push((field.name, field.value));
            }
        }
    }

    Some((method, action, fields))
}

fn extract_forms(doc: &Document, base_url: &str) -> Vec<FormInfo> {
    let mut forms = Vec::new();
    for form_id in doc.find_all_by_tag_composed("form") {
        let action_raw = doc.attr(form_id, "action").unwrap_or("").trim();
        let action = if action_raw.is_empty() {
            base_url.to_string()
        } else {
            resolve_url(base_url, action_raw)
        };
        let method = doc
            .attr(form_id, "method")
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let method = if method.is_empty() {
            "GET".to_string()
        } else {
            method
        };
        let fields = collect_form_fields(doc, form_id);
        forms.push(FormInfo {
            node_id: form_id,
            action,
            method,
            fields,
        });
    }
    forms
}

fn collect_form_fields(doc: &Document, form_id: NodeId) -> Vec<FormField> {
    let form_html_id = doc.attr(form_id, "id").map(str::to_string);
    let mut fields = Vec::new();

    for node in &doc.nodes {
        let NodeKind::Element { tag, attrs, .. } = &node.kind else {
            continue;
        };
        if !matches!(tag.as_str(), "input" | "textarea" | "select" | "button") {
            continue;
        }
        if attrs.iter().any(|(k, _)| k == "disabled") {
            continue;
        }
        // Check association: either explicit `form="<id>"` or ancestor is `form_id`.
        let associated = if let Some(explicit_form) = attrs
            .iter()
            .find(|(k, _)| k == "form")
            .map(|(_, v)| v.as_str())
        {
            form_html_id.as_deref() == Some(explicit_form)
        } else {
            has_ancestor_form(doc, node.id, form_id)
        };
        if !associated {
            continue;
        }

        let name = attrs
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();

        match tag.as_str() {
            "input" => {
                let input_type = attrs
                    .iter()
                    .find(|(k, _)| k == "type")
                    .map(|(_, v)| v.to_ascii_lowercase())
                    .unwrap_or_else(|| "text".to_string());
                let value = attrs
                    .iter()
                    .find(|(k, _)| k == "value")
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                let checked = attrs.iter().any(|(k, _)| k == "checked");
                let is_submit = matches!(input_type.as_str(), "submit" | "button" | "reset");
                fields.push(FormField {
                    node_id: node.id,
                    name,
                    input_type,
                    value,
                    checked,
                    is_submit,
                });
            }
            "textarea" => {
                fields.push(FormField {
                    node_id: node.id,
                    name,
                    input_type: "textarea".to_string(),
                    value: doc.text_content(node.id),
                    checked: false,
                    is_submit: false,
                });
            }
            "select" => {
                let value = selected_option_value(doc, node.id).unwrap_or_default();
                fields.push(FormField {
                    node_id: node.id,
                    name,
                    input_type: "select".to_string(),
                    value,
                    checked: false,
                    is_submit: false,
                });
            }
            "button" => {
                let input_type = attrs
                    .iter()
                    .find(|(k, _)| k == "type")
                    .map(|(_, v)| v.to_ascii_lowercase())
                    .unwrap_or_else(|| "submit".to_string());
                let value = attrs
                    .iter()
                    .find(|(k, _)| k == "value")
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                fields.push(FormField {
                    node_id: node.id,
                    name,
                    input_type: input_type.clone(),
                    value,
                    checked: false,
                    is_submit: input_type == "submit",
                });
            }
            _ => {}
        }
    }

    fields
}

fn find_element_form(doc: &Document, node_id: NodeId, stack_form: Option<NodeId>) -> Option<NodeId> {
    if let Some(explicit) = doc.attr(node_id, "form") {
        if let Some(fid) = doc
            .find_all_by_tag_composed("form")
            .into_iter()
            .find(|&f| doc.attr(f, "id") == Some(explicit))
        {
            return Some(fid);
        }
    }
    stack_form
}

fn has_ancestor_form(doc: &Document, mut id: NodeId, target_form: NodeId) -> bool {
    while let Some(pid) = doc.parent(id) {
        if pid == target_form {
            return true;
        }
        if doc.tag(pid) == Some("form") {
            return false;
        }
        id = pid;
    }
    false
}

fn find_descendants_by_tag(doc: &Document, root: NodeId, target: &str) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = doc.children(root).iter().rev().copied().collect();
    while let Some(cur) = stack.pop() {
        if doc.tag(cur) == Some(target) {
            out.push(cur);
        }
        for &c in doc.children(cur).iter().rev() {
            stack.push(c);
        }
    }
    out
}

fn selected_option_value(doc: &Document, select_id: NodeId) -> Option<String> {
    let options = find_descendants_by_tag(doc, select_id, "option");
    let chosen = options
        .iter()
        .copied()
        .find(|&o| doc.attr(o, "selected").is_some())
        .or_else(|| options.first().copied());
    if let Some(opt) = chosen {
        if let Some(v) = doc.attr(opt, "value") {
            return Some(v.to_string());
        }
        return Some(collapse_whitespace(&doc.text_content(opt)));
    }
    doc.attr(select_id, "value").map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::apply_styles;
    use crate::html::parse_html;

    #[test]
    fn resolves_urls() {
        assert_eq!(
            resolve_url("https://example.com/a/b/page.html", "other.html"),
            "https://example.com/a/b/other.html"
        );
        assert_eq!(
            resolve_url("https://example.com/a/b/page.html", "../c/d.html?x=1#h"),
            "https://example.com/a/c/d.html?x=1#h"
        );
        assert_eq!(
            resolve_url("https://example.com/a/b", "/root"),
            "https://example.com/root"
        );
        assert_eq!(
            resolve_url("https://example.com/a/b", "//cdn.example.org/app.css"),
            "https://cdn.example.org/app.css"
        );
        assert_eq!(
            resolve_url("https://example.com/a/b?old=1#top", "?new=2"),
            "https://example.com/a/b?new=2"
        );
        assert_eq!(
            resolve_url("https://example.com/a/b#old", "#sec"),
            "https://example.com/a/b#sec"
        );
        assert_eq!(
            resolve_url("https://example.com/", "mailto:hi@example.com"),
            "mailto:hi@example.com"
        );
        assert_eq!(
            resolve_url("file:///tmp/site/index.html", "sub/page.html"),
            "file:///tmp/site/sub/page.html"
        );
    }

    #[test]
    fn builds_snapshot_markdown_and_agent_format() {
        let mut doc = parse_html(
            r#"<html><head><title>Test Page</title></head><body>
                <h1>Welcome</h1>
                <p>Visit <a href="/docs">Docs</a> now.</p>
                <ul><li>Alpha</li><li>Beta</li></ul>
                <div style="display: none">Hidden Secret</div>
                <script>evil()</script>
                <form action="/search" method="get">
                    <label for="q">Query</label>
                    <input id="q" name="q" type="text" placeholder="Search...">
                    <button type="submit">Go</button>
                </form>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let snap = build_snapshot(&doc, "https://example.com/home");
        assert_eq!(snap.title, "Test Page");
        assert!(snap.markdown.contains("# Welcome"));
        assert!(snap.markdown.contains("[Docs](https://example.com/docs)"));
        assert!(snap.markdown.contains("- Alpha"));
        assert!(!snap.text.contains("Hidden Secret"));
        assert!(!snap.text.contains("evil"));
        assert_eq!(snap.links, vec![("Docs".to_string(), "https://example.com/docs".to_string())]);
        assert!(snap.elements.len() >= 4); // a, label, input, button
        assert_eq!(snap.forms.len(), 1);

        let formatted = format_agent_snapshot(&snap);
        assert!(formatted.contains("# Test Page"));
        assert!(formatted.contains("URL: https://example.com/home"));
        assert!(formatted.contains("[1] link \"Docs\" -> https://example.com/docs"));
        assert!(formatted.contains("textbox"));
        assert!(formatted.contains("button \"Go\""));
    }

    #[test]
    fn set_input_value_and_form_submission() {
        let doc_html = r#"<html><body>
            <form id="f" action="/submit" method="post">
                <input type="text" name="user" value="old">
                <input type="hidden" name="csrf" value="tok123">
                <input type="checkbox" name="agree" value="yes">
                <input type="checkbox" name="skip" value="no">
                <textarea name="bio">hello</textarea>
                <select name="lang">
                    <option value="en">English</option>
                    <option value="de">Deutsch</option>
                </select>
                <button type="submit" name="btn">Send</button>
            </form>
        </body></html>"#;
        let mut doc = parse_html(doc_html);
        let form = doc.query_selector("#f").unwrap();
        let user = doc.query_selector(r#"input[name="user"]"#).unwrap();
        let agree = doc.query_selector(r#"input[name="agree"]"#).unwrap();
        let bio = doc.query_selector("textarea").unwrap();
        let lang = doc.query_selector("select").unwrap();

        set_input_value(&mut doc, user, "alice smith");
        set_input_value(&mut doc, agree, "true");
        set_input_value(&mut doc, bio, "rust dev");
        set_input_value(&mut doc, lang, "de");

        let (method, url, fields) =
            build_form_submission(&doc, form, "https://example.com/form").expect("submission");
        assert_eq!(method, "POST");
        assert_eq!(url, "https://example.com/submit");
        assert!(fields.contains(&("user".to_string(), "alice smith".to_string())));
        assert!(fields.contains(&("csrf".to_string(), "tok123".to_string())));
        assert!(fields.contains(&("agree".to_string(), "yes".to_string())));
        assert!(!fields.iter().any(|(k, _)| k == "skip"));
        assert!(fields.contains(&("bio".to_string(), "rust dev".to_string())));
        assert!(fields.contains(&("lang".to_string(), "de".to_string())));
        assert!(!fields.iter().any(|(k, _)| k == "btn"));

        assert_eq!(
            encode_form_fields(&[("a b".into(), "1&2=3".into())]),
            "a+b=1%262%3D3"
        );
    }

    #[test]
    fn base_tag_and_checkbox_uncheck_and_select_by_label() {
        let mut doc = parse_html(
            r#"<html><head><base href="https://docs.example.org/v2/"></head><body>
                <a href="intro.html">Intro</a>
                <form action="go">
                    <input type="checkbox" name="opt" checked>
                    <select name="color">
                        <option>Red</option>
                        <option>Blue</option>
                    </select>
                </form>
            </body></html>"#,
        );
        let snap = build_snapshot(&doc, "https://example.org/old/");
        assert_eq!(snap.links[0].1, "https://docs.example.org/v2/intro.html");
        let form = doc.query_selector("form").unwrap();
        let opt = doc.query_selector("input[type=checkbox]").unwrap();
        let sel = doc.query_selector("select").unwrap();
        set_input_value(&mut doc, opt, "false");
        set_input_value(&mut doc, sel, "Blue");
        let (method, url, fields) =
            build_form_submission(&doc, form, "https://example.org/old/").unwrap();
        assert_eq!(method, "GET");
        assert_eq!(url, "https://docs.example.org/v2/go");
        assert_eq!(fields, vec![("color".to_string(), "Blue".to_string())]);
    }

    #[test]
    fn snapshot_includes_open_shadow_form() {
        let mut doc = parse_html(r#"<html><body><div id="host"></div></body></html>"#);
        let host = doc.query_selector("#host").unwrap();
        let sr = doc
            .attach_shadow(host, crate::dom::ShadowMode::Open)
            .unwrap();
        doc.set_inner_html(
            sr,
            r#"<form action="/go" method="post"><input name="user"><button type="submit">Send</button></form>"#,
        );
        apply_styles(&mut doc, &[]);
        let snap = build_snapshot(&doc, "https://example.com/");
        assert_eq!(snap.forms.len(), 1);
        assert!(snap.elements.iter().any(|e| e.name.as_deref() == Some("user")));
        assert!(snap.elements.iter().any(|e| e.tag == "button"));
        assert!(snap.text.contains("Send"));
    }

    #[test]
    fn extract_structured_data_finds_meta_json_ld_and_next_data() {
        let doc = parse_html(
            r#"<html><head>
                <meta name="description" content="Fast Rust browser">
                <meta property="og:title" content="orvix">
                <meta property="og:description" content="Fallback desc">
                <link rel="canonical" href="/docs/intro">
                <script type="application/ld+json">{"@type":"Article","headline":"Hi"}</script>
                <script id="__NEXT_DATA__" type="application/json">{"props":{"ok":true}}</script>
            </head><body><p>Hello</p></body></html>"#,
        );
        let data = extract_structured_data(&doc, "https://example.org/page");
        assert_eq!(data.description.as_deref(), Some("Fast Rust browser"));
        assert_eq!(
            data.canonical.as_deref(),
            Some("https://example.org/docs/intro")
        );
        assert!(data.og.iter().any(|(k, v)| k == "og:title" && v == "orvix"));
        assert_eq!(data.json_ld.len(), 1);
        assert!(data.json_ld[0].contains("Article"));
        assert_eq!(data.embedded_json.len(), 1);
        assert_eq!(data.embedded_json[0].0, "__NEXT_DATA__");
        assert!(data.embedded_json[0].1.contains("\"ok\":true"));
    }

    #[test]
    fn main_only_strips_boilerplate_and_prefers_main() {
        let doc = parse_html(
            r#"<html><body>
                <nav><a href="/home">NAV_NOISE</a></nav>
                <main>
                    <h1>Real Article</h1>
                    <p>This is the primary article body with plenty of useful text for AI models to read and summarize accurately.</p>
                    <aside>ASIDE_NOISE</aside>
                    <footer>INNER_FOOTER_NOISE</footer>
                </main>
                <footer>OUTER_FOOTER_NOISE</footer>
            </body></html>"#,
        );
        let snap = build_snapshot_with_options(
            &doc,
            "https://example.org/",
            ExtractOptions {
                main_only: true,
                skip_interactive: false,
                mode: ExtractMode::Both,
            },
        );
        assert!(snap.markdown.contains("Real Article"));
        assert!(snap.markdown.contains("primary article body"));
        assert!(!snap.markdown.contains("NAV_NOISE"));
        assert!(!snap.markdown.contains("ASIDE_NOISE"));
        assert!(!snap.markdown.contains("INNER_FOOTER_NOISE"));
        assert!(!snap.markdown.contains("OUTER_FOOTER_NOISE"));
    }

    #[test]
    fn detects_spa_shell_and_truncates_utf8() {
        let spa = parse_html(
            r#"<html><body><div id="__next"></div><script src="/app.js"></script></body></html>"#,
        );
        assert!(is_spa_shell(&spa));

        let static_doc = parse_html(&format!(
            "<html><body><div id='root'>{}</div><script src='/a.js'></script></body></html>",
            "word ".repeat(40)
        ));
        assert!(!is_spa_shell(&static_doc));

        let truncated = truncate_to_chars("hello 🌍 world", 7);
        assert!(truncated.starts_with("hello 🌍"));
        assert!(truncated.ends_with("…[truncated]"));
    }

    #[test]
    fn chunks_markdown_on_headings_and_extracts_selector() {
        let md = "# Intro\n\nShort intro paragraph.\n\n## Details\n\nMore detailed content here for chunk testing.\n\n## End\n\nClosing paragraph.";
        let chunks = chunk_markdown(md, 60);
        assert!(chunks.len() >= 2);
        assert!(chunks[0].starts_with("# Intro"));
        assert!(chunks.iter().any(|c| c.contains("Closing paragraph")));

        let doc = parse_html(
            r#"<html><body><div class="noise">Skip me</div><p class="price">$42</p><p class="price">$99</p></body></html>"#,
        );
        let (text, out_md) = extract_selector_content(
            &doc,
            "https://example.org/",
            ".price",
            ExtractOptions::default(),
        );
        assert!(text.contains("$42") && text.contains("$99"));
        assert!(!text.contains("Skip me"));
        assert!(out_md.contains("$42") && out_md.contains("$99"));
    }

    #[test]
    fn inline_display_none_hidden_without_css_cascade() {
        let doc = parse_html(
            r#"<html><body>
                <p>VISIBLE_OK</p>
                <div style="display: none">HIDDEN_ONE</div>
                <span style="color:red; DISPLAY:none;">HIDDEN_TWO</span>
                <div style="display: block">VISIBLE_TWO</div>
            </body></html>"#,
        );
        // Deliberately do NOT call apply_styles(&mut doc, &[]).
        let snap = build_snapshot(&doc, "https://example.org/");
        assert!(snap.text.contains("VISIBLE_OK"));
        assert!(snap.text.contains("VISIBLE_TWO"));
        assert!(!snap.text.contains("HIDDEN_ONE"));
        assert!(!snap.text.contains("HIDDEN_TWO"));
    }

    #[test]
    fn chunks_markdown_splits_oversized_single_block() {
        let big = "a🌍b ".repeat(30);
        let chunks = chunk_markdown(&big, 25);
        assert!(chunks.len() >= 4, "expected multiple chunks, got {}", chunks.len());
        for c in &chunks {
            assert!(c.chars().count() <= 25, "chunk too long: {}", c.chars().count());
        }
    }

    #[test]
    fn extracts_sitemap_urls_and_links_only() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
          <!-- <url><loc>https://example.org/ignored</loc></url> -->
          <url><loc>https://example.org/a?x=1&amp;y=2</loc></url>
          <url><loc><![CDATA[https://example.org/b]]></loc></url>
          <url><LOC>https://example.org/c</LOC></url>
        </urlset>"#;
        let urls = extract_sitemap_urls(xml);
        assert_eq!(
            urls,
            vec![
                "https://example.org/a?x=1&y=2",
                "https://example.org/b",
                "https://example.org/c",
            ]
        );

        let doc = parse_html(
            r#"<html><body>
                <nav><a href="/nav">Nav</a></nav>
                <main>
                    <p>Main article body with plenty of content so main_only selects this element directly.</p>
                    <a href="/next.html">Next</a>
                    <a href="/hidden" style="display:none">Hidden</a>
                </main>
            </body></html>"#,
        );
        let links = extract_links_only(&doc, "https://example.org/start/", true);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Next");
        assert_eq!(links[0].1, "https://example.org/next.html");
    }

    #[test]
    fn skip_interactive_skips_refs_and_forms_keeps_links() {
        let doc = parse_html(
            r#"<html><body>
                <form action="/submit"><input name="q"><button>Go</button><select name="s"><option>A</option></select><textarea name="t">x</textarea><label>Lbl</label></form>
                <a href="/page">Read More</a>
            </body></html>"#,
        );
        let snap = build_snapshot_with_options(
            &doc,
            "https://example.org/",
            ExtractOptions {
                main_only: false,
                skip_interactive: true,
                mode: ExtractMode::Both,
            },
        );
        assert!(snap.elements.is_empty(), "expected no ElementRefs when skip_interactive=true");
        assert!(snap.forms.is_empty(), "expected no FormInfo when skip_interactive=true");
        assert_eq!(snap.links.len(), 1);
        assert_eq!(snap.links[0].1, "https://example.org/page");
        assert!(snap.markdown.contains("[Read More](https://example.org/page)"));
    }

    #[test]
    fn markdown_only_skips_text_and_strip_repeated_blocks() {
        let doc = parse_html(
            r#"<html><body><h1>Title</h1><p>Hello world paragraph.</p><a href="/x">Link</a></body></html>"#,
        );
        let md_only = build_snapshot_with_options(
            &doc,
            "https://example.org/",
            ExtractOptions {
                main_only: false,
                skip_interactive: true,
                mode: ExtractMode::MarkdownOnly,
            },
        );
        assert!(md_only.text.is_empty());
        assert!(md_only.markdown.contains("# Title"));
        assert!(md_only.markdown.contains("[Link](https://example.org/x)"));

        let mut seen = std::collections::HashMap::new();
        let repeated = "This is a repeated promotional banner across many pages.";
        let p1 = format!("# Page 1\n\n{repeated}\n\nUnique one body text.");
        let p2 = format!("# Page 2\n\n{repeated}\n\nUnique two body text.");
        let p3 = format!("# Page 3\n\n{repeated}\n\nUnique three body text.");
        assert!(strip_repeated_blocks(&p1, &mut seen, 24, 2).contains(repeated));
        assert!(strip_repeated_blocks(&p2, &mut seen, 24, 2).contains(repeated));
        let cleaned = strip_repeated_blocks(&p3, &mut seen, 24, 2);
        assert!(!cleaned.contains(repeated), "3rd occurrence should be stripped");
        assert!(cleaned.contains("Unique three body text."));
    }

    #[test]
    fn ddg_search_extraction_unwraps_uddg_and_skips_ads() {
        assert_eq!(percent_decode("a%20b+c%2F%3A"), "a b c/:");
        assert_eq!(
            unwrap_ddg_url(
                "//duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2F&rut=abc123"
            ),
            "https://rust-lang.org/"
        );
        let doc = parse_html(
            r##"<html><body>
                <div class="result results_links">
                    <h2 class="result__title">
                        <a class="result__a" href="https://duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2F&amp;rut=1">Rust Programming</a>
                    </h2>
                    <a class="result__snippet" href="#">Reliable and efficient software.</a>
                </div>
                <div class="result result--ad">
                    <a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=spam.test">Sponsored Ad</a>
                    <a class="result__snippet" href="#">Buy now</a>
                </div>
                <div class="result">
                    <a class="result__a" href="https://doc.rust-lang.org/book/">The Rust Book</a>
                    <div class="result__snippet">Learn Rust from scratch.</div>
                </div>
            </body></html>"##,
        );
        let results = extract_ddg_results(&doc, 10);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Rust Programming");
        assert_eq!(results[0].url, "https://rust-lang.org/");
        assert_eq!(results[0].snippet, "Reliable and efficient software.");
        assert_eq!(results[1].title, "The Rust Book");
        assert_eq!(results[1].url, "https://doc.rust-lang.org/book/");
        assert_eq!(results[1].snippet, "Learn Rust from scratch.");
        assert_eq!(extract_ddg_results(&doc, 1).len(), 1);
    }
}

/// A single web search result extracted from HTML/JSON search engines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Decode `application/x-www-form-urlencoded` / percent-encoded UTF-8 text.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Unwrap DuckDuckGo redirect URLs (`duckduckgo.com/l/?uddg=<encoded>`) to direct URLs.
pub fn unwrap_ddg_url(href: &str) -> String {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = if trimmed.starts_with("//") {
        format!("https:{}", trimmed)
    } else {
        trimmed.to_string()
    };
    if normalized.contains("duckduckgo.com/l/") {
        if let Some((_, query)) = normalized.split_once('?') {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == "uddg" {
                        let decoded = percent_decode(v);
                        if decoded.starts_with("http://") || decoded.starts_with("https://") {
                            return decoded;
                        }
                    }
                }
            }
        }
    }
    normalized
}

fn has_css_class(doc: &Document, id: NodeId, target: &str) -> bool {
    doc.attr(id, "class")
        .map(|cls| cls.split_ascii_whitespace().any(|c| c == target))
        .unwrap_or(false)
}

fn find_descendant_with_class(doc: &Document, root: NodeId, target: &str) -> Option<NodeId> {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if id != root && has_css_class(doc, id, target) {
            return Some(id);
        }
        let node = doc.node(id);
        for &child in node.children.iter().rev() {
            stack.push(child);
        }
    }
    None
}

/// Extract clean organic web search results from a DuckDuckGo HTML (`html.duckduckgo.com/html/`) document.
pub fn extract_ddg_results(doc: &Document, limit: usize) -> Vec<SearchResult> {
    if limit == 0 {
        return Vec::new();
    }
    let mut results = Vec::new();
    let mut seen_urls = std::collections::HashSet::new();

    // First pass: structured `.result` containers (gives accurate title + snippet pairing).
    let mut stack = vec![doc.root];
    while let Some(id) = stack.pop() {
        if results.len() >= limit {
            break;
        }
        if has_css_class(doc, id, "result") && !has_css_class(doc, id, "result--ad") {
            if let Some(a_id) = find_descendant_with_class(doc, id, "result__a") {
                if let Some(raw_href) = doc.attr(a_id, "href") {
                    let url = unwrap_ddg_url(raw_href);
                    if (url.starts_with("http://") || url.starts_with("https://"))
                        && !url.contains("duckduckgo.com/y.js")
                        && seen_urls.insert(url.clone())
                    {
                        let title = doc
                            .text_content(a_id)
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        let snippet = find_descendant_with_class(doc, id, "result__snippet")
                            .map(|sid| {
                                doc.text_content(sid)
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                        if !title.is_empty() {
                            results.push(SearchResult {
                                title,
                                url,
                                snippet,
                            });
                        }
                    }
                }
            }
            continue;
        }
        let node = doc.node(id);
        for &child in node.children.iter().rev() {
            stack.push(child);
        }
    }

    // Fallback: scan any standalone `result__a` anchors if containers differed.
    if results.is_empty() {
        let mut stack = vec![doc.root];
        while let Some(id) = stack.pop() {
            if results.len() >= limit {
                break;
            }
            if has_css_class(doc, id, "result__a") {
                if let Some(raw_href) = doc.attr(id, "href") {
                    let url = unwrap_ddg_url(raw_href);
                    if (url.starts_with("http://") || url.starts_with("https://"))
                        && !url.contains("duckduckgo.com/y.js")
                        && seen_urls.insert(url.clone())
                    {
                        let title = doc
                            .text_content(id)
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if !title.is_empty() {
                            results.push(SearchResult {
                                title,
                                url,
                                snippet: String::new(),
                            });
                        }
                    }
                }
            }
            let node = doc.node(id);
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
    }

    results
}
