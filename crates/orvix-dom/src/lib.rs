pub mod css;
pub mod dom;
pub mod extract;
pub mod html;

pub use css::{
    apply_styles, apply_styles_for_viewport, apply_styles_subtree, apply_styles_with_compiled,
    compile_stylesheet, parse_color, AlignItems, AlignSelf, BoxSizing, Color, CompiledStylesheet,
    ComputedStyle, CssLen, Display, FlexBasis, FlexDirection, FlexWrap, Float, FontFamily,
    GridColumn, JustifyContent, Position, TextAlign, TextTransform, TrackPiece, TrackRepeat,
    TrackSize, VerticalAlign,
};
pub use dom::{Document, Node, NodeId, NodeKind, ShadowMode};
pub use extract::{
    build_form_submission, build_snapshot, build_snapshot_with_options, chunk_markdown,
    encode_form_fields, extract_ddg_results, extract_links_only, extract_selector_content,
    extract_sitemap_urls, extract_structured_data, format_agent_snapshot, is_spa_shell,
    percent_decode, resolve_url, set_input_value, strip_repeated_blocks, truncate_to_chars,
    unwrap_ddg_url, url_encode, ElementRef, ExtractMode, ExtractOptions, FormField, FormInfo,
    PageSnapshot, SearchResult, StructuredData,
};
pub use html::{decode_entities, parse_html, parse_html_fragment};
