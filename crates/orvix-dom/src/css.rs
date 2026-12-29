use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::dom::{Document, Node, NodeId, NodeKind};

/// RGBA8 color value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0, a: 255 };
    pub const WHITE: Self = Self { r: 255, g: 255, b: 255, a: 255 };
    pub const TRANSPARENT: Self = Self { r: 0, g: 0, b: 0, a: 0 };

    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    None,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    ListItem,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableCaption,
}

impl Default for Display {
    fn default() -> Self {
        Self::Inline
    }
}

impl Display {
    /// Tables and table-internal boxes participate in table formatting.
    pub fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::InlineTable)
    }

    pub fn is_table_internal(self) -> bool {
        matches!(
            self,
            Self::TableRowGroup
                | Self::TableHeaderGroup
                | Self::TableFooterGroup
                | Self::TableRow
                | Self::TableCell
                | Self::TableCaption
        )
    }

    pub fn as_css(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Inline => "inline",
            Self::InlineBlock => "inline-block",
            Self::None => "none",
            Self::Flex => "flex",
            Self::InlineFlex => "inline-flex",
            Self::Grid => "grid",
            Self::InlineGrid => "inline-grid",
            Self::ListItem => "list-item",
            Self::Table => "table",
            Self::InlineTable => "inline-table",
            Self::TableRowGroup => "table-row-group",
            Self::TableHeaderGroup => "table-header-group",
            Self::TableFooterGroup => "table-footer-group",
            Self::TableRow => "table-row",
            Self::TableCell => "table-cell",
            Self::TableCaption => "table-caption",
        }
    }

    /// Block-level formatting contexts, including tables laid out in normal flow.
    pub fn is_block_level(self) -> bool {
        matches!(
            self,
            Self::Block
                | Self::Flex
                | Self::InlineFlex
                | Self::Grid
                | Self::InlineGrid
                | Self::ListItem
                | Self::Table
                | Self::InlineTable
                | Self::TableCaption
        ) || self.is_table_internal()
    }

    pub fn is_grid(self) -> bool {
        matches!(self, Self::Grid | Self::InlineGrid)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

impl Default for Position {
    fn default() -> Self {
        Self::Static
    }
}

impl Position {
    pub fn is_positioned(self) -> bool {
        !matches!(self, Self::Static)
    }

    pub fn is_out_of_flow(self) -> bool {
        matches!(self, Self::Absolute | Self::Fixed)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

impl Default for BoxSizing {
    fn default() -> Self {
        Self::ContentBox
    }
}

/// Specified CSS length used by offsets, radii, and similar properties.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum CssLen {
    Px(f32),
    Pct(f32),
}

impl CssLen {
    pub fn resolve(self, containing: i32) -> i32 {
        match self {
            Self::Px(v) => v.round() as i32,
            Self::Pct(p) => ((containing.max(0) as f32) * p / 100.0).round() as i32,
        }
    }

    pub fn resolve_f32(self, containing: f32) -> f32 {
        match self {
            Self::Px(v) => v,
            Self::Pct(p) => containing * p / 100.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackSize {
    Px(f32),
    Pct(f32),
    Fr(f32),
    Auto,
    MinMax { min: Box<TrackSize>, max: Box<TrackSize> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackRepeat {
    Count(u32),
    AutoFill,
    AutoFit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackPiece {
    Size(TrackSize),
    Repeat {
        kind: TrackRepeat,
        tracks: Vec<TrackSize>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridColumn {
    pub start: Option<i32>,
    pub end: Option<i32>,
    pub span: Option<u32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VerticalAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
}

impl Default for VerticalAlign {
    fn default() -> Self {
        Self::Baseline
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

impl Default for Float {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
    Justify,
}

impl Default for TextAlign {
    fn default() -> Self {
        Self::Left
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

impl Default for TextTransform {
    fn default() -> Self {
        Self::None
    }
}

impl TextTransform {
    pub fn apply(self, text: &str) -> String {
        match self {
            Self::None => text.to_string(),
            Self::Uppercase => text.to_uppercase(),
            Self::Lowercase => text.to_lowercase(),
            Self::Capitalize => {
                let mut out = String::with_capacity(text.len());
                let mut start = true;
                for ch in text.chars() {
                    if ch.is_whitespace() {
                        start = true;
                        out.push(ch);
                    } else if start {
                        for u in ch.to_uppercase() {
                            out.push(u);
                        }
                        start = false;
                    } else {
                        out.push(ch);
                    }
                }
                out
            }
        }
    }
}

/// Generic CSS font family used by layout and (with `--features visual`) system fonts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FontFamily {
    SansSerif,
    Serif,
    Monospace,
}

impl Default for FontFamily {
    fn default() -> Self {
        Self::SansSerif
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl Default for FlexDirection {
    fn default() -> Self {
        Self::Row
    }
}

impl FlexDirection {
    pub fn is_row(self) -> bool {
        matches!(self, Self::Row | Self::RowReverse)
    }

    pub fn is_reverse(self) -> bool {
        matches!(self, Self::RowReverse | Self::ColumnReverse)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    Nowrap,
    Wrap,
}

impl Default for FlexWrap {
    fn default() -> Self {
        Self::Nowrap
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

impl Default for JustifyContent {
    fn default() -> Self {
        Self::FlexStart
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

impl Default for AlignItems {
    fn default() -> Self {
        Self::Stretch
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

impl Default for AlignSelf {
    fn default() -> Self {
        Self::Auto
    }
}

/// Used value of `flex-basis`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FlexBasis {
    Auto,
    Length(f32),
    Percent(f32),
}

impl Default for FlexBasis {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub color: Color,
    pub background: Option<Color>,
    pub font_size: f32,
    pub font_family: FontFamily,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    pub padding_top: f32,
    pub padding_bottom: f32,
    pub padding_left: f32,
    pub padding_right: f32,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub text_align: TextAlign,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: FlexBasis,
    pub row_gap: f32,
    pub column_gap: f32,
    /// Percentage width (`85%`) resolved against the containing block at layout time.
    pub width_pct: Option<f32>,
    /// Percentage height resolved against the containing block at layout time.
    pub height_pct: Option<f32>,
    pub visibility_hidden: bool,
    pub vertical_align: VerticalAlign,
    pub border_collapse: bool,
    pub border_spacing_h: f32,
    pub border_spacing_v: f32,
    pub table_layout_fixed: bool,
    pub float: Float,
    pub overflow_hidden: bool,
    /// True when `clip`/`clip-path` collapse the used paint area to ~0.
    pub clip_hidden: bool,
    /// Used border width in CSS pixels (tables/cells and presentational `border=`).
    pub border_width: f32,
    pub grid_template_columns: Vec<TrackPiece>,
    pub grid_column: GridColumn,
    pub box_sizing: BoxSizing,
    pub position: Position,
    pub top: Option<CssLen>,
    pub right: Option<CssLen>,
    pub bottom: Option<CssLen>,
    pub left: Option<CssLen>,
    pub z_index: Option<i32>,
    pub opacity: f32,
    pub border_radius: CssLen,
    /// Flex/grid item `order` (default 0). Lower values are laid out first.
    pub order: i32,
    pub text_transform: TextTransform,
    pub letter_spacing: f32,
    /// Used line-height in CSS pixels. `None` means `normal`.
    pub line_height: Option<f32>,
    pub border_color: Color,
    pub border_top_width: f32,
    pub border_right_width: f32,
    pub border_bottom_width: f32,
    pub border_left_width: f32,
    pub max_width: Option<f32>,
    pub max_width_pct: Option<f32>,
    pub margin_left_auto: bool,
    pub margin_right_auto: bool,
    pub white_space_nowrap: bool,
    pub min_width: Option<f32>,
    pub min_width_pct: Option<f32>,
    /// Inherited CSS custom properties (`--name` → specified/computed value),
    /// shared copy-on-write across elements that do not override any custom property.
    pub custom_properties: Arc<HashMap<String, String>>,
}

fn empty_custom_properties() -> Arc<HashMap<String, String>> {
    static EMPTY: OnceLock<Arc<HashMap<String, String>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(HashMap::new())))
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            color: Color::BLACK,
            background: None,
            font_size: 16.0,
            font_family: FontFamily::SansSerif,
            bold: false,
            italic: false,
            underline: false,
            margin_top: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            margin_right: 0.0,
            padding_top: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            padding_right: 0.0,
            width: None,
            height: None,
            text_align: TextAlign::Left,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Nowrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_self: AlignSelf::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: FlexBasis::Auto,
            row_gap: 0.0,
            column_gap: 0.0,
            width_pct: None,
            height_pct: None,
            visibility_hidden: false,
            vertical_align: VerticalAlign::Baseline,
            border_collapse: false,
            border_spacing_h: 0.0,
            border_spacing_v: 0.0,
            table_layout_fixed: false,
            float: Float::None,
            overflow_hidden: false,
            clip_hidden: false,
            border_width: 0.0,
            grid_template_columns: Vec::new(),
            grid_column: GridColumn::default(),
            box_sizing: BoxSizing::ContentBox,
            position: Position::Static,
            top: None,
            right: None,
            bottom: None,
            left: None,
            z_index: None,
            opacity: 1.0,
            border_radius: CssLen::Px(0.0),
            order: 0,
            text_transform: TextTransform::None,
            letter_spacing: 0.0,
            line_height: None,
            border_color: Color::BLACK,
            border_top_width: 0.0,
            border_right_width: 0.0,
            border_bottom_width: 0.0,
            border_left_width: 0.0,
            max_width: None,
            max_width_pct: None,
            margin_left_auto: false,
            margin_right_auto: false,
            white_space_nowrap: false,
            min_width: None,
            min_width_pct: None,
            custom_properties: empty_custom_properties(),
        }
    }
}

// ---------------------------------------------------------------------------
// Selector representation and matching (shared with dom::query_selector_all)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) enum AttrMatch {
    Exists,
    Equals(String),
    Includes(String),
    Prefix(String),
    Suffix(String),
    Contains(String),
}

#[derive(Clone, Debug)]
pub(crate) enum PseudoClass {
    Root,
    Link,
    Visited,
    FirstChild,
    LastChild,
    OnlyChild,
    NthChild { a: i32, b: i32 },
    NthLastChild { a: i32, b: i32 },
    Not(Vec<ComplexSelector>),
    Is(Vec<ComplexSelector>),
    Where(Vec<ComplexSelector>),
}

#[derive(Clone, Debug)]
pub(crate) struct SimpleSelector {
    pub tag: Option<String>,
    pub universal: bool,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, AttrMatch, bool)>,
    pub pseudos: Vec<PseudoClass>,
    /// True if selector contains unsupported dynamic/pseudo-element qualifiers (e.g. `:hover`).
    pub unmatchable_dynamic: bool,
}

impl SimpleSelector {
    fn new() -> Self {
        Self {
            tag: None,
            universal: false,
            id: None,
            classes: Vec::new(),
            attrs: Vec::new(),
            pseudos: Vec::new(),
            unmatchable_dynamic: false,
        }
    }

    fn is_empty(&self) -> bool {
        self.tag.is_none()
            && !self.universal
            && self.id.is_none()
            && self.classes.is_empty()
            && self.attrs.is_empty()
            && self.pseudos.is_empty()
            && !self.unmatchable_dynamic
    }

    fn specificity(&self) -> (u32, u32, u32) {
        let mut ids = u32::from(self.id.is_some());
        let mut classes = (self.classes.len() + self.attrs.len()) as u32;
        let mut tags = u32::from(self.tag.is_some());
        for pseudo in &self.pseudos {
            match pseudo {
                PseudoClass::Where(_) => {}
                PseudoClass::Not(list) | PseudoClass::Is(list) => {
                    let mut best = (0u32, 0u32, 0u32);
                    for sel in list {
                        let s = sel.specificity();
                        if s > best {
                            best = s;
                        }
                    }
                    ids += best.0;
                    classes += best.1;
                    tags += best.2;
                }
                _ => classes += 1,
            }
        }
        (ids, classes, tags)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Combinator {
    Descendant,
    Child,
}

#[derive(Clone, Debug)]
pub(crate) struct ComplexSelector {
    /// Stored left-to-right; `parts[i].1` is combinator connecting `parts[i]` to `parts[i+1]`.
    pub parts: Vec<(SimpleSelector, Option<Combinator>)>,
}

impl ComplexSelector {
    pub fn specificity(&self) -> (u32, u32, u32) {
        let mut ids = 0u32;
        let mut classes = 0u32;
        let mut tags = 0u32;
        for (s, _) in &self.parts {
            let (i, c, t) = s.specificity();
            ids += i;
            classes += c;
            tags += t;
        }
        (ids, classes, tags)
    }
}

pub(crate) fn parse_selector_list(input: &str) -> Vec<ComplexSelector> {
    let mut out = Vec::new();
    for raw in split_top_level_commas(input) {
        if let Some(sel) = parse_complex_selector(raw) {
            out.push(sel);
        }
    }
    out
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut start = 0;
    let bytes = input.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b',' if bracket_depth == 0 && paren_depth == 0 => {
                let s = input[start..i].trim();
                if !s.is_empty() {
                    parts.push(s);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn parse_complex_selector(input: &str) -> Option<ComplexSelector> {
    let mut parts: Vec<(SimpleSelector, Option<Combinator>)> = Vec::new();
    let mut i = 0;
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut pending_comb: Option<Combinator> = None;

    while i < len {
        // Skip whitespace
        let had_ws = {
            let ws_start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            i > ws_start
        };
        if i >= len {
            break;
        }
        if bytes[i] == b'>' {
            pending_comb = Some(Combinator::Child);
            i += 1;
            continue;
        }
        if bytes[i] == b'+' || bytes[i] == b'~' {
            // Unsupported sibling combinators: mark whole selector unmatchable to avoid false matches.
            let mut s = SimpleSelector::new();
            s.unmatchable_dynamic = true;
            return Some(ComplexSelector {
                parts: vec![(s, None)],
            });
        }
        if had_ws && !parts.is_empty() && pending_comb.is_none() {
            pending_comb = Some(Combinator::Descendant);
        }

        let (simple, next_i) = parse_simple_selector(input, i);
        if next_i == i {
            // Unrecognized character: bail safely.
            return None;
        }
        i = next_i;
        if simple.is_empty() {
            continue;
        }
        if let Some(comb) = pending_comb.take() {
            if let Some(last) = parts.last_mut() {
                last.1 = Some(comb);
            }
        }
        parts.push((simple, None));
    }

    if parts.is_empty() {
        None
    } else {
        Some(ComplexSelector { parts })
    }
}

fn parse_simple_selector(input: &str, start: usize) -> (SimpleSelector, usize) {
    let mut sel = SimpleSelector::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = start;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b'>' || b == b'+' || b == b'~' || b == b',' {
            break;
        }
        match b {
            b'*' => {
                sel.universal = true;
                i += 1;
            }
            b'#' => {
                i += 1;
                let s = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                if i > s {
                    sel.id = Some(input[s..i].to_string());
                } else {
                    sel.unmatchable_dynamic = true;
                }
            }
            b'.' => {
                i += 1;
                let s = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                if i > s {
                    sel.classes.push(input[s..i].to_string());
                } else {
                    sel.unmatchable_dynamic = true;
                }
            }
            b'[' => {
                i += 1;
                let end = match input[i..].find(']') {
                    Some(rel) => i + rel,
                    None => {
                        sel.unmatchable_dynamic = true;
                        i = len;
                        break;
                    }
                };
                let inside = input[i..end].trim();
                i = end + 1;
                if let Some((attr_name, matcher, insensitive)) = parse_attr_selector(inside) {
                    sel.attrs.push((attr_name, matcher, insensitive));
                } else {
                    sel.unmatchable_dynamic = true;
                }
            }
            b':' => {
                // Pseudo-class or pseudo-element.
                i += 1;
                let is_pseudo_el = i < len && bytes[i] == b':';
                if is_pseudo_el {
                    i += 1;
                }
                let s = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                let name = input[s..i].to_ascii_lowercase();
                let mut functional = None;
                if i < len && bytes[i] == b'(' {
                    let mut depth = 1usize;
                    i += 1;
                    let arg_start = i;
                    while i < len && depth > 0 {
                        if bytes[i] == b'(' {
                            depth += 1;
                        } else if bytes[i] == b')' {
                            depth -= 1;
                        }
                        i += 1;
                    }
                    let arg_end = i.saturating_sub(1);
                    functional = Some(input[arg_start..arg_end].trim());
                }
                if is_pseudo_el {
                    sel.unmatchable_dynamic = true;
                } else if !apply_pseudo_class(&mut sel, &name, functional) {
                    sel.unmatchable_dynamic = true;
                }
            }
            _ if is_ident_start(b) => {
                let s = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                sel.tag = Some(input[s..i].to_ascii_lowercase());
            }
            _ => {
                break;
            }
        }
    }

    (sel, i)
}

fn parse_attr_selector(inside: &str) -> Option<(String, AttrMatch, bool)> {
    let mut raw = inside.trim();
    let mut insensitive = false;
    if raw.len() >= 2 {
        let tail = raw[raw.len() - 2..].to_ascii_lowercase();
        if tail == " i" || tail == " s" {
            insensitive = tail == " i";
            raw = raw[..raw.len() - 2].trim();
        }
    }
    let ops = ["~=", "^=", "$=", "*=", "="];
    for op in ops {
        if let Some(pos) = raw.find(op) {
            let name = raw[..pos].trim().to_ascii_lowercase();
            if name.is_empty() {
                return None;
            }
            let raw_val = raw[pos + op.len()..].trim();
            let val = strip_quotes(raw_val).to_string();
            let matcher = match op {
                "=" => AttrMatch::Equals(val),
                "~=" => AttrMatch::Includes(val),
                "^=" => AttrMatch::Prefix(val),
                "$=" => AttrMatch::Suffix(val),
                "*=" => AttrMatch::Contains(val),
                _ => unreachable!(),
            };
            return Some((name, matcher, insensitive));
        }
    }
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() {
        None
    } else {
        Some((name, AttrMatch::Exists, insensitive))
    }
}

fn apply_pseudo_class(sel: &mut SimpleSelector, name: &str, functional: Option<&str>) -> bool {
    match name {
        "root" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::Root);
            true
        }
        "link" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::Link);
            true
        }
        "visited" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::Visited);
            true
        }
        "first-child" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::FirstChild);
            true
        }
        "last-child" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::LastChild);
            true
        }
        "only-child" if functional.is_none() => {
            sel.pseudos.push(PseudoClass::OnlyChild);
            true
        }
        "nth-child" => {
            if let Some(arg) = functional.and_then(parse_nth) {
                sel.pseudos.push(PseudoClass::NthChild { a: arg.0, b: arg.1 });
                true
            } else {
                false
            }
        }
        "nth-last-child" => {
            if let Some(arg) = functional.and_then(parse_nth) {
                sel.pseudos
                    .push(PseudoClass::NthLastChild { a: arg.0, b: arg.1 });
                true
            } else {
                false
            }
        }
        "not" => {
            if let Some(arg) = functional {
                let list = parse_selector_list(arg);
                if list.is_empty() {
                    false
                } else {
                    sel.pseudos.push(PseudoClass::Not(list));
                    true
                }
            } else {
                false
            }
        }
        "is" => {
            if let Some(arg) = functional {
                let list = parse_selector_list(arg);
                if list.is_empty() {
                    false
                } else {
                    sel.pseudos.push(PseudoClass::Is(list));
                    true
                }
            } else {
                false
            }
        }
        "where" => {
            if let Some(arg) = functional {
                let list = parse_selector_list(arg);
                if list.is_empty() {
                    false
                } else {
                    sel.pseudos.push(PseudoClass::Where(list));
                    true
                }
            } else {
                false
            }
        }
        _ => false,
    }
}

fn parse_nth(raw: &str) -> Option<(i32, i32)> {
    let s = raw.trim().to_ascii_lowercase().replace(' ', "");
    if s == "odd" {
        return Some((2, 1));
    }
    if s == "even" {
        return Some((2, 0));
    }
    if let Some(n) = s.strip_suffix('n') {
        let a = if n.is_empty() || n == "+" {
            1
        } else if n == "-" {
            -1
        } else {
            n.parse().ok()?
        };
        return Some((a, 0));
    }
    if let Some(pos) = s.find('n') {
        let a_raw = &s[..pos];
        let a = if a_raw.is_empty() || a_raw == "+" {
            1
        } else if a_raw == "-" {
            -1
        } else {
            a_raw.parse().ok()?
        };
        let b_raw = &s[pos + 1..];
        let b = if b_raw.is_empty() {
            0
        } else {
            b_raw.parse().ok()?
        };
        return Some((a, b));
    }
    s.parse::<i32>().ok().map(|b| (0, b))
}

#[inline]
fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[s.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[s.len() - 1] == b'\'')
        {
            return &s[1..s.len() - 1];
        }
    }
    s
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'-'
}

#[inline]
fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

pub(crate) fn matches_selector_list(doc: &Document, node_id: NodeId, list: &[ComplexSelector]) -> bool {
    list.iter().any(|sel| matches_complex(doc, node_id, sel))
}

fn matches_complex(doc: &Document, node_id: NodeId, sel: &ComplexSelector) -> bool {
    let n = sel.parts.len();
    if n == 0 {
        return false;
    }
    let Some((last_simple, _)) = sel.parts.last() else {
        return false;
    };
    if !matches_simple(doc, node_id, last_simple) {
        return false;
    }
    if n == 1 {
        return true;
    }
    match_chain(doc, node_id, &sel.parts, n - 1)
}

fn match_chain(
    doc: &Document,
    current_id: NodeId,
    parts: &[(SimpleSelector, Option<Combinator>)],
    matched_idx: usize,
) -> bool {
    if matched_idx == 0 {
        return true;
    }
    let prev_idx = matched_idx - 1;
    let (prev_simple, comb) = &parts[prev_idx];
    match comb {
        Some(Combinator::Child) => {
            if let Some(pid) = doc.parent(current_id) {
                if matches_simple(doc, pid, prev_simple) {
                    return match_chain(doc, pid, parts, prev_idx);
                }
            }
            false
        }
        Some(Combinator::Descendant) | None => {
            let mut anc = doc.parent(current_id);
            while let Some(pid) = anc {
                if matches_simple(doc, pid, prev_simple)
                    && match_chain(doc, pid, parts, prev_idx)
                {
                    return true;
                }
                anc = doc.parent(pid);
            }
            false
        }
    }
}

fn matches_simple(doc: &Document, node_id: NodeId, sel: &SimpleSelector) -> bool {
    if sel.unmatchable_dynamic {
        return false;
    }
    let Some(node) = doc.get(node_id) else {
        return false;
    };
    let NodeKind::Element { tag, attrs, .. } = &node.kind else {
        return false;
    };
    if let Some(ref req_tag) = sel.tag {
        if tag != req_tag {
            return false;
        }
    }
    if let Some(ref req_id) = sel.id {
        let actual = attrs
            .iter()
            .find(|(k, _)| k == "id")
            .map(|(_, v)| v.as_str());
        if actual != Some(req_id.as_str()) {
            return false;
        }
    }
    if !sel.classes.is_empty() {
        let class_attr = attrs
            .iter()
            .find(|(k, _)| k == "class")
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        for req_cls in &sel.classes {
            if !class_attr.split_ascii_whitespace().any(|c| c == req_cls) {
                return false;
            }
        }
    }
    for (attr_name, matcher, insensitive) in &sel.attrs {
        let Some((_, actual)) = attrs.iter().find(|(k, _)| k == attr_name) else {
            return false;
        };
        let ok = attr_matches(actual, matcher, *insensitive);
        if !ok {
            return false;
        }
    }
    for pseudo in &sel.pseudos {
        if !matches_pseudo(doc, node_id, tag, attrs, pseudo) {
            return false;
        }
    }
    true
}

fn attr_matches(actual: &str, matcher: &AttrMatch, insensitive: bool) -> bool {
    let left = if insensitive {
        actual.to_ascii_lowercase()
    } else {
        actual.to_string()
    };
    let norm = |v: &str| {
        if insensitive {
            v.to_ascii_lowercase()
        } else {
            v.to_string()
        }
    };
    match matcher {
        AttrMatch::Exists => true,
        AttrMatch::Equals(v) => left == norm(v),
        AttrMatch::Includes(v) => {
            let needle = norm(v);
            left.split_ascii_whitespace().any(|w| w == needle)
        }
        AttrMatch::Prefix(v) => {
            let needle = norm(v);
            !needle.is_empty() && left.starts_with(&needle)
        }
        AttrMatch::Suffix(v) => {
            let needle = norm(v);
            !needle.is_empty() && left.ends_with(&needle)
        }
        AttrMatch::Contains(v) => {
            let needle = norm(v);
            !needle.is_empty() && left.contains(&needle)
        }
    }
}

fn matches_pseudo(
    doc: &Document,
    node_id: NodeId,
    tag: &str,
    attrs: &[(String, String)],
    pseudo: &PseudoClass,
) -> bool {
    match pseudo {
        PseudoClass::Root => doc.document_element() == Some(node_id),
        PseudoClass::Link | PseudoClass::Visited => {
            matches!(tag, "a" | "area" | "link")
                && attrs.iter().any(|(k, v)| k == "href" && !v.is_empty())
        }
        PseudoClass::FirstChild => element_index(doc, node_id) == Some(1),
        PseudoClass::LastChild => {
            element_index(doc, node_id) == element_sibling_count(doc, node_id) && element_sibling_count(doc, node_id).is_some()
        }
        PseudoClass::OnlyChild => element_sibling_count(doc, node_id) == Some(1),
        PseudoClass::NthChild { a, b } => element_index(doc, node_id)
            .map(|idx| nth_matches(*a, *b, idx as i32))
            .unwrap_or(false),
        PseudoClass::NthLastChild { a, b } => {
            match (element_index(doc, node_id), element_sibling_count(doc, node_id)) {
                (Some(idx), Some(count)) => nth_matches(*a, *b, (count - idx + 1) as i32),
                _ => false,
            }
        }
        PseudoClass::Not(list) => !list.iter().any(|sel| matches_complex(doc, node_id, sel)),
        PseudoClass::Is(list) | PseudoClass::Where(list) => {
            list.iter().any(|sel| matches_complex(doc, node_id, sel))
        }
    }
}

fn nth_matches(a: i32, b: i32, index: i32) -> bool {
    if a == 0 {
        index == b
    } else {
        let delta = index - b;
        delta % a == 0 && delta / a >= 0
    }
}

fn element_index(doc: &Document, node_id: NodeId) -> Option<usize> {
    let parent = doc.parent(node_id)?;
    let mut idx = 0usize;
    for &cid in doc.children(parent) {
        if matches!(doc.get(cid).map(|n| &n.kind), Some(NodeKind::Element { .. })) {
            idx += 1;
            if cid == node_id {
                return Some(idx);
            }
        }
    }
    None
}

fn element_sibling_count(doc: &Document, node_id: NodeId) -> Option<usize> {
    let parent = doc.parent(node_id)?;
    Some(
        doc.children(parent)
            .iter()
            .filter(|&&cid| matches!(doc.get(cid).map(|n| &n.kind), Some(NodeKind::Element { .. })))
            .count(),
    )
}

// ---------------------------------------------------------------------------
// CSS Stylesheet & Declaration Parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Declaration {
    property: String,
    value: String,
    important: bool,
}

#[derive(Clone, Debug)]
struct Rule {
    selector: ComplexSelector,
    declarations: std::sync::Arc<[Declaration]>,
    order: u32,
}

fn strip_css_comments(input: &str) -> std::borrow::Cow<'_, str> {
    if !input.contains("/*") {
        return std::borrow::Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

fn parse_stylesheet(css: &str, next_order: &mut u32, viewport_width: f32) -> Vec<Rule> {
    let cleaned = strip_css_comments(css);
    let mut rules = Vec::new();
    parse_stylesheet_block(&cleaned, next_order, &mut rules, viewport_width);
    rules
}

fn parse_stylesheet_block(
    css: &str,
    next_order: &mut u32,
    rules: &mut Vec<Rule>,
    viewport_width: f32,
) {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }

        // At-rules (@media, @import, @font-face, @keyframes, ...)
        if bytes[i] == b'@' {
            let header_start = i;
            let mut brace_pos = None;
            let mut semi_pos = None;
            while i < len {
                if bytes[i] == b'{' {
                    brace_pos = Some(i);
                    break;
                }
                if bytes[i] == b';' {
                    semi_pos = Some(i);
                    break;
                }
                i += 1;
            }
            if let Some(bp) = brace_pos {
                let header = css[header_start..bp].trim().to_ascii_lowercase();
                let block_end = find_matching_brace(css, bp);
                let inner = &css[bp + 1..block_end];
                // Apply screen/all media rules that match a desktop viewport.
                // Mobile-only max-width queries (e.g. Hacker News at <=750px) stay inactive.
                if header.starts_with("@media") && media_query_applies(&header, viewport_width) {
                    parse_stylesheet_block(inner, next_order, rules, viewport_width);
                } else if header.starts_with("@layer")
                    && !header.starts_with("@layer properties")
                {
                    parse_stylesheet_block(inner, next_order, rules, viewport_width);
                }
                i = (block_end + 1).min(len);
            } else if let Some(sp) = semi_pos {
                i = sp + 1;
            } else {
                break;
            }
            continue;
        }

        // Normal rule: selector { declarations }
        let sel_start = i;
        while i < len && bytes[i] != b'{' {
            i += 1;
        }
        if i >= len {
            break;
        }
        let sel_text = css[sel_start..i].trim();
        let block_end = find_matching_brace(css, i);
        let decl_text = &css[i + 1..block_end];
        i = (block_end + 1).min(len);

        let declarations: std::sync::Arc<[Declaration]> = parse_declarations(decl_text).into();
        if declarations.is_empty() {
            continue;
        }
        for selector in parse_selector_list(sel_text) {
            rules.push(Rule {
                selector,
                declarations: std::sync::Arc::clone(&declarations),
                order: *next_order,
            });
            *next_order += 1;
        }
    }
}

fn find_matching_brace(s: &str, open_idx: usize) -> usize {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    s.len()
}

fn parse_declarations(block: &str) -> Vec<Declaration> {
    let mut decls = Vec::new();
    let mut start = 0;
    let mut paren_depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let bytes = block.as_bytes();

    for i in 0..=bytes.len() {
        let is_end = i == bytes.len();
        if !is_end {
            let b = bytes[i];
            if let Some(q) = in_quote {
                if b == q {
                    in_quote = None;
                }
                continue;
            }
            match b {
                b'"' | b'\'' => {
                    in_quote = Some(b);
                    continue;
                }
                b'(' => {
                    paren_depth += 1;
                    continue;
                }
                b')' => {
                    paren_depth = paren_depth.saturating_sub(1);
                    continue;
                }
                b';' if paren_depth == 0 => {}
                _ => continue,
            }
        }
        let part = block[start..i].trim();
        start = i + 1;
        if part.is_empty() {
            continue;
        }
        let Some(colon) = part.find(':') else {
            continue;
        };
        let prop = part[..colon].trim().to_ascii_lowercase();
        if prop.is_empty() {
            continue;
        }
        let raw_val = part[colon + 1..].trim();
        let (val, important) = extract_important(raw_val);
        if val.is_empty() {
            continue;
        }
        decls.push(Declaration {
            property: prop,
            value: val.to_string(),
            important,
        });
    }
    decls
}

fn extract_important(raw: &str) -> (&str, bool) {
    let trimmed = raw.trim();
    if let Some(pos) = trimmed.rfind('!') {
        let flag = trimmed[pos + 1..].trim();
        if flag.eq_ignore_ascii_case("important") {
            return (trimmed[..pos].trim(), true);
        }
    }
    (trimmed, false)
}

// ---------------------------------------------------------------------------
// Cascade & Style Application
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Priority {
    important: bool,
    inline: bool,
    id_count: u32,
    class_count: u32,
    tag_count: u32,
    order: u32,
}

#[derive(Default)]
struct WinnerMap {
    display: Option<(Priority, String)>,
    color: Option<(Priority, String)>,
    background: Option<(Priority, String)>,
    font_size: Option<(Priority, String)>,
    font_family: Option<(Priority, String)>,
    font_weight: Option<(Priority, String)>,
    font_style: Option<(Priority, String)>,
    text_decoration: Option<(Priority, String)>,
    text_align: Option<(Priority, String)>,
    margin_top: Option<(Priority, String)>,
    margin_right: Option<(Priority, String)>,
    margin_bottom: Option<(Priority, String)>,
    margin_left: Option<(Priority, String)>,
    padding_top: Option<(Priority, String)>,
    padding_right: Option<(Priority, String)>,
    padding_bottom: Option<(Priority, String)>,
    padding_left: Option<(Priority, String)>,
    width: Option<(Priority, String)>,
    height: Option<(Priority, String)>,
    flex_direction: Option<(Priority, String)>,
    flex_wrap: Option<(Priority, String)>,
    justify_content: Option<(Priority, String)>,
    align_items: Option<(Priority, String)>,
    align_self: Option<(Priority, String)>,
    flex_grow: Option<(Priority, String)>,
    flex_shrink: Option<(Priority, String)>,
    flex_basis: Option<(Priority, String)>,
    flex: Option<(Priority, String)>,
    gap: Option<(Priority, String)>,
    row_gap: Option<(Priority, String)>,
    column_gap: Option<(Priority, String)>,
    visibility: Option<(Priority, String)>,
    vertical_align: Option<(Priority, String)>,
    border_collapse: Option<(Priority, String)>,
    border_spacing: Option<(Priority, String)>,
    table_layout: Option<(Priority, String)>,
    float: Option<(Priority, String)>,
    overflow: Option<(Priority, String)>,
    overflow_x: Option<(Priority, String)>,
    overflow_y: Option<(Priority, String)>,
    clip: Option<(Priority, String)>,
    clip_path: Option<(Priority, String)>,
    border_width: Option<(Priority, String)>,
    border: Option<(Priority, String)>,
    grid_template_columns: Option<(Priority, String)>,
    grid_column: Option<(Priority, String)>,
    grid_column_start: Option<(Priority, String)>,
    grid_column_end: Option<(Priority, String)>,
    box_sizing: Option<(Priority, String)>,
    position: Option<(Priority, String)>,
    top: Option<(Priority, String)>,
    right: Option<(Priority, String)>,
    bottom: Option<(Priority, String)>,
    left: Option<(Priority, String)>,
    z_index: Option<(Priority, String)>,
    opacity: Option<(Priority, String)>,
    border_radius: Option<(Priority, String)>,
    order: Option<(Priority, String)>,
    text_transform: Option<(Priority, String)>,
    letter_spacing: Option<(Priority, String)>,
    line_height: Option<(Priority, String)>,
    border_color: Option<(Priority, String)>,
    border_top: Option<(Priority, String)>,
    border_right: Option<(Priority, String)>,
    border_bottom: Option<(Priority, String)>,
    border_left: Option<(Priority, String)>,
    border_top_width: Option<(Priority, String)>,
    border_right_width: Option<(Priority, String)>,
    border_bottom_width: Option<(Priority, String)>,
    border_left_width: Option<(Priority, String)>,
    max_width: Option<(Priority, String)>,
    min_width: Option<(Priority, String)>,
    white_space: Option<(Priority, String)>,
    custom: HashMap<String, (Priority, String)>,
}

impl WinnerMap {
    fn set(slot: &mut Option<(Priority, String)>, prio: Priority, val: &str) {
        if slot.as_ref().map(|(p, _)| prio >= *p).unwrap_or(true) {
            *slot = Some((prio, val.to_string()));
        }
    }

    fn apply_decl(&mut self, decl: &Declaration, base_prio: Priority) {
        let prio = Priority {
            important: decl.important,
            ..base_prio
        };
        let v = decl.value.as_str();
        match decl.property.as_str() {
            "display" => Self::set(&mut self.display, prio, v),
            "color" => Self::set(&mut self.color, prio, v),
            "background-color" | "background" => Self::set(&mut self.background, prio, v),
            "font-size" => Self::set(&mut self.font_size, prio, v),
            "font-family" => Self::set(&mut self.font_family, prio, v),
            "font-weight" => Self::set(&mut self.font_weight, prio, v),
            "font-style" => Self::set(&mut self.font_style, prio, v),
            "text-decoration" | "text-decoration-line" => {
                Self::set(&mut self.text_decoration, prio, v)
            }
            "text-align" => Self::set(&mut self.text_align, prio, v),
            "margin" => {
                let (t, r, b, l) = expand_box_shorthand(v);
                if let Some(x) = t {
                    Self::set(&mut self.margin_top, prio, x);
                }
                if let Some(x) = r {
                    Self::set(&mut self.margin_right, prio, x);
                }
                if let Some(x) = b {
                    Self::set(&mut self.margin_bottom, prio, x);
                }
                if let Some(x) = l {
                    Self::set(&mut self.margin_left, prio, x);
                }
            }
            "margin-top" => Self::set(&mut self.margin_top, prio, v),
            "margin-right" => Self::set(&mut self.margin_right, prio, v),
            "margin-bottom" => Self::set(&mut self.margin_bottom, prio, v),
            "margin-left" => Self::set(&mut self.margin_left, prio, v),
            "padding" => {
                let (t, r, b, l) = expand_box_shorthand(v);
                if let Some(x) = t {
                    Self::set(&mut self.padding_top, prio, x);
                }
                if let Some(x) = r {
                    Self::set(&mut self.padding_right, prio, x);
                }
                if let Some(x) = b {
                    Self::set(&mut self.padding_bottom, prio, x);
                }
                if let Some(x) = l {
                    Self::set(&mut self.padding_left, prio, x);
                }
            }
            "padding-top" => Self::set(&mut self.padding_top, prio, v),
            "padding-right" => Self::set(&mut self.padding_right, prio, v),
            "padding-bottom" => Self::set(&mut self.padding_bottom, prio, v),
            "padding-left" => Self::set(&mut self.padding_left, prio, v),
            "width" => Self::set(&mut self.width, prio, v),
            "height" => Self::set(&mut self.height, prio, v),
            "flex-direction" => Self::set(&mut self.flex_direction, prio, v),
            "flex-wrap" => Self::set(&mut self.flex_wrap, prio, v),
            "justify-content" => Self::set(&mut self.justify_content, prio, v),
            "align-items" => Self::set(&mut self.align_items, prio, v),
            "align-self" => Self::set(&mut self.align_self, prio, v),
            "flex-grow" => Self::set(&mut self.flex_grow, prio, v),
            "flex-shrink" => Self::set(&mut self.flex_shrink, prio, v),
            "flex-basis" => Self::set(&mut self.flex_basis, prio, v),
            "flex" => Self::set(&mut self.flex, prio, v),
            "gap" => Self::set(&mut self.gap, prio, v),
            "row-gap" => Self::set(&mut self.row_gap, prio, v),
            "column-gap" => Self::set(&mut self.column_gap, prio, v),
            "visibility" => Self::set(&mut self.visibility, prio, v),
            "vertical-align" => Self::set(&mut self.vertical_align, prio, v),
            "border-collapse" => Self::set(&mut self.border_collapse, prio, v),
            "border-spacing" => Self::set(&mut self.border_spacing, prio, v),
            "table-layout" => Self::set(&mut self.table_layout, prio, v),
            "float" => Self::set(&mut self.float, prio, v),
            "overflow" => Self::set(&mut self.overflow, prio, v),
            "overflow-x" => Self::set(&mut self.overflow_x, prio, v),
            "overflow-y" => Self::set(&mut self.overflow_y, prio, v),
            "clip" => Self::set(&mut self.clip, prio, v),
            "clip-path" => Self::set(&mut self.clip_path, prio, v),
            "border-width" => Self::set(&mut self.border_width, prio, v),
            "border" => Self::set(&mut self.border, prio, v),
            "border-top" => Self::set(&mut self.border_top, prio, v),
            "border-right" => Self::set(&mut self.border_right, prio, v),
            "border-bottom" => Self::set(&mut self.border_bottom, prio, v),
            "border-left" => Self::set(&mut self.border_left, prio, v),
            "border-top-width" => Self::set(&mut self.border_top_width, prio, v),
            "border-right-width" => Self::set(&mut self.border_right_width, prio, v),
            "border-bottom-width" => Self::set(&mut self.border_bottom_width, prio, v),
            "border-left-width" => Self::set(&mut self.border_left_width, prio, v),
            "border-color" => Self::set(&mut self.border_color, prio, v),
            "max-width" => Self::set(&mut self.max_width, prio, v),
            "min-width" => Self::set(&mut self.min_width, prio, v),
            "white-space" => Self::set(&mut self.white_space, prio, v),
            "text-transform" => Self::set(&mut self.text_transform, prio, v),
            "letter-spacing" => Self::set(&mut self.letter_spacing, prio, v),
            "line-height" => Self::set(&mut self.line_height, prio, v),
            "grid-template-columns" => Self::set(&mut self.grid_template_columns, prio, v),
            "grid-column" => Self::set(&mut self.grid_column, prio, v),
            "grid-column-start" => Self::set(&mut self.grid_column_start, prio, v),
            "grid-column-end" => Self::set(&mut self.grid_column_end, prio, v),
            "box-sizing" => Self::set(&mut self.box_sizing, prio, v),
            "position" => Self::set(&mut self.position, prio, v),
            "top" => Self::set(&mut self.top, prio, v),
            "right" => Self::set(&mut self.right, prio, v),
            "bottom" => Self::set(&mut self.bottom, prio, v),
            "left" => Self::set(&mut self.left, prio, v),
            "z-index" => Self::set(&mut self.z_index, prio, v),
            "opacity" => Self::set(&mut self.opacity, prio, v),
            "border-radius" => Self::set(&mut self.border_radius, prio, v),
            "order" => Self::set(&mut self.order, prio, v),
            other if other.starts_with("--") => {
                let slot = self.custom.entry(other.to_string()).or_insert((prio, v.to_string()));
                if prio >= slot.0 {
                    *slot = (prio, v.to_string());
                }
            }
            "flex-flow" => {
                for token in v.split_ascii_whitespace() {
                    let t = token.to_ascii_lowercase();
                    match t.as_str() {
                        "row" | "row-reverse" | "column" | "column-reverse" => {
                            Self::set(&mut self.flex_direction, prio, token);
                        }
                        "nowrap" | "wrap" | "wrap-reverse" => {
                            Self::set(&mut self.flex_wrap, prio, token);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn expand_box_shorthand(val: &str) -> (Option<&str>, Option<&str>, Option<&str>, Option<&str>) {
    let parts: Vec<&str> = val.split_ascii_whitespace().collect();
    match parts.len() {
        1 => (Some(parts[0]), Some(parts[0]), Some(parts[0]), Some(parts[0])),
        2 => (Some(parts[0]), Some(parts[1]), Some(parts[0]), Some(parts[1])),
        3 => (Some(parts[0]), Some(parts[1]), Some(parts[2]), Some(parts[1])),
        4.. => (Some(parts[0]), Some(parts[1]), Some(parts[2]), Some(parts[3])),
        _ => (None, None, None, None),
    }
}

/// Applies user-agent defaults, external stylesheets, `<style>` elements, and inline
/// `style="..."` attributes to every element node in `doc`.
/// Pre-parsed stylesheet indexed by the rightmost compound selector for fast matching.
#[derive(Clone, Debug)]
pub struct CompiledStylesheet {
    rules: Vec<Rule>,
    order_span: u32,
    by_id: HashMap<String, Vec<u32>>,
    by_class: HashMap<String, Vec<u32>>,
    by_tag: HashMap<String, Vec<u32>>,
    universal: Vec<u32>,
    /// Precomputed specificities `(id, class, tag)` indexed in lockstep with `rules`.
    specificities: Vec<(u32, u32, u32)>,
}

impl CompiledStylesheet {
    pub fn compile(css: &str, viewport_width: f32) -> Self {
        let mut next_order = 1u32;
        let rules = parse_stylesheet(css, &mut next_order, viewport_width);
        let order_span = next_order.saturating_sub(1);
        let mut by_id: HashMap<String, Vec<u32>> = HashMap::new();
        let mut by_class: HashMap<String, Vec<u32>> = HashMap::new();
        let mut by_tag: HashMap<String, Vec<u32>> = HashMap::new();
        let mut universal: Vec<u32> = Vec::new();
        let mut specificities = Vec::with_capacity(rules.len());

        for (idx, rule) in rules.iter().enumerate() {
            let ridx = idx as u32;
            specificities.push(rule.selector.specificity());
            if let Some((last, _)) = rule.selector.parts.last() {
                if let Some(ref id) = last.id {
                    by_id.entry(id.clone()).or_default().push(ridx);
                } else if let Some(cls) = last.classes.first() {
                    by_class.entry(cls.clone()).or_default().push(ridx);
                } else if let Some(ref tag) = last.tag {
                    by_tag.entry(tag.clone()).or_default().push(ridx);
                } else {
                    universal.push(ridx);
                }
            } else {
                universal.push(ridx);
            }
        }

        Self {
            rules,
            order_span,
            by_id,
            by_class,
            by_tag,
            universal,
            specificities,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

/// Compile a CSS stylesheet once for reuse across pages or restyle passes.
pub fn compile_stylesheet(css: &str, viewport_width: f32) -> CompiledStylesheet {
    CompiledStylesheet::compile(css, viewport_width)
}

pub fn apply_styles(doc: &mut Document, external_stylesheets: &[&str]) {
    apply_styles_for_viewport(doc, external_stylesheets, 1024.0);
}

/// Like [`apply_styles`], but evaluates `@media` queries against `viewport_width`.
pub fn apply_styles_for_viewport(
    doc: &mut Document,
    external_stylesheets: &[&str],
    viewport_width: f32,
) {
    let mut sheets: Vec<CompiledStylesheet> = Vec::with_capacity(external_stylesheets.len() + 2);
    for css in external_stylesheets {
        if !css.trim().is_empty() {
            sheets.push(CompiledStylesheet::compile(css, viewport_width));
        }
    }
    let refs: Vec<&CompiledStylesheet> = sheets.iter().collect();
    apply_styles_with_compiled(doc, &refs, viewport_width);
}

/// Apply pre-compiled external stylesheets plus inline `<style>` tags in `doc`.
pub fn apply_styles_with_compiled(
    doc: &mut Document,
    external_sheets: &[&CompiledStylesheet],
    viewport_width: f32,
) {
    let root_style = ComputedStyle::default();
    let initial: Vec<(NodeId, ComputedStyle)> = doc
        .children(doc.root)
        .iter()
        .rev()
        .map(|&child| (child, root_style.clone()))
        .collect();
    apply_styles_from_roots(doc, external_sheets, viewport_width, initial);
}

/// Incrementally restyle only the subtree rooted at `subtree_root` using its parent's computed style.
pub fn apply_styles_subtree(
    doc: &mut Document,
    subtree_root: NodeId,
    external_sheets: &[&CompiledStylesheet],
    viewport_width: f32,
) {
    if subtree_root == doc.root {
        apply_styles_with_compiled(doc, external_sheets, viewport_width);
        return;
    }
    let parent_style = doc
        .parent(subtree_root)
        .and_then(|pid| doc.get(pid))
        .and_then(|n| n.computed())
        .cloned()
        .unwrap_or_default();
    apply_styles_from_roots(doc, external_sheets, viewport_width, vec![(subtree_root, parent_style)]);
}

fn apply_styles_from_roots(
    doc: &mut Document,
    external_sheets: &[&CompiledStylesheet],
    viewport_width: f32,
    mut stack: Vec<(NodeId, ComputedStyle)>,
) {
    // Compile inline <style> elements once for this pass.
    let style_nodes = doc.find_all_by_tag("style");
    let mut inline_sheets: Vec<CompiledStylesheet> = Vec::with_capacity(style_nodes.len());
    for sid in style_nodes {
        let mut css = String::new();
        for &child in doc.children(sid) {
            if let Some(NodeKind::Text(t)) = doc.get(child).map(|n| &n.kind) {
                css.push_str(t);
            }
        }
        if !css.trim().is_empty() {
            inline_sheets.push(CompiledStylesheet::compile(&css, viewport_width));
        }
    }

    let total_sheets = external_sheets.len() + inline_sheets.len();
    let mut sheet_offsets: Vec<u32> = Vec::with_capacity(total_sheets);
    let mut next_order = 0u32;
    let mut max_rules = 0usize;
    for s in external_sheets.iter().copied().chain(inline_sheets.iter()) {
        sheet_offsets.push(next_order);
        next_order = next_order.saturating_add(s.order_span);
        if s.rules.len() > max_rules {
            max_rules = s.rules.len();
        }
    }
    next_order = next_order.saturating_add(1);

    // Reusable scratch buffers across the whole tree walk (zero alloc per element).
    let mut seen: Vec<u32> = vec![0; max_rules];
    let mut stamp: u32 = 0;
    let mut candidates: Vec<u32> = Vec::with_capacity(32);
    let mut children: Vec<NodeId> = Vec::with_capacity(16);

    while let Some((node_id, parent_style)) = stack.pop() {
        let (mut style, mut winners, inline_style) = {
            let Some(Node {
                kind: NodeKind::Element { tag, attrs, .. },
                ..
            }) = doc.get(node_id)
            else {
                continue;
            };

            let mut inline_css: Option<String> = None;
            let mut has_hidden_attr = false;
            let mut elem_id: Option<&str> = None;
            let mut elem_class: Option<&str> = None;
            for (k, v) in attrs {
                match k.as_str() {
                    "style" => inline_css = Some(v.clone()),
                    "hidden" => has_hidden_attr = true,
                    "id" => elem_id = Some(v.as_str()),
                    "class" => elem_class = Some(v.as_str()),
                    _ => {}
                }
            }

            let mut style = ua_default_style(tag, &parent_style, has_hidden_attr);
            apply_presentational_hints(&mut style, tag, attrs);
            let mut winners = WinnerMap::default();

            if total_sheets > 0 {
                for (si, sheet) in external_sheets
                    .iter()
                    .copied()
                    .chain(inline_sheets.iter())
                    .enumerate()
                {
                    if sheet.rules.is_empty() {
                        continue;
                    }
                    let offset = sheet_offsets[si];
                    candidates.clear();
                    stamp = stamp.wrapping_add(1);
                    if stamp == 0 {
                        seen.fill(0);
                        stamp = 1;
                    }

                    let mut push_bucket = |bucket: &[u32]| {
                        for &ridx in bucket {
                            let u = ridx as usize;
                            if seen[u] != stamp {
                                seen[u] = stamp;
                                candidates.push(ridx);
                            }
                        }
                    };

                    if !sheet.universal.is_empty() {
                        push_bucket(&sheet.universal);
                    }
                    if let Some(bucket) = sheet.by_tag.get(tag.as_str()) {
                        push_bucket(bucket);
                    }
                    if let Some(id_val) = elem_id {
                        if let Some(bucket) = sheet.by_id.get(id_val) {
                            push_bucket(bucket);
                        }
                    }
                    if let Some(cls_attr) = elem_class {
                        for cls in cls_attr.split_ascii_whitespace() {
                            if let Some(bucket) = sheet.by_class.get(cls) {
                                push_bucket(bucket);
                            }
                        }
                    }

                    for &ridx in &candidates {
                        let u = ridx as usize;
                        let rule = &sheet.rules[u];
                        if matches_complex(doc, node_id, &rule.selector) {
                            let (id_count, class_count, tag_count) = sheet.specificities[u];
                            let prio = Priority {
                                important: false,
                                inline: false,
                                id_count,
                                class_count,
                                tag_count,
                                order: rule.order.saturating_add(offset),
                            };
                            for decl in rule.declarations.iter() {
                                winners.apply_decl(decl, prio);
                            }
                        }
                    }
                }
            }

            (style, winners, inline_css)
        };

        if let Some(ref inline_css) = inline_style {
            let cleaned = strip_css_comments(inline_css);
            let decls = parse_declarations(&cleaned);
            let prio = Priority {
                important: false,
                inline: true,
                id_count: 0,
                class_count: 0,
                tag_count: 0,
                order: next_order,
            };
            next_order = next_order.saturating_add(1);
            for decl in &decls {
                winners.apply_decl(decl, prio);
            }
        }

        apply_custom_properties(&mut style, &winners);
        resolve_winner_vars_in_place(&mut winners, &style.custom_properties);
        apply_winners(&mut style, &winners, parent_style.font_size);

        if let Some(NodeKind::Element { computed, .. }) =
            doc.get_mut(node_id).map(|n| &mut n.kind)
        {
            **computed = style.clone();
        }

        if style.display != Display::None {
            children.clear();
            children.extend_from_slice(doc.children(node_id));
            if let Some(sr) = doc.open_shadow_root(node_id) {
                children.extend_from_slice(doc.children(sr));
            }
            let n = children.len();
            if n > 0 {
                for &child in children[1..].iter().rev() {
                    stack.push((child, style.clone()));
                }
                stack.push((children[0], style));
            }
        }
    }
}

fn ua_default_style(tag: &str, parent: &ComputedStyle, hidden_attr: bool) -> ComputedStyle {
    let mut s = ComputedStyle {
        display: Display::Inline,
        color: parent.color,
        background: None,
        font_size: parent.font_size,
        font_family: parent.font_family,
        bold: parent.bold,
        italic: parent.italic,
        underline: parent.underline,
        text_align: parent.text_align,
        text_transform: parent.text_transform,
        letter_spacing: parent.letter_spacing,
        line_height: parent.line_height,
        white_space_nowrap: parent.white_space_nowrap,
        custom_properties: Arc::clone(&parent.custom_properties),
        visibility_hidden: parent.visibility_hidden,
        border_collapse: parent.border_collapse,
        border_spacing_h: parent.border_spacing_h,
        border_spacing_v: parent.border_spacing_v,
        ..ComputedStyle::default()
    };

    match tag {
        "head" | "script" | "style" | "meta" | "link" | "title" | "base" | "template"
        | "param" | "source" | "track" | "area" | "datalist" => {
            s.display = Display::None;
        }
        "html" => {
            s.display = Display::Block;
            s.font_size = 16.0;
        }
        "body" => {
            s.display = Display::Block;
            s.background = Some(Color::WHITE);
            s.margin_top = 8.0;
            s.margin_bottom = 8.0;
            s.margin_left = 8.0;
            s.margin_right = 8.0;
        }
        "h1" => {
            s.display = Display::Block;
            s.font_size = 32.0;
            s.bold = true;
            s.margin_top = 16.0;
            s.margin_bottom = 12.0;
        }
        "h2" => {
            s.display = Display::Block;
            s.font_size = 24.0;
            s.bold = true;
            s.margin_top = 14.0;
            s.margin_bottom = 10.0;
        }
        "h3" => {
            s.display = Display::Block;
            s.font_size = 18.72;
            s.bold = true;
            s.margin_top = 12.0;
            s.margin_bottom = 8.0;
        }
        "h4" => {
            s.display = Display::Block;
            s.font_size = 16.0;
            s.bold = true;
            s.margin_top = 10.0;
            s.margin_bottom = 8.0;
        }
        "h5" => {
            s.display = Display::Block;
            s.font_size = 13.28;
            s.bold = true;
            s.margin_top = 8.0;
            s.margin_bottom = 6.0;
        }
        "h6" => {
            s.display = Display::Block;
            s.font_size = 10.72;
            s.bold = true;
            s.margin_top = 8.0;
            s.margin_bottom = 6.0;
        }
        "p" => {
            s.display = Display::Block;
            s.margin_top = 10.0;
            s.margin_bottom = 10.0;
        }
        "ul" | "ol" => {
            s.display = Display::Block;
            s.margin_top = 10.0;
            s.margin_bottom = 10.0;
            s.padding_left = 24.0;
        }
        "li" => {
            s.display = Display::ListItem;
            s.margin_top = 2.0;
            s.margin_bottom = 2.0;
        }
        "blockquote" => {
            s.display = Display::Block;
            s.margin_top = 10.0;
            s.margin_bottom = 10.0;
            s.margin_left = 24.0;
            s.margin_right = 24.0;
        }
        "pre" => {
            s.display = Display::Block;
            s.font_family = FontFamily::Monospace;
            s.margin_top = 10.0;
            s.margin_bottom = 10.0;
            s.padding_top = 6.0;
            s.padding_bottom = 6.0;
            s.padding_left = 8.0;
            s.padding_right = 8.0;
            s.background = Some(Color::rgb(245, 245, 245));
        }
        "hr" => {
            s.display = Display::Block;
            s.margin_top = 8.0;
            s.margin_bottom = 8.0;
        }
        "div" | "section" | "article" | "nav" | "header" | "footer" | "main" | "aside"
        | "form" | "fieldset" | "figure" | "figcaption" | "address" | "details" | "summary"
        | "dl" | "dt" | "dd" | "hgroup" | "noscript" | "center" => {
            s.display = Display::Block;
        }
        "table" => {
            s.display = Display::Table;
            s.border_spacing_h = 2.0;
            s.border_spacing_v = 2.0;
        }
        "thead" => {
            s.display = Display::TableHeaderGroup;
        }
        "tbody" => {
            s.display = Display::TableRowGroup;
        }
        "tfoot" => {
            s.display = Display::TableFooterGroup;
        }
        "tr" => {
            s.display = Display::TableRow;
        }
        "td" | "th" => {
            s.display = Display::TableCell;
            s.padding_top = 1.0;
            s.padding_bottom = 1.0;
            s.padding_left = 1.0;
            s.padding_right = 1.0;
            s.vertical_align = VerticalAlign::Middle;
            if tag == "th" {
                s.bold = true;
                s.text_align = TextAlign::Center;
            }
        }
        "caption" => {
            s.display = Display::TableCaption;
            s.text_align = TextAlign::Center;
        }
        "colgroup" | "col" => {
            s.display = Display::None;
        }
        "a" => {
            s.color = Color::rgb(0, 0, 238);
            s.underline = true;
        }
        "b" | "strong" => {
            s.bold = true;
        }
        "em" | "i" | "cite" | "dfn" | "var" => {
            s.italic = true;
        }
        "u" | "ins" => {
            s.underline = true;
        }
        "small" => {
            s.font_size = (parent.font_size * 0.83).max(8.0);
        }
        "button" | "input" | "select" | "textarea" => {
            s.display = Display::Inline;
            s.color = Color::BLACK;
            s.padding_top = 2.0;
            s.padding_bottom = 2.0;
            s.padding_left = 6.0;
            s.padding_right = 6.0;
        }
        _ => {}
    }

    if hidden_attr {
        s.display = Display::None;
    }

    s
}

fn apply_winners(style: &mut ComputedStyle, w: &WinnerMap, parent_font_size: f32) {
    // Font size first so `em` units below resolve against the element's own font size.
    if let Some((_, val)) = &w.font_size {
        if let Some(fs) = parse_font_size(val, parent_font_size) {
            style.font_size = fs;
        }
    }
    let elem_fs = style.font_size;

    if let Some((_, val)) = &w.display {
        let v = val.trim();
        if v.eq_ignore_ascii_case("block") || v.eq_ignore_ascii_case("flow-root") {
            style.display = Display::Block;
        } else if v.eq_ignore_ascii_case("inline") {
            style.display = Display::Inline;
        } else if v.eq_ignore_ascii_case("inline-block") {
            style.display = Display::InlineBlock;
        } else if v.eq_ignore_ascii_case("inline-flex") {
            style.display = Display::InlineFlex;
        } else if v.eq_ignore_ascii_case("grid") {
            style.display = Display::Grid;
        } else if v.eq_ignore_ascii_case("inline-grid") {
            style.display = Display::InlineGrid;
        } else if v.eq_ignore_ascii_case("none")
            || v.eq_ignore_ascii_case("table-column")
            || v.eq_ignore_ascii_case("table-column-group")
        {
            style.display = Display::None;
        } else if v.eq_ignore_ascii_case("flex") {
            style.display = Display::Flex;
        } else if v.eq_ignore_ascii_case("list-item") {
            style.display = Display::ListItem;
        } else if v.eq_ignore_ascii_case("table") {
            style.display = Display::Table;
        } else if v.eq_ignore_ascii_case("inline-table") {
            style.display = Display::InlineTable;
        } else if v.eq_ignore_ascii_case("table-row-group") {
            style.display = Display::TableRowGroup;
        } else if v.eq_ignore_ascii_case("table-header-group") {
            style.display = Display::TableHeaderGroup;
        } else if v.eq_ignore_ascii_case("table-footer-group") {
            style.display = Display::TableFooterGroup;
        } else if v.eq_ignore_ascii_case("table-row") {
            style.display = Display::TableRow;
        } else if v.eq_ignore_ascii_case("table-cell") {
            style.display = Display::TableCell;
        } else if v.eq_ignore_ascii_case("table-caption") {
            style.display = Display::TableCaption;
        }
    }
    if let Some((_, val)) = &w.color {
        if let Some(c) = parse_color(val) {
            style.color = c;
        }
    }
    if let Some((_, val)) = &w.background {
        let v = val.trim();
        if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("transparent") {
            style.background = None;
        } else if let Some(c) = parse_background_color(val) {
            style.background = Some(c);
        }
    }
    if let Some((_, val)) = &w.font_family {
        if let Some(fam) = parse_font_family(val) {
            style.font_family = fam;
        }
    }
    if let Some((_, val)) = &w.font_weight {
        let v = val.trim();
        if v.eq_ignore_ascii_case("bold")
            || v.eq_ignore_ascii_case("bolder")
            || matches!(v, "600" | "700" | "800" | "900")
        {
            style.bold = true;
        } else if v.eq_ignore_ascii_case("normal")
            || v.eq_ignore_ascii_case("lighter")
            || matches!(v, "100" | "200" | "300" | "400" | "500")
        {
            style.bold = false;
        }
    }
    if let Some((_, val)) = &w.font_style {
        let v = val.trim();
        if v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique") {
            style.italic = true;
        } else if v.eq_ignore_ascii_case("normal") {
            style.italic = false;
        }
    }
    if let Some((_, val)) = &w.text_decoration {
        let lower = val.trim().to_ascii_lowercase();
        if lower.contains("underline") {
            style.underline = true;
        } else if lower.contains("none") {
            style.underline = false;
        }
    }
    if let Some((_, val)) = &w.text_align {
        let v = val.trim();
        if v.eq_ignore_ascii_case("left") || v.eq_ignore_ascii_case("start") {
            style.text_align = TextAlign::Left;
        } else if v.eq_ignore_ascii_case("center") {
            style.text_align = TextAlign::Center;
        } else if v.eq_ignore_ascii_case("right") || v.eq_ignore_ascii_case("end") {
            style.text_align = TextAlign::Right;
        } else if v.eq_ignore_ascii_case("justify") {
            style.text_align = TextAlign::Justify;
        }
    }

    if let Some((_, v)) = &w.margin_top {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 600.0) {
            style.margin_top = px;
        }
    }
    if let Some((_, v)) = &w.margin_right {
        if v.trim().eq_ignore_ascii_case("auto") {
            style.margin_right_auto = true;
            style.margin_right = 0.0;
        } else if let Some(px) = parse_length(v, elem_fs, 16.0, 800.0) {
            style.margin_right_auto = false;
            style.margin_right = px;
        }
    }
    if let Some((_, v)) = &w.margin_bottom {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 600.0) {
            style.margin_bottom = px;
        }
    }
    if let Some((_, v)) = &w.margin_left {
        if v.trim().eq_ignore_ascii_case("auto") {
            style.margin_left_auto = true;
            style.margin_left = 0.0;
        } else if let Some(px) = parse_length(v, elem_fs, 16.0, 800.0) {
            style.margin_left_auto = false;
            style.margin_left = px;
        }
    }

    if let Some((_, v)) = &w.padding_top {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 600.0) {
            style.padding_top = px;
        }
    }
    if let Some((_, v)) = &w.padding_right {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 800.0) {
            style.padding_right = px;
        }
    }
    if let Some((_, v)) = &w.padding_bottom {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 600.0) {
            style.padding_bottom = px;
        }
    }
    if let Some((_, v)) = &w.padding_left {
        if let Some(px) = parse_length(v, elem_fs, 16.0, 800.0) {
            style.padding_left = px;
        }
    }

    if let Some((_, v)) = &w.width {
        apply_specified_size(v, elem_fs, 800.0, &mut style.width, &mut style.width_pct);
    }
    if let Some((_, v)) = &w.height {
        apply_specified_size(v, elem_fs, 600.0, &mut style.height, &mut style.height_pct);
    }

    if let Some((_, v)) = &w.flex_direction {
        let v = v.trim();
        if v.eq_ignore_ascii_case("row") {
            style.flex_direction = FlexDirection::Row;
        } else if v.eq_ignore_ascii_case("row-reverse") {
            style.flex_direction = FlexDirection::RowReverse;
        } else if v.eq_ignore_ascii_case("column") {
            style.flex_direction = FlexDirection::Column;
        } else if v.eq_ignore_ascii_case("column-reverse") {
            style.flex_direction = FlexDirection::ColumnReverse;
        }
    }
    if let Some((_, v)) = &w.flex_wrap {
        let v = v.trim();
        if v.eq_ignore_ascii_case("nowrap") {
            style.flex_wrap = FlexWrap::Nowrap;
        } else if v.eq_ignore_ascii_case("wrap") || v.eq_ignore_ascii_case("wrap-reverse") {
            style.flex_wrap = FlexWrap::Wrap;
        }
    }
    if let Some((_, v)) = &w.justify_content {
        let v = v.trim();
        if v.eq_ignore_ascii_case("flex-start")
            || v.eq_ignore_ascii_case("start")
            || v.eq_ignore_ascii_case("left")
        {
            style.justify_content = JustifyContent::FlexStart;
        } else if v.eq_ignore_ascii_case("flex-end")
            || v.eq_ignore_ascii_case("end")
            || v.eq_ignore_ascii_case("right")
        {
            style.justify_content = JustifyContent::FlexEnd;
        } else if v.eq_ignore_ascii_case("center") {
            style.justify_content = JustifyContent::Center;
        } else if v.eq_ignore_ascii_case("space-between") {
            style.justify_content = JustifyContent::SpaceBetween;
        } else if v.eq_ignore_ascii_case("space-around") {
            style.justify_content = JustifyContent::SpaceAround;
        } else if v.eq_ignore_ascii_case("space-evenly") {
            style.justify_content = JustifyContent::SpaceEvenly;
        }
    }
    if let Some((_, v)) = &w.align_items {
        if let Some(a) = parse_align_items(v) {
            style.align_items = a;
        }
    }
    if let Some((_, v)) = &w.align_self {
        let v = v.trim();
        if v.eq_ignore_ascii_case("auto") {
            style.align_self = AlignSelf::Auto;
        } else if v.eq_ignore_ascii_case("stretch") {
            style.align_self = AlignSelf::Stretch;
        } else if v.eq_ignore_ascii_case("flex-start")
            || v.eq_ignore_ascii_case("start")
            || v.eq_ignore_ascii_case("self-start")
        {
            style.align_self = AlignSelf::FlexStart;
        } else if v.eq_ignore_ascii_case("flex-end")
            || v.eq_ignore_ascii_case("end")
            || v.eq_ignore_ascii_case("self-end")
        {
            style.align_self = AlignSelf::FlexEnd;
        } else if v.eq_ignore_ascii_case("center") {
            style.align_self = AlignSelf::Center;
        }
    }
    if let Some((_, v)) = &w.flex {
        apply_flex_shorthand(style, v, elem_fs);
    }
    if let Some((_, v)) = &w.flex_grow {
        if let Ok(n) = v.trim().parse::<f32>() {
            if n.is_finite() && n >= 0.0 {
                style.flex_grow = n;
            }
        }
    }
    if let Some((_, v)) = &w.flex_shrink {
        if let Ok(n) = v.trim().parse::<f32>() {
            if n.is_finite() && n >= 0.0 {
                style.flex_shrink = n;
            }
        }
    }
    if let Some((_, v)) = &w.flex_basis {
        style.flex_basis = parse_flex_basis(v, elem_fs);
    }
    if let Some((_, v)) = &w.gap {
        let parts: Vec<&str> = v.split_ascii_whitespace().collect();
        if let Some(first) = parts.first() {
            if let Some(px) = parse_gap_length(first, elem_fs) {
                style.row_gap = px;
                style.column_gap = px;
            }
        }
        if let Some(second) = parts.get(1) {
            if let Some(px) = parse_gap_length(second, elem_fs) {
                style.column_gap = px;
            }
        }
    }
    if let Some((_, v)) = &w.row_gap {
        if let Some(px) = parse_gap_length(v, elem_fs) {
            style.row_gap = px;
        }
    }
    if let Some((_, v)) = &w.column_gap {
        if let Some(px) = parse_gap_length(v, elem_fs) {
            style.column_gap = px;
        }
    }
    if let Some((_, v)) = &w.visibility {
        let v = v.trim();
        if v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse") {
            style.visibility_hidden = true;
        } else if v.eq_ignore_ascii_case("visible") {
            style.visibility_hidden = false;
        }
    }
    if let Some((_, v)) = &w.vertical_align {
        let v = v.trim();
        if v.eq_ignore_ascii_case("top") || v.eq_ignore_ascii_case("text-top") {
            style.vertical_align = VerticalAlign::Top;
        } else if v.eq_ignore_ascii_case("middle") || v.eq_ignore_ascii_case("center") {
            style.vertical_align = VerticalAlign::Middle;
        } else if v.eq_ignore_ascii_case("bottom") || v.eq_ignore_ascii_case("text-bottom") {
            style.vertical_align = VerticalAlign::Bottom;
        } else if v.eq_ignore_ascii_case("baseline") {
            style.vertical_align = VerticalAlign::Baseline;
        }
    }
    if let Some((_, v)) = &w.border_collapse {
        let v = v.trim();
        if v.eq_ignore_ascii_case("collapse") {
            style.border_collapse = true;
        } else if v.eq_ignore_ascii_case("separate") {
            style.border_collapse = false;
        }
    }
    if let Some((_, v)) = &w.border_spacing {
        let parts: Vec<&str> = v.split_ascii_whitespace().collect();
        if let Some(first) = parts.first() {
            if let Some(px) = parse_length(first, elem_fs, 16.0, 800.0) {
                style.border_spacing_h = px.max(0.0);
                style.border_spacing_v = px.max(0.0);
            }
        }
        if let Some(second) = parts.get(1) {
            if let Some(px) = parse_length(second, elem_fs, 16.0, 600.0) {
                style.border_spacing_v = px.max(0.0);
            }
        }
    }
    if let Some((_, v)) = &w.table_layout {
        style.table_layout_fixed = v.trim().eq_ignore_ascii_case("fixed");
    }
    if let Some((_, v)) = &w.float {
        let v = v.trim();
        if v.eq_ignore_ascii_case("left") {
            style.float = Float::Left;
        } else if v.eq_ignore_ascii_case("right") {
            style.float = Float::Right;
        } else if v.eq_ignore_ascii_case("none") {
            style.float = Float::None;
        }
    }
    let overflow_hidden = |raw: &str| {
        let t = raw.trim();
        t.eq_ignore_ascii_case("hidden")
            || t.eq_ignore_ascii_case("clip")
            || t.eq_ignore_ascii_case("scroll")
            || t.eq_ignore_ascii_case("auto")
    };
    if let Some((_, v)) = &w.overflow {
        style.overflow_hidden = overflow_hidden(v);
    }
    if let Some((_, v)) = &w.overflow_x {
        if overflow_hidden(v) {
            style.overflow_hidden = true;
        }
    }
    if let Some((_, v)) = &w.overflow_y {
        if overflow_hidden(v) {
            style.overflow_hidden = true;
        }
    }
    if let Some((_, v)) = &w.clip {
        if clip_rect_hides(v) {
            style.clip_hidden = true;
        }
    }
    if let Some((_, v)) = &w.clip_path {
        if clip_path_hides(v) {
            style.clip_hidden = true;
        }
    }
    if let Some((_, v)) = &w.grid_template_columns {
        style.grid_template_columns = parse_track_list(v);
    }
    if let Some((_, v)) = &w.grid_column {
        style.grid_column = parse_grid_column(v);
    }
    if let Some((_, v)) = &w.grid_column_start {
        style.grid_column.start = parse_grid_line(v);
    }
    if let Some((_, v)) = &w.grid_column_end {
        if let Some(span) = parse_span(v) {
            style.grid_column.span = Some(span);
        } else {
            style.grid_column.end = parse_grid_line(v);
        }
    }
    if let Some((_, v)) = &w.box_sizing {
        match v.trim().to_ascii_lowercase().as_str() {
            "border-box" => style.box_sizing = BoxSizing::BorderBox,
            "content-box" => style.box_sizing = BoxSizing::ContentBox,
            _ => {}
        }
    }
    if let Some((_, v)) = &w.position {
        style.position = match v.trim().to_ascii_lowercase().as_str() {
            "relative" => Position::Relative,
            "absolute" => Position::Absolute,
            "fixed" => Position::Fixed,
            "sticky" => Position::Sticky,
            "static" => Position::Static,
            _ => style.position,
        };
    }
    if let Some((_, v)) = &w.top {
        style.top = parse_css_len(v, elem_fs);
    }
    if let Some((_, v)) = &w.right {
        style.right = parse_css_len(v, elem_fs);
    }
    if let Some((_, v)) = &w.bottom {
        style.bottom = parse_css_len(v, elem_fs);
    }
    if let Some((_, v)) = &w.left {
        style.left = parse_css_len(v, elem_fs);
    }
    if let Some((_, v)) = &w.z_index {
        let t = v.trim();
        if t.eq_ignore_ascii_case("auto") {
            style.z_index = None;
        } else {
            style.z_index = t.parse::<i32>().ok();
        }
    }
    if let Some((_, v)) = &w.opacity {
        if let Ok(n) = v.trim().parse::<f32>() {
            if n.is_finite() {
                style.opacity = n.clamp(0.0, 1.0);
            }
        }
    }
    if let Some((_, v)) = &w.border_radius {
        if let Some(len) = parse_css_len(v.split_ascii_whitespace().next().unwrap_or(v), elem_fs) {
            style.border_radius = len;
        }
    }
    if let Some((_, v)) = &w.order {
        if let Ok(n) = v.trim().parse::<i32>() {
            style.order = n;
        }
    }
    if let Some((_, v)) = &w.text_transform {
        match v.trim().to_ascii_lowercase().as_str() {
            "uppercase" => style.text_transform = TextTransform::Uppercase,
            "lowercase" => style.text_transform = TextTransform::Lowercase,
            "capitalize" => style.text_transform = TextTransform::Capitalize,
            "none" => style.text_transform = TextTransform::None,
            _ => {}
        }
    }
    if let Some((_, v)) = &w.letter_spacing {
        if v.trim().eq_ignore_ascii_case("normal") {
            style.letter_spacing = 0.0;
        } else if let Some(px) = parse_length(v, elem_fs, 16.0, elem_fs) {
            style.letter_spacing = px;
        }
    }
    if let Some((_, v)) = &w.line_height {
        let t = v.trim();
        if t.eq_ignore_ascii_case("normal") {
            style.line_height = None;
        } else if let Ok(n) = t.parse::<f32>() {
            if n.is_finite() && n > 0.0 {
                style.line_height = Some(n * elem_fs);
            }
        } else if is_unitless_calc(t) {
            if let Some(n) = parse_length(t, elem_fs, 16.0, elem_fs) {
                if n.is_finite() && n > 0.0 {
                    style.line_height = Some(n * elem_fs);
                }
            }
        } else if let Some(px) = parse_length(t, elem_fs, 16.0, elem_fs) {
            style.line_height = Some(px.max(0.0));
        }
    }
    if let Some((_, v)) = &w.max_width {
        apply_specified_size(
            v,
            elem_fs,
            800.0,
            &mut style.max_width,
            &mut style.max_width_pct,
        );
    }
    if let Some((_, v)) = &w.min_width {
        apply_specified_size(
            v,
            elem_fs,
            800.0,
            &mut style.min_width,
            &mut style.min_width_pct,
        );
    }
    if let Some((_, v)) = &w.white_space {
        let t = v.trim().to_ascii_lowercase();
        style.white_space_nowrap = matches!(t.as_str(), "nowrap" | "pre");
    }
    if let Some((_, v)) = &w.border_color {
        if let Some(c) = parse_color(v.split_ascii_whitespace().next().unwrap_or(v)) {
            style.border_color = c;
        }
    }
    if let Some((_, v)) = &w.border {
        apply_border_shorthand(style, v, elem_fs, true, true, true, true);
    }
    if let Some((_, v)) = &w.border_top {
        apply_border_shorthand(style, v, elem_fs, true, false, false, false);
    }
    if let Some((_, v)) = &w.border_right {
        apply_border_shorthand(style, v, elem_fs, false, true, false, false);
    }
    if let Some((_, v)) = &w.border_bottom {
        apply_border_shorthand(style, v, elem_fs, false, false, true, false);
    }
    if let Some((_, v)) = &w.border_left {
        apply_border_shorthand(style, v, elem_fs, false, false, false, true);
    }
    if let Some((_, v)) = &w.border_width {
        if let Some(px) = parse_border_width_token(v, elem_fs) {
            style.border_top_width = px;
            style.border_right_width = px;
            style.border_bottom_width = px;
            style.border_left_width = px;
            style.border_width = px;
        }
    }
    if let Some((_, v)) = &w.border_top_width {
        if let Some(px) = parse_border_width_token(v, elem_fs) {
            style.border_top_width = px;
        }
    }
    if let Some((_, v)) = &w.border_right_width {
        if let Some(px) = parse_border_width_token(v, elem_fs) {
            style.border_right_width = px;
        }
    }
    if let Some((_, v)) = &w.border_bottom_width {
        if let Some(px) = parse_border_width_token(v, elem_fs) {
            style.border_bottom_width = px;
        }
    }
    if let Some((_, v)) = &w.border_left_width {
        if let Some(px) = parse_border_width_token(v, elem_fs) {
            style.border_left_width = px;
        }
    }
    style.border_width = style
        .border_top_width
        .max(style.border_right_width)
        .max(style.border_bottom_width)
        .max(style.border_left_width)
        .max(style.border_width);
}

fn apply_border_shorthand(
    style: &mut ComputedStyle,
    val: &str,
    elem_fs: f32,
    top: bool,
    right: bool,
    bottom: bool,
    left: bool,
) {
    let lower = val.trim().to_ascii_lowercase();
    if lower == "none" || lower == "hidden" {
        if top {
            style.border_top_width = 0.0;
        }
        if right {
            style.border_right_width = 0.0;
        }
        if bottom {
            style.border_bottom_width = 0.0;
        }
        if left {
            style.border_left_width = 0.0;
        }
        return;
    }
    let mut width = None;
    for token in val.split_ascii_whitespace() {
        if width.is_none() {
            if let Some(px) = parse_border_width_token(token, elem_fs) {
                width = Some(px);
                continue;
            }
        }
        if let Some(c) = parse_color(token) {
            style.border_color = c;
        }
    }
    let px = width.unwrap_or(3.0);
    if top {
        style.border_top_width = px;
    }
    if right {
        style.border_right_width = px;
    }
    if bottom {
        style.border_bottom_width = px;
    }
    if left {
        style.border_left_width = px;
    }
}

fn apply_custom_properties(style: &mut ComputedStyle, winners: &WinnerMap) {
    // Fast path: most elements declare no custom properties — keep sharing the parent's Arc.
    if winners.custom.is_empty() {
        return;
    }
    let unchanged = winners.custom.iter().all(|(name, (_, value))| {
        !value.contains("var(")
            && style
                .custom_properties
                .get(name)
                .map(String::as_str)
                == Some(value.as_str())
    });
    if unchanged {
        return;
    }
    let props = Arc::make_mut(&mut style.custom_properties);
    for (name, (_, value)) in &winners.custom {
        props.insert(name.clone(), value.clone());
    }
    // Only clone & resolve entries that actually reference `var(...)`.
    let pending: Vec<(String, String)> = props
        .iter()
        .filter(|(_, v)| v.contains("var("))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (name, raw) in pending {
        if let Some(resolved) = resolve_css_vars(&raw, props, 0) {
            if resolved != raw {
                props.insert(name, resolved);
            }
        }
    }
}

fn resolve_winner_vars_in_place(winners: &mut WinnerMap, props: &HashMap<String, String>) {
    macro_rules! resolve_slot {
        ($field:ident) => {
            if let Some((_, val)) = winners.$field.as_mut() {
                if val.contains('(') {
                    if let Some(resolved) = resolve_css_vars(val, props, 0) {
                        *val = resolved;
                    }
                }
            }
        };
    }
    resolve_slot!(display);
    resolve_slot!(color);
    resolve_slot!(background);
    resolve_slot!(font_size);
    resolve_slot!(font_family);
    resolve_slot!(font_weight);
    resolve_slot!(font_style);
    resolve_slot!(text_decoration);
    resolve_slot!(text_align);
    resolve_slot!(margin_top);
    resolve_slot!(margin_right);
    resolve_slot!(margin_bottom);
    resolve_slot!(margin_left);
    resolve_slot!(padding_top);
    resolve_slot!(padding_right);
    resolve_slot!(padding_bottom);
    resolve_slot!(padding_left);
    resolve_slot!(width);
    resolve_slot!(height);
    resolve_slot!(flex_direction);
    resolve_slot!(flex_wrap);
    resolve_slot!(justify_content);
    resolve_slot!(align_items);
    resolve_slot!(align_self);
    resolve_slot!(flex_grow);
    resolve_slot!(flex_shrink);
    resolve_slot!(flex_basis);
    resolve_slot!(flex);
    resolve_slot!(gap);
    resolve_slot!(row_gap);
    resolve_slot!(column_gap);
    resolve_slot!(visibility);
    resolve_slot!(vertical_align);
    resolve_slot!(border_collapse);
    resolve_slot!(border_spacing);
    resolve_slot!(table_layout);
    resolve_slot!(float);
    resolve_slot!(overflow);
    resolve_slot!(overflow_x);
    resolve_slot!(overflow_y);
    resolve_slot!(clip);
    resolve_slot!(clip_path);
    resolve_slot!(border_width);
    resolve_slot!(border);
    resolve_slot!(grid_template_columns);
    resolve_slot!(grid_column);
    resolve_slot!(grid_column_start);
    resolve_slot!(grid_column_end);
    resolve_slot!(box_sizing);
    resolve_slot!(position);
    resolve_slot!(top);
    resolve_slot!(right);
    resolve_slot!(bottom);
    resolve_slot!(left);
    resolve_slot!(z_index);
    resolve_slot!(opacity);
    resolve_slot!(border_radius);
    resolve_slot!(order);
    resolve_slot!(text_transform);
    resolve_slot!(letter_spacing);
    resolve_slot!(line_height);
    resolve_slot!(border_color);
    resolve_slot!(border_top);
    resolve_slot!(border_right);
    resolve_slot!(border_bottom);
    resolve_slot!(border_left);
    resolve_slot!(border_top_width);
    resolve_slot!(border_right_width);
    resolve_slot!(border_bottom_width);
    resolve_slot!(border_left_width);
    resolve_slot!(max_width);
    resolve_slot!(min_width);
    resolve_slot!(white_space);
}

fn resolve_css_vars(input: &str, props: &HashMap<String, String>, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    if !input.contains('(') {
        return Some(input.to_string());
    }
    let mut out = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 4 <= bytes.len() && bytes[i..i + 4].eq_ignore_ascii_case(b"var(") {
            let start = i + 4;
            let mut depth_p = 1usize;
            let mut j = start;
            while j < bytes.len() && depth_p > 0 {
                match bytes[j] {
                    b'(' => depth_p += 1,
                    b')' => depth_p -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth_p != 0 {
                return None;
            }
            let inner = input[start..j - 1].trim();
            let (name, fallback) = split_var_args(inner);
            let replacement = if let Some(val) = props.get(name) {
                resolve_css_vars(val, props, depth + 1)
            } else {
                None
            };
            if let Some(val) = replacement {
                out.push_str(&val);
            } else if let Some(fb) = fallback {
                let resolved_fb = resolve_css_vars(fb, props, depth + 1)?;
                out.push_str(&resolved_fb);
            } else {
                return None;
            }
            i = j;
        } else {
            out.push(input[i..].chars().next()?);
            i += input[i..].chars().next()?.len_utf8();
        }
    }
    Some(out)
}

fn split_var_args(inner: &str) -> (&str, Option<&str>) {
    let mut depth = 0usize;
    for (i, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                return (inner[..i].trim(), Some(inner[i + 1..].trim()));
            }
            _ => {}
        }
    }
    (inner.trim(), None)
}

fn apply_specified_size(
    raw: &str,
    elem_fs: f32,
    pct_base: f32,
    px_slot: &mut Option<f32>,
    pct_slot: &mut Option<f32>,
) {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        *px_slot = None;
        *pct_slot = None;
        return;
    }
    if let Some(pct) = parse_percent(trimmed) {
        *pct_slot = Some(pct);
        *px_slot = Some((pct * pct_base / 100.0).max(0.0));
        return;
    }
    if let Some(px) = parse_length(trimmed, elem_fs, 16.0, pct_base) {
        *px_slot = Some(px);
        *pct_slot = None;
    }
}

/// Desktop-oriented media matching. Print rules are ignored; max-width queries
/// narrower than a typical laptop viewport are treated as non-matching.
fn media_query_applies(header: &str, viewport_width: f32) -> bool {
    let h = header.to_ascii_lowercase();
    if h.contains("print") && !h.contains("screen") {
        return false;
    }
    let viewport = if viewport_width.is_finite() && viewport_width > 0.0 {
        viewport_width
    } else {
        1024.0
    };
    if let Some(max_w) = media_feature_px(&h, "max-width", viewport) {
        if max_w + 0.5 < viewport {
            return false;
        }
    }
    if let Some(min_w) = media_feature_px(&h, "min-width", viewport) {
        if min_w > viewport + 0.5 {
            return false;
        }
    }
    true
}

fn media_feature_px(header: &str, feature: &str, viewport_width: f32) -> Option<f32> {
    let idx = header.find(feature)?;
    let rest = header[idx + feature.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let token: String = rest
        .chars()
        .take_while(|c| {
            c.is_ascii_digit() || matches!(*c, '.' | 'p' | 'x' | 'e' | 'm' | 'r')
        })
        .collect();
    parse_length(&token, 16.0, 16.0, viewport_width)
}

fn clip_rect_hides(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if s == "auto" || s == "none" {
        return false;
    }
    let inner = s
        .strip_prefix("rect(")
        .and_then(|r| r.strip_suffix(')'))
        .unwrap_or("");
    if inner.is_empty() {
        return false;
    }
    let parts: Vec<f32> = inner
        .split(|c| c == ',' || c == ' ')
        .filter(|p| !p.is_empty())
        .filter_map(|p| parse_length(p, 16.0, 16.0, 0.0))
        .collect();
    if parts.len() < 4 {
        return false;
    }
    let (top, right, bottom, left) = (parts[0], parts[1], parts[2], parts[3]);
    (right - left).abs() <= 1.0 && (bottom - top).abs() <= 1.0
}

fn clip_path_hides(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if s == "none" {
        return false;
    }
    let Some(inner) = s.strip_prefix("inset(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    let first = inner.split_whitespace().next().unwrap_or("");
    parse_percent(first).map(|p| p >= 50.0).unwrap_or(false)
}

fn parse_css_len(raw: &str, elem_fs: f32) -> Option<CssLen> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "auto" || s.is_empty() {
        return None;
    }
    if let Some(pct) = parse_percent(&s) {
        return Some(CssLen::Pct(pct));
    }
    parse_length(&s, elem_fs, 16.0, 800.0).map(CssLen::Px)
}

pub fn parse_track_list(raw: &str) -> Vec<TrackPiece> {
    let mut pieces = Vec::new();
    for token in split_tracks(raw) {
        let t = token.trim();
        if t.is_empty() {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if let Some(inner) = lower.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
            if let Some((count_raw, tracks_raw)) = inner.split_once(',') {
                let kind = match count_raw.trim() {
                    "auto-fill" => TrackRepeat::AutoFill,
                    "auto-fit" => TrackRepeat::AutoFit,
                    n => TrackRepeat::Count(n.parse::<u32>().unwrap_or(1).max(1)),
                };
                let tracks: Vec<TrackSize> = split_tracks(tracks_raw)
                    .into_iter()
                    .filter_map(|p| parse_track_size(&p))
                    .collect();
                if !tracks.is_empty() {
                    pieces.push(TrackPiece::Repeat { kind, tracks });
                }
            }
            continue;
        }
        if let Some(size) = parse_track_size(t) {
            pieces.push(TrackPiece::Size(size));
        }
    }
    pieces
}

fn parse_track_size(raw: &str) -> Option<TrackSize> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "auto" {
        return Some(TrackSize::Auto);
    }
    if let Some(inner) = s.strip_prefix("minmax(").and_then(|v| v.strip_suffix(')')) {
        let mut parts = split_tracks(inner);
        if parts.len() >= 2 {
            let min = parse_track_size(&parts.remove(0))?;
            let max = parse_track_size(&parts.remove(0))?;
            return Some(TrackSize::MinMax {
                min: Box::new(min),
                max: Box::new(max),
            });
        }
        return None;
    }
    if let Some(num) = s.strip_suffix("fr") {
        return num.trim().parse::<f32>().ok().map(TrackSize::Fr);
    }
    if let Some(num) = s.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(TrackSize::Pct);
    }
    if let Some(num) = s.strip_suffix("px") {
        return num.trim().parse::<f32>().ok().map(TrackSize::Px);
    }
    s.parse::<f32>().ok().map(TrackSize::Px)
}

fn split_tracks(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in raw.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            ',' if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_grid_column(raw: &str) -> GridColumn {
    let s = raw.trim();
    let mut col = GridColumn::default();
    if let Some((a, b)) = s.split_once('/') {
        let left = a.trim();
        let right = b.trim();
        if let Some(span) = parse_span(left) {
            col.span = Some(span);
        } else {
            col.start = parse_grid_line(left);
        }
        if let Some(span) = parse_span(right) {
            col.span = Some(span);
        } else {
            col.end = parse_grid_line(right);
        }
        return col;
    }
    if let Some(span) = parse_span(s) {
        col.span = Some(span);
        return col;
    }
    col.start = parse_grid_line(s);
    col
}

fn parse_span(raw: &str) -> Option<u32> {
    let s = raw.trim().to_ascii_lowercase();
    let rest = s.strip_prefix("span")?.trim();
    rest.parse::<u32>().ok().filter(|n| *n > 0)
}

fn parse_grid_line(raw: &str) -> Option<i32> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("auto") || s.is_empty() {
        return None;
    }
    s.parse::<i32>().ok()
}

fn parse_percent(val: &str) -> Option<f32> {
    let s = val.trim();
    let num = s.strip_suffix('%')?;
    num.trim()
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n.max(0.0))
}

fn parse_border_width_token(val: &str, elem_fs: f32) -> Option<f32> {
    match val.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        other => parse_length(other, elem_fs, 16.0, 800.0).map(|px| px.max(0.0)),
    }
}

fn attr_get<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn parse_html_size(val: &str) -> (Option<f32>, Option<f32>) {
    let s = val.trim();
    if s.is_empty() {
        return (None, None);
    }
    if let Some(pct) = parse_percent(s) {
        return (None, Some(pct));
    }
    let num = s.strip_suffix("px").unwrap_or(s).trim();
    match num.parse::<f32>() {
        Ok(n) if n.is_finite() && n >= 0.0 => (Some(n), None),
        _ => (None, None),
    }
}

/// HTML presentational attributes used heavily by sites such as Hacker News.
fn apply_presentational_hints(style: &mut ComputedStyle, tag: &str, attrs: &[(String, String)]) {
    if let Some(w) = attr_get(attrs, "width") {
        let (px, pct) = parse_html_size(w);
        if pct.is_some() || px.is_some() {
            style.width = px.or_else(|| pct.map(|p| p * 800.0 / 100.0));
            style.width_pct = pct;
        }
    }
    if let Some(h) = attr_get(attrs, "height") {
        let (px, pct) = parse_html_size(h);
        if pct.is_some() || px.is_some() {
            style.height = px.or_else(|| pct.map(|p| p * 600.0 / 100.0));
            style.height_pct = pct;
        }
    }
    if let Some(bg) = attr_get(attrs, "bgcolor") {
        if let Some(c) = parse_color(bg) {
            style.background = Some(c);
        }
    }
    if let Some(align) = attr_get(attrs, "align") {
        match align.trim().to_ascii_lowercase().as_str() {
            "left" => style.text_align = TextAlign::Left,
            "center" | "middle" => style.text_align = TextAlign::Center,
            "right" => style.text_align = TextAlign::Right,
            _ => {}
        }
    }
    if let Some(valign) = attr_get(attrs, "valign") {
        match valign.trim().to_ascii_lowercase().as_str() {
            "top" => style.vertical_align = VerticalAlign::Top,
            "middle" | "center" => style.vertical_align = VerticalAlign::Middle,
            "bottom" => style.vertical_align = VerticalAlign::Bottom,
            "baseline" => style.vertical_align = VerticalAlign::Baseline,
            _ => {}
        }
    }

    if tag == "table" {
        if let Some(sp) = attr_get(attrs, "cellspacing") {
            if let Ok(n) = sp.trim().parse::<f32>() {
                if n.is_finite() && n >= 0.0 {
                    style.border_spacing_h = n;
                    style.border_spacing_v = n;
                }
            }
        }
        if let Some(border) = attr_get(attrs, "border") {
            let n = border.trim().parse::<f32>().unwrap_or(if border.is_empty() { 1.0 } else { 0.0 });
            if n.is_finite() && n > 0.0 {
                style.border_width = n;
            } else {
                style.border_width = 0.0;
            }
        }
    }
}

fn parse_font_family(val: &str) -> Option<FontFamily> {
    for raw in val.split(',') {
        let name = raw
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_ascii_lowercase();
        match name.as_str() {
            "sans-serif" | "sans" | "system-ui" | "ui-sans-serif" | "arial" | "helvetica" => {
                return Some(FontFamily::SansSerif);
            }
            "serif" | "ui-serif" | "times" | "times new roman" | "georgia" => {
                return Some(FontFamily::Serif);
            }
            "monospace" | "ui-monospace" | "mono" | "courier" | "courier new" | "menlo"
            | "consolas" => {
                return Some(FontFamily::Monospace);
            }
            _ => {}
        }
    }
    // Unknown named families still resolve to the default generic.
    if val.trim().is_empty() {
        None
    } else {
        Some(FontFamily::SansSerif)
    }
}

fn parse_align_items(val: &str) -> Option<AlignItems> {
    match val.trim().to_ascii_lowercase().as_str() {
        "stretch" | "normal" => Some(AlignItems::Stretch),
        "flex-start" | "start" | "self-start" => Some(AlignItems::FlexStart),
        "flex-end" | "end" | "self-end" => Some(AlignItems::FlexEnd),
        "center" => Some(AlignItems::Center),
        _ => None,
    }
}

fn parse_gap_length(val: &str, elem_fs: f32) -> Option<f32> {
    if val.trim().eq_ignore_ascii_case("normal") {
        return Some(0.0);
    }
    parse_length(val, elem_fs, 16.0, 800.0).map(|px| px.max(0.0))
}

fn parse_flex_basis(val: &str, elem_fs: f32) -> FlexBasis {
    let lower = val.trim().to_ascii_lowercase();
    if lower == "auto" || lower == "content" || lower == "max-content" || lower == "min-content" {
        FlexBasis::Auto
    } else if let Some(pct) = parse_percent(&lower) {
        FlexBasis::Percent(pct)
    } else if let Some(px) = parse_length(&lower, elem_fs, 16.0, 800.0) {
        FlexBasis::Length(px.max(0.0))
    } else {
        FlexBasis::Auto
    }
}

fn apply_flex_shorthand(style: &mut ComputedStyle, val: &str, elem_fs: f32) {
    let lower = val.trim().to_ascii_lowercase();
    match lower.as_str() {
        "none" => {
            style.flex_grow = 0.0;
            style.flex_shrink = 0.0;
            style.flex_basis = FlexBasis::Auto;
            return;
        }
        "auto" => {
            style.flex_grow = 1.0;
            style.flex_shrink = 1.0;
            style.flex_basis = FlexBasis::Auto;
            return;
        }
        "initial" => {
            style.flex_grow = 0.0;
            style.flex_shrink = 1.0;
            style.flex_basis = FlexBasis::Auto;
            return;
        }
        _ => {}
    }

    let parts: Vec<&str> = lower.split_ascii_whitespace().collect();
    match parts.as_slice() {
        [one] => {
            if let Ok(n) = one.parse::<f32>() {
                if n.is_finite() && n >= 0.0 {
                    style.flex_grow = n;
                    style.flex_shrink = 1.0;
                    style.flex_basis = FlexBasis::Length(0.0);
                    return;
                }
            }
            style.flex_basis = parse_flex_basis(one, elem_fs);
        }
        [a, b] => {
            if let Ok(g) = a.parse::<f32>() {
                if g.is_finite() && g >= 0.0 {
                    style.flex_grow = g;
                }
            }
            if let Ok(s) = b.parse::<f32>() {
                if s.is_finite() && s >= 0.0 {
                    style.flex_shrink = s;
                    style.flex_basis = FlexBasis::Length(0.0);
                    return;
                }
            }
            style.flex_basis = parse_flex_basis(b, elem_fs);
        }
        [a, b, c, ..] => {
            if let Ok(g) = a.parse::<f32>() {
                if g.is_finite() && g >= 0.0 {
                    style.flex_grow = g;
                }
            }
            if let Ok(s) = b.parse::<f32>() {
                if s.is_finite() && s >= 0.0 {
                    style.flex_shrink = s;
                }
            }
            style.flex_basis = parse_flex_basis(c, elem_fs);
        }
        _ => {}
    }
}

fn parse_background_color(val: &str) -> Option<Color> {
    if let Some(c) = parse_color(val) {
        return Some(c);
    }
    // Shorthand like `background: #f0f0f0 no-repeat center`
    for token in val.split_ascii_whitespace() {
        if token.eq_ignore_ascii_case("transparent") || token.eq_ignore_ascii_case("none") {
            continue;
        }
        if let Some(c) = parse_color(token) {
            return Some(c);
        }
    }
    None
}

fn parse_font_size(val: &str, parent_font_size: f32) -> Option<f32> {
    let lower = val.trim().to_ascii_lowercase();
    match lower.as_str() {
        "xx-small" => Some(9.0),
        "x-small" => Some(10.0),
        "small" => Some(13.0),
        "medium" => Some(16.0),
        "large" => Some(18.0),
        "x-large" => Some(24.0),
        "xx-large" => Some(32.0),
        "smaller" => Some((parent_font_size * 0.83).max(8.0)),
        "larger" => Some(parent_font_size * 1.2),
        _ => parse_length(&lower, parent_font_size, 16.0, parent_font_size),
    }
}

fn eval_simple_calc(expr: &str, em_base: f32, rem_base: f32, pct_base: f32, depth: usize) -> Option<f32> {
    if depth > 8 {
        return None;
    }
    let bytes = expr.trim().as_bytes();
    let mut pos = 0usize;

    fn skip_ws(b: &[u8], p: &mut usize) {
        while *p < b.len() && b[*p].is_ascii_whitespace() {
            *p += 1;
        }
    }

    fn parse_expr(b: &[u8], p: &mut usize, em: f32, rem: f32, pct: f32, d: usize) -> Option<f32> {
        let mut lhs = parse_term(b, p, em, rem, pct, d)?;
        loop {
            skip_ws(b, p);
            if *p >= b.len() {
                break;
            }
            let op = b[*p];
            if op != b'+' && op != b'-' {
                break;
            }
            // CSS calc requires whitespace around '+' and '-' to avoid eating negative numbers.
            if *p == 0 || !b[*p - 1].is_ascii_whitespace() {
                break;
            }
            if *p + 1 >= b.len() || !b[*p + 1].is_ascii_whitespace() {
                break;
            }
            *p += 1;
            let rhs = parse_term(b, p, em, rem, pct, d)?;
            lhs = if op == b'+' { lhs + rhs } else { lhs - rhs };
        }
        Some(lhs)
    }

    fn parse_term(b: &[u8], p: &mut usize, em: f32, rem: f32, pct: f32, d: usize) -> Option<f32> {
        let mut lhs = parse_factor(b, p, em, rem, pct, d)?;
        loop {
            skip_ws(b, p);
            if *p >= b.len() {
                break;
            }
            let op = b[*p];
            if op != b'*' && op != b'/' {
                break;
            }
            *p += 1;
            let rhs = parse_factor(b, p, em, rem, pct, d)?;
            if op == b'*' {
                lhs *= rhs;
            } else {
                if rhs.abs() < f32::EPSILON {
                    return None;
                }
                lhs /= rhs;
            }
        }
        Some(lhs)
    }

    fn parse_factor(b: &[u8], p: &mut usize, em: f32, rem: f32, pct: f32, d: usize) -> Option<f32> {
        if d > 8 {
            return None;
        }
        skip_ws(b, p);
        if *p >= b.len() {
            return None;
        }
        if b[*p] == b'(' {
            *p += 1;
            let v = parse_expr(b, p, em, rem, pct, d + 1)?;
            skip_ws(b, p);
            if *p >= b.len() || b[*p] != b')' {
                return None;
            }
            *p += 1;
            return Some(v);
        }
        if b[*p..].starts_with(b"calc(") {
            *p += 5;
            let v = parse_expr(b, p, em, rem, pct, d + 1)?;
            skip_ws(b, p);
            if *p >= b.len() || b[*p] != b')' {
                return None;
            }
            *p += 1;
            return Some(v);
        }
        let start = *p;
        if b[*p] == b'+' || b[*p] == b'-' {
            *p += 1;
        }
        while *p < b.len()
            && !b[*p].is_ascii_whitespace()
            && !matches!(b[*p], b'+' | b'-' | b'*' | b'/' | b'(' | b')')
        {
            *p += 1;
        }
        let tok = std::str::from_utf8(&b[start..*p]).ok()?;
        if tok.is_empty() {
            return None;
        }
        parse_length_atom(tok, em, rem, pct)
    }

    let val = parse_expr(bytes, &mut pos, em_base, rem_base, pct_base, depth)?;
    skip_ws(bytes, &mut pos);
    if pos == bytes.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

fn parse_length_atom(val: &str, em_base: f32, rem_base: f32, pct_base: f32) -> Option<f32> {
    let s = val.trim().to_ascii_lowercase();
    if s == "0" {
        return Some(0.0);
    }
    if let Some(num) = s.strip_suffix("px") {
        return num.trim().parse::<f32>().ok();
    }
    if let Some(num) = s.strip_suffix("rem") {
        return num.trim().parse::<f32>().ok().map(|n| n * rem_base);
    }
    if let Some(num) = s.strip_suffix("em") {
        return num.trim().parse::<f32>().ok().map(|n| n * em_base);
    }
    if let Some(num) = s.strip_suffix("pt") {
        return num.trim().parse::<f32>().ok().map(|n| n * (4.0 / 3.0));
    }
    if let Some(num) = s.strip_suffix("vw") {
        return num.trim().parse::<f32>().ok().map(|n| n * 1024.0 / 100.0);
    }
    if let Some(num) = s
        .strip_suffix("dvh")
        .or_else(|| s.strip_suffix("svh"))
        .or_else(|| s.strip_suffix("lvh"))
        .or_else(|| s.strip_suffix("vh"))
    {
        return num.trim().parse::<f32>().ok().map(|n| n * 768.0 / 100.0);
    }
    if let Some(num) = s.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(|n| n * pct_base / 100.0);
    }
    s.parse::<f32>().ok()
}

/// Returns `true` for `calc(...)` expressions with no CSS length units
/// (e.g. Tailwind v4 `line-height: calc(1.5 / 1)`), so callers treat the result
/// as a unitless multiplier instead of raw pixels.
fn is_unitless_calc(val: &str) -> bool {
    let s = val.trim().to_ascii_lowercase();
    let Some(inner) = s.strip_prefix("calc(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    !inner.bytes().any(|b| b.is_ascii_alphabetic() || b == b'%')
}

fn parse_length(val: &str, em_base: f32, rem_base: f32, pct_base: f32) -> Option<f32> {
    let s = val.trim().to_ascii_lowercase();
    if let Some(inner) = s.strip_prefix("calc(").and_then(|r| r.strip_suffix(')')) {
        return eval_simple_calc(inner, em_base, rem_base, pct_base, 0);
    }
    parse_length_atom(&s, em_base, rem_base, pct_base)
}

/// Parses CSS colors: named colors, `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`.
pub fn parse_color(input: &str) -> Option<Color> {
    let s = input.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    if let Some(inner) = s.strip_prefix("rgba(").and_then(|r| r.strip_suffix(')')) {
        return parse_rgb_func(inner);
    }
    if let Some(inner) = s.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        return parse_rgb_func(inner);
    }
    parse_named_color(&s)
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let b = hex.as_bytes();
    match b.len() {
        3 => {
            let r = hex_digit(b[0])?;
            let g = hex_digit(b[1])?;
            let bl = hex_digit(b[2])?;
            Some(Color::rgb(r * 17, g * 17, bl * 17))
        }
        4 => {
            let r = hex_digit(b[0])?;
            let g = hex_digit(b[1])?;
            let bl = hex_digit(b[2])?;
            let a = hex_digit(b[3])?;
            Some(Color::rgba(r * 17, g * 17, bl * 17, a * 17))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let bl = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::rgb(r, g, bl))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let bl = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color::rgba(r, g, bl, a))
        }
        _ => None,
    }
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_rgb_func(inner: &str) -> Option<Color> {
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let parse_chan = |s: &str| -> Option<u8> {
        if let Some(pct) = s.strip_suffix('%') {
            let v = pct.parse::<f32>().ok()?;
            Some((v.clamp(0.0, 100.0) * 2.55).round() as u8)
        } else {
            let v = s.parse::<f32>().ok()?;
            Some(v.clamp(0.0, 255.0).round() as u8)
        }
    };
    let r = parse_chan(parts[0])?;
    let g = parse_chan(parts[1])?;
    let b = parse_chan(parts[2])?;
    let a = if parts.len() >= 4 {
        let s = parts[3];
        if let Some(pct) = s.strip_suffix('%') {
            let v = pct.parse::<f32>().ok()?;
            (v.clamp(0.0, 100.0) * 2.55).round() as u8
        } else {
            let v = s.parse::<f32>().ok()?;
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        }
    } else {
        255
    };
    Some(Color::rgba(r, g, b, a))
}

fn parse_named_color(name: &str) -> Option<Color> {
    let c = match name {
        "transparent" => Color::TRANSPARENT,
        "black" => Color::rgb(0, 0, 0),
        "white" => Color::rgb(255, 255, 255),
        "red" => Color::rgb(255, 0, 0),
        "green" => Color::rgb(0, 128, 0),
        "lime" => Color::rgb(0, 255, 0),
        "blue" => Color::rgb(0, 0, 255),
        "yellow" => Color::rgb(255, 255, 0),
        "cyan" | "aqua" => Color::rgb(0, 255, 255),
        "magenta" | "fuchsia" => Color::rgb(255, 0, 255),
        "silver" => Color::rgb(192, 192, 192),
        "gray" | "grey" => Color::rgb(128, 128, 128),
        "darkgray" | "darkgrey" => Color::rgb(169, 169, 169),
        "lightgray" | "lightgrey" => Color::rgb(211, 211, 211),
        "dimgray" | "dimgrey" => Color::rgb(105, 105, 105),
        "maroon" => Color::rgb(128, 0, 0),
        "olive" => Color::rgb(128, 128, 0),
        "purple" => Color::rgb(128, 0, 128),
        "teal" => Color::rgb(0, 128, 128),
        "navy" => Color::rgb(0, 0, 128),
        "orange" => Color::rgb(255, 165, 0),
        "orangered" => Color::rgb(255, 69, 0),
        "gold" => Color::rgb(255, 215, 0),
        "pink" => Color::rgb(255, 192, 203),
        "hotpink" => Color::rgb(255, 105, 180),
        "deeppink" => Color::rgb(255, 20, 147),
        "brown" => Color::rgb(165, 42, 42),
        "crimson" => Color::rgb(220, 20, 60),
        "coral" => Color::rgb(255, 127, 80),
        "salmon" => Color::rgb(250, 128, 114),
        "tomato" => Color::rgb(255, 99, 71),
        "indigo" => Color::rgb(75, 0, 130),
        "violet" => Color::rgb(238, 130, 238),
        "lavender" => Color::rgb(230, 230, 250),
        "plum" => Color::rgb(221, 160, 221),
        "darkblue" => Color::rgb(0, 0, 139),
        "lightblue" => Color::rgb(173, 216, 230),
        "skyblue" => Color::rgb(135, 206, 235),
        "steelblue" => Color::rgb(70, 130, 180),
        "royalblue" => Color::rgb(65, 105, 225),
        "dodgerblue" => Color::rgb(30, 144, 255),
        "darkgreen" => Color::rgb(0, 100, 0),
        "lightgreen" => Color::rgb(144, 238, 144),
        "forestgreen" => Color::rgb(34, 139, 34),
        "seagreen" => Color::rgb(46, 139, 87),
        "darkred" => Color::rgb(139, 0, 0),
        "firebrick" => Color::rgb(178, 34, 34),
        "beige" => Color::rgb(245, 245, 220),
        "ivory" => Color::rgb(255, 255, 240),
        "linen" => Color::rgb(250, 240, 230),
        "wheat" => Color::rgb(245, 222, 179),
        "tan" => Color::rgb(210, 180, 140),
        "khaki" => Color::rgb(240, 230, 140),
        "chocolate" => Color::rgb(210, 105, 30),
        "sienna" => Color::rgb(160, 82, 45),
        "slategray" | "slategrey" => Color::rgb(112, 128, 144),
        "lightslategray" | "lightslategrey" => Color::rgb(119, 136, 153),
        "darkslategray" | "darkslategrey" => Color::rgb(47, 79, 79),
        "whitesmoke" => Color::rgb(245, 245, 245),
        "ghostwhite" => Color::rgb(248, 248, 255),
        "snow" => Color::rgb(255, 250, 250),
        "aliceblue" => Color::rgb(240, 248, 255),
        "rebeccapurple" => Color::rgb(102, 51, 153),
        _ => return None,
    };
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse_html;

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("red"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(parse_color("#0f8"), Some(Color::rgb(0, 255, 136)));
        assert_eq!(parse_color("#112233"), Some(Color::rgb(17, 34, 51)));
        assert_eq!(parse_color("#11223380"), Some(Color::rgba(17, 34, 51, 128)));
        assert_eq!(parse_color("rgb(10, 20, 30)"), Some(Color::rgb(10, 20, 30)));
        assert_eq!(parse_color("rgba(10, 20, 30, 0.5)"), Some(Color::rgba(10, 20, 30, 128)));
        assert_eq!(parse_color("transparent"), Some(Color::TRANSPARENT));
        assert_eq!(parse_color("notacolor"), None);
    }

    #[test]
    fn cascade_specificity_important_and_inline() {
        let mut doc = parse_html(
            r#"<html><head><style>
                /* comment */
                p { color: blue; font-size: 16px; margin: 10px 20px; }
                .highlight { color: green; padding: 4px 8px 12px; }
                #hero { color: purple; }
                .forced { color: red !important; }
                a:hover { color: orange; }
            </style></head><body>
                <p id="hero" class="highlight" style="color: black">One</p>
                <p class="forced" style="color: black">Two</p>
                <p class="highlight" style="font-size: 1.5em">Three</p>
                <a href="/">Link</a>
                <script>var x = 1;</script>
            </body></html>"#,
        );
        apply_styles(&mut doc, &["p { margin-top: 2px; }"]);

        let hero = doc.query_selector("#hero").unwrap();
        let hs = doc.get(hero).unwrap().computed().unwrap();
        assert_eq!(hs.color, Color::BLACK); // inline beats #id
        assert_eq!(hs.margin_top, 10.0); // <style> overrides external
        assert_eq!(hs.margin_left, 20.0);
        assert_eq!(hs.padding_top, 4.0);
        assert_eq!(hs.padding_left, 8.0);
        assert_eq!(hs.padding_bottom, 12.0);

        let forced = doc.query_selector(".forced").unwrap();
        assert_eq!(doc.get(forced).unwrap().computed().unwrap().color, Color::rgb(255, 0, 0));

        let ps = doc.query_selector_all("p");
        assert_eq!(doc.get(ps[2]).unwrap().computed().unwrap().font_size, 24.0);

        let a = doc.query_selector("a").unwrap();
        let a_s = doc.get(a).unwrap().computed().unwrap();
        assert_eq!(a_s.color, Color::rgb(0, 0, 238)); // :hover did not match
        assert!(a_s.underline);

        let script = doc.query_selector("script").unwrap();
        assert_eq!(doc.get(script).unwrap().computed().unwrap().display, Display::None);
    }

    #[test]
    fn ua_defaults_and_inheritance() {
        let mut doc = parse_html(
            r#"<html><body>
                <div style="color: navy; font-size: 20px; text-align: center;">
                    <span>Child</span>
                </div>
                <h1>Title</h1>
                <ul><li>Item</li></ul>
                <b>Bold</b><em>Italic</em>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let span = doc.query_selector("span").unwrap();
        let ss = doc.get(span).unwrap().computed().unwrap();
        assert_eq!(ss.color, Color::rgb(0, 0, 128));
        assert_eq!(ss.font_size, 20.0);
        assert_eq!(ss.text_align, TextAlign::Center);

        let h1 = doc.query_selector("h1").unwrap();
        let hs = doc.get(h1).unwrap().computed().unwrap();
        assert_eq!(hs.display, Display::Block);
        assert_eq!(hs.font_size, 32.0);
        assert!(hs.bold);

        let li = doc.query_selector("li").unwrap();
        assert_eq!(doc.get(li).unwrap().computed().unwrap().display, Display::ListItem);

        let b = doc.query_selector("b").unwrap();
        assert!(doc.get(b).unwrap().computed().unwrap().bold);
        let em = doc.query_selector("em").unwrap();
        assert!(doc.get(em).unwrap().computed().unwrap().italic);
    }

    #[test]
    fn media_rules_screen_vs_print() {
        let mut doc = parse_html(
            r#"<html><head><style>
                @media screen { .box { display: flex; background: #eee; } }
                @media print { .box { display: none; } }
                @font-face { font-family: "x"; }
            </style></head><body><div class="box">Hi</div></body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let b = doc.query_selector(".box").unwrap();
        let bs = doc.get(b).unwrap().computed().unwrap();
        assert_eq!(bs.display, Display::Flex);
        assert_eq!(bs.background, Some(Color::rgb(238, 238, 238)));

        let mut mobile = parse_html(
            r#"<html><head><style>
                #hnmain { min-width: 796px; }
                @media only screen and (min-width : 300px) and (max-width : 750px) {
                    #hnmain { width: 100%; }
                }
            </style></head><body>
                <table id="hnmain" width="85%"></table>
            </body></html>"#,
        );
        apply_styles(&mut mobile, &[]);
        let hn = mobile.query_selector("#hnmain").unwrap();
        let hs = mobile.get(hn).unwrap().computed().unwrap();
        assert_eq!(hs.width_pct, Some(85.0), "mobile max-width rules must not override desktop table width");
    }

    #[test]
    fn parses_flexbox_and_font_family() {
        let mut doc = parse_html(
            r#"<html><head><style>
                .row { display: flex; flex-direction: row-reverse; flex-wrap: wrap;
                       justify-content: space-between; align-items: center;
                       gap: 8px 12px; font-family: "Courier New", monospace; }
                .item { flex: 2 1 40px; align-self: flex-end; }
                .inline { display: inline-flex; }
            </style></head><body>
                <div class="row"><span class="item">A</span></div>
                <div class="inline">B</div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let row = doc.query_selector(".row").unwrap();
        let rs = doc.get(row).unwrap().computed().unwrap();
        assert_eq!(rs.display, Display::Flex);
        assert_eq!(rs.flex_direction, FlexDirection::RowReverse);
        assert_eq!(rs.flex_wrap, FlexWrap::Wrap);
        assert_eq!(rs.justify_content, JustifyContent::SpaceBetween);
        assert_eq!(rs.align_items, AlignItems::Center);
        assert_eq!(rs.row_gap, 8.0);
        assert_eq!(rs.column_gap, 12.0);
        assert_eq!(rs.font_family, FontFamily::Monospace);

        let item = doc.query_selector(".item").unwrap();
        let is = doc.get(item).unwrap().computed().unwrap();
        assert_eq!(is.flex_grow, 2.0);
        assert_eq!(is.flex_shrink, 1.0);
        assert_eq!(is.flex_basis, FlexBasis::Length(40.0));
        assert_eq!(is.align_self, AlignSelf::FlexEnd);
        assert_eq!(is.font_family, FontFamily::Monospace);

        let inline = doc.query_selector(".inline").unwrap();
        assert_eq!(
            doc.get(inline).unwrap().computed().unwrap().display,
            Display::InlineFlex
        );
    }

    #[test]
    fn parses_css_table_display_and_presentational_attrs() {
        let mut doc = parse_html(
            r##"<html><head><style>
                .grid { display: table; border-collapse: collapse; border-spacing: 4px 6px;
                        table-layout: fixed; }
                .cell { display: table-cell; vertical-align: top; }
                .gone { visibility: hidden; }
                .clip { width: 0; height: 0; overflow: hidden; }
                .side { float: right; }
            </style></head><body>
                <table id="hn" width="85%" cellpadding="0" cellspacing="0" border="0" bgcolor="#f6f6ef">
                  <thead><tr><th align="left">Head</th></tr></thead>
                  <tbody><tr><td valign="top" width="40">Body</td></tr></tbody>
                  <tfoot><tr><td>Foot</td></tr></tfoot>
                  <caption>Cap</caption>
                </table>
                <div class="grid"><div class="cell">X</div></div>
                <div class="gone">HiddenVis</div>
                <div class="clip">Clip</div>
                <div class="side">Side</div>
                <table border="1"><tr><td>B</td></tr></table>
            </body></html>"##,
        );
        apply_styles(&mut doc, &[]);

        let table = doc.query_selector("#hn").unwrap();
        let ts = doc.get(table).unwrap().computed().unwrap();
        assert_eq!(ts.display, Display::Table);
        assert_eq!(ts.width_pct, Some(85.0));
        assert_eq!(ts.border_spacing_h, 0.0);
        assert_eq!(ts.border_spacing_v, 0.0);
        assert_eq!(ts.background, Some(Color::rgb(0xf6, 0xf6, 0xef)));
        assert_eq!(ts.border_width, 0.0);

        assert_eq!(
            doc.get(doc.query_selector("thead").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableHeaderGroup
        );
        assert_eq!(
            doc.get(doc.query_selector("tbody").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableRowGroup
        );
        assert_eq!(
            doc.get(doc.query_selector("tfoot").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableFooterGroup
        );
        assert_eq!(
            doc.get(doc.query_selector("tr").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableRow
        );
        let th = doc.query_selector("th").unwrap();
        let ths = doc.get(th).unwrap().computed().unwrap();
        assert_eq!(ths.display, Display::TableCell);
        assert!(ths.bold);
        assert_eq!(ths.text_align, TextAlign::Left);
        let td = doc.query_selector("td").unwrap();
        let tds = doc.get(td).unwrap().computed().unwrap();
        assert_eq!(tds.display, Display::TableCell);
        assert_eq!(tds.vertical_align, VerticalAlign::Top);
        assert_eq!(tds.width, Some(40.0));
        assert_eq!(
            doc.get(doc.query_selector("caption").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableCaption
        );

        let grid = doc.query_selector(".grid").unwrap();
        let gs = doc.get(grid).unwrap().computed().unwrap();
        assert_eq!(gs.display, Display::Table);
        assert!(gs.border_collapse);
        assert_eq!(gs.border_spacing_h, 4.0);
        assert_eq!(gs.border_spacing_v, 6.0);
        assert!(gs.table_layout_fixed);
        assert_eq!(
            doc.get(doc.query_selector(".cell").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::TableCell
        );
        assert!(
            doc.get(doc.query_selector(".gone").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .visibility_hidden
        );
        let clip = doc.get(doc.query_selector(".clip").unwrap()).unwrap().computed().unwrap();
        assert_eq!(clip.width, Some(0.0));
        assert_eq!(clip.height, Some(0.0));
        assert!(clip.overflow_hidden);
        assert_eq!(
            doc.get(doc.query_selector(".side").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .float,
            Float::Right
        );
        let bordered = doc.query_selector_all("table")[1];
        assert_eq!(
            doc.get(bordered).unwrap().computed().unwrap().border_width,
            1.0
        );
    }

    #[test]
    fn parse_fr_repeat_and_minmax_tracks() {
        let pieces = parse_track_list("80px 1fr 20% auto");
        assert_eq!(pieces.len(), 4);
        let pieces = parse_track_list("repeat(3, 1fr)");
        match &pieces[0] {
            TrackPiece::Repeat {
                kind: TrackRepeat::Count(3),
                tracks,
            } => assert_eq!(tracks, &vec![TrackSize::Fr(1.0)]),
            other => panic!("unexpected {other:?}"),
        }
        let pieces = parse_track_list("repeat(auto-fill, minmax(120px, 1fr))");
        match &pieces[0] {
            TrackPiece::Repeat {
                kind: TrackRepeat::AutoFill,
                tracks,
            } => match &tracks[0] {
                TrackSize::MinMax { min, max } => {
                    assert_eq!(**min, TrackSize::Px(120.0));
                    assert_eq!(**max, TrackSize::Fr(1.0));
                }
                other => panic!("unexpected {other:?}"),
            },
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parse_grid_column_span_and_lines() {
        let span = parse_grid_column("span 2");
        assert_eq!(span.span, Some(2));
        let lines = parse_grid_column("1 / 3");
        assert_eq!(lines.start, Some(1));
        assert_eq!(lines.end, Some(3));
    }

    #[test]
    fn external_stylesheet_grid_order_position_and_visual_props() {
        let mut doc = parse_html(
            r#"<html><head></head><body>
                <div id="grid" class="layout">
                  <div id="late" class="item">Late</div>
                  <div id="early" class="item">Early</div>
                </div>
                <div id="abs" class="overlay">Abs</div>
                <div id="box" class="card">Card</div>
            </body></html>"#,
        );
        apply_styles_for_viewport(
            &mut doc,
            &[r#"
                .layout { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; }
                .item { order: 2; }
                #early { order: 1; }
                .overlay { position: absolute; top: 8px; left: 16px; z-index: 4; }
                .card { box-sizing: border-box; border-radius: 8px; opacity: 0.4; }
            "#],
            1280.0,
        );

        let grid = doc.get(doc.query_selector("#grid").unwrap()).unwrap().computed().unwrap();
        assert_eq!(grid.display, Display::Grid);
        assert_eq!(grid.grid_template_columns.len(), 2);
        assert_eq!(grid.row_gap, 12.0);
        assert_eq!(grid.column_gap, 12.0);

        let early = doc.get(doc.query_selector("#early").unwrap()).unwrap().computed().unwrap();
        let late = doc.get(doc.query_selector("#late").unwrap()).unwrap().computed().unwrap();
        assert_eq!(early.order, 1);
        assert_eq!(late.order, 2);

        let abs = doc.get(doc.query_selector("#abs").unwrap()).unwrap().computed().unwrap();
        assert_eq!(abs.position, Position::Absolute);
        assert_eq!(abs.top, Some(CssLen::Px(8.0)));
        assert_eq!(abs.left, Some(CssLen::Px(16.0)));
        assert_eq!(abs.z_index, Some(4));

        let card = doc.get(doc.query_selector("#box").unwrap()).unwrap().computed().unwrap();
        assert_eq!(card.box_sizing, BoxSizing::BorderBox);
        assert_eq!(card.border_radius, CssLen::Px(8.0));
        assert!((card.opacity - 0.4).abs() < 0.001);
    }

    #[test]
    fn media_min_width_and_important_apply_from_external_css() {
        let mut desktop = parse_html(
            r#"<html><body>
                <div id="cols" class="row">
                  <div id="side" class="order-md-2">Side</div>
                  <div id="main" class="order-md-1">Main</div>
                </div>
                <div id="fixed" class="pin">Pin</div>
            </body></html>"#,
        );
        let css = r#"
            .row { display: flex; }
            .order-md-1 { order: 0; }
            .order-md-2 { order: 0; }
            .pin { position: static; z-index: 1; }
            @media (min-width: 768px) {
              .row { display: grid; grid-template-columns: 2fr 1fr; gap: 16px; }
              .order-md-1 { order: 1; }
              .order-md-2 { order: 2; }
              .pin { position: fixed !important; z-index: 9; top: 0; }
            }
            .pin { position: relative; }
        "#;
        apply_styles_for_viewport(&mut desktop, &[css], 1280.0);
        let row = desktop.get(desktop.query_selector("#cols").unwrap()).unwrap().computed().unwrap();
        assert_eq!(row.display, Display::Grid);
        assert_eq!(row.column_gap, 16.0);
        assert_eq!(
            desktop.get(desktop.query_selector("#main").unwrap()).unwrap().computed().unwrap().order,
            1
        );
        assert_eq!(
            desktop.get(desktop.query_selector("#side").unwrap()).unwrap().computed().unwrap().order,
            2
        );
        let pin = desktop.get(desktop.query_selector("#fixed").unwrap()).unwrap().computed().unwrap();
        assert_eq!(pin.position, Position::Fixed);
        assert_eq!(pin.z_index, Some(9));

        let mut mobile = parse_html(
            r#"<html><body>
                <div id="cols" class="row"></div>
                <div id="main" class="order-md-1"></div>
            </body></html>"#,
        );
        apply_styles_for_viewport(&mut mobile, &[css], 500.0);
        let row = mobile.get(mobile.query_selector("#cols").unwrap()).unwrap().computed().unwrap();
        assert_eq!(row.display, Display::Flex);
        assert_eq!(
            mobile.get(mobile.query_selector("#main").unwrap()).unwrap().computed().unwrap().order,
            0
        );
    }

    #[test]
    fn stylesheet_specificity_beats_source_order_for_grid_and_order() {
        let mut doc = parse_html(
            r#"<html><head><style>
                .cell { order: 5; }
                #hero { order: 1; display: grid; grid-template-columns: 40px 80px; }
            </style></head><body>
                <div id="hero" class="cell">Hero</div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &["#hero { order: 3; }"]);
        let hero = doc.get(doc.query_selector("#hero").unwrap()).unwrap().computed().unwrap();
        assert_eq!(hero.order, 1, "<style> #id should beat earlier external #id");
        assert_eq!(hero.display, Display::Grid);
        assert_eq!(hero.grid_template_columns.len(), 2);
    }

    #[test]
    fn custom_properties_inherit_and_resolve_var_fallbacks() {
        let mut doc = parse_html(
            r#"<html><head><style>
                :root { --bg: #f9f9f9; --fg: #3d3d3d; --accent: #08d6d6; }
                body { background: var(--bg); color: var(--fg); }
                .card { background-color: var(--missing, #ffffff); border-bottom: 1px solid var(--line, #ebebeb); }
                .badge { background: var(--accent); color: var(--none, white); padding: 2px 5px; border-radius: 2px; display: inline-block; }
                [data-theme="dark"] { --bg: #1f1f1f; --fg: #c2c2c2; }
            </style></head>
            <body>
              <div class="card"><span class="badge">720p</span></div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let body = doc.body().unwrap();
        let body_s = doc.get(body).unwrap().computed().unwrap();
        assert_eq!(body_s.background, Some(Color::rgb(249, 249, 249)));
        assert_eq!(body_s.color, Color::rgb(61, 61, 61));
        let card = doc.get(doc.query_selector(".card").unwrap()).unwrap().computed().unwrap();
        assert_eq!(card.background, Some(Color::WHITE));
        assert_eq!(card.border_bottom_width, 1.0);
        assert_eq!(card.border_color, Color::rgb(235, 235, 235));
        let badge = doc.get(doc.query_selector(".badge").unwrap()).unwrap().computed().unwrap();
        assert_eq!(badge.background, Some(Color::rgb(8, 214, 214)));
        assert_eq!(badge.display, Display::InlineBlock);

        doc.document_element().and_then(|html| {
            doc.set_attr(html, "data-theme", "dark");
            Some(())
        });
        apply_styles(&mut doc, &[]);
        let body_s = doc.get(doc.body().unwrap()).unwrap().computed().unwrap();
        assert_eq!(body_s.background, Some(Color::rgb(31, 31, 31)));
        assert_eq!(body_s.color, Color::rgb(194, 194, 194));
    }

    #[test]
    fn selectors_not_is_where_nth_and_root_match() {
        let mut doc = parse_html(
            r#"<html><head><style>
                :root { --ok: 1; }
                svg:not(:root) { display: none; }
                .item:nth-child(odd) { color: red; }
                .row > :is(span, em) { font-weight: 700; }
                :where(.muted) { color: #888; }
                a:visited { text-decoration: none; }
                li:last-child { color: blue; }
            </style></head>
            <body>
              <svg id="icon"></svg>
              <section>
                <div class="item" id="a">A</div>
                <div class="item" id="b">B</div>
              </section>
              <p class="row"><span id="s">S</span></p>
              <p class="muted" id="m">M</p>
              <a id="lnk" href="/x">Link</a>
              <ul><li>one</li><li id="last">two</li></ul>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        assert_eq!(
            doc.get(doc.query_selector("#icon").unwrap()).unwrap().computed().unwrap().display,
            Display::None
        );
        assert_eq!(
            doc.get(doc.query_selector("#a").unwrap()).unwrap().computed().unwrap().color,
            Color::rgb(255, 0, 0)
        );
        assert_ne!(
            doc.get(doc.query_selector("#b").unwrap()).unwrap().computed().unwrap().color,
            Color::rgb(255, 0, 0)
        );
        assert!(doc.get(doc.query_selector("#s").unwrap()).unwrap().computed().unwrap().bold);
        assert_eq!(
            doc.get(doc.query_selector("#m").unwrap()).unwrap().computed().unwrap().color,
            Color::rgb(136, 136, 136)
        );
        assert!(!doc.get(doc.query_selector("#lnk").unwrap()).unwrap().computed().unwrap().underline);
        assert_eq!(
            doc.get(doc.query_selector("#last").unwrap()).unwrap().computed().unwrap().color,
            Color::rgb(0, 0, 255)
        );
        // :root custom properties must apply on the document element, not every node.
        let html = doc.document_element().unwrap();
        assert_eq!(
            doc.get(html).unwrap().computed().unwrap().custom_properties.get("--ok").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn text_transform_and_margin_auto_and_max_width_cascade() {
        let mut doc = parse_html(
            r#"<html><head><style>
                h1 { text-transform: uppercase; letter-spacing: 2px; line-height: 1.3; }
                .wrap { max-width: 960px; margin-left: auto; margin-right: auto; }
            </style></head>
            <body><h1 id="t">SubsPlease</h1><div class="wrap" id="w">x</div></body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let h = doc.get(doc.query_selector("#t").unwrap()).unwrap().computed().unwrap();
        assert_eq!(h.text_transform, TextTransform::Uppercase);
        assert_eq!(h.letter_spacing, 2.0);
        assert!(h.line_height.unwrap() > 20.0);
        let w = doc.get(doc.query_selector("#w").unwrap()).unwrap().computed().unwrap();
        assert_eq!(w.max_width, Some(960.0));
        assert!(w.margin_left_auto && w.margin_right_auto);
    }

    #[test]
    fn custom_properties_share_arc_copy_on_write() {
        let mut doc = parse_html(
            r#"<html><head><style>
                :root { --accent: #ff0000; --gap: 8px; }
                .override { --accent: #00ff00; }
                .same { --gap: 8px; }
            </style></head>
            <body>
              <div id="plain"><span id="child">text</span></div>
              <div id="same" class="same">same</div>
              <div id="ovr" class="override"><span id="ovr_child">x</span></div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let plain = doc.get(doc.query_selector("#plain").unwrap()).unwrap().computed().unwrap();
        let child = doc.get(doc.query_selector("#child").unwrap()).unwrap().computed().unwrap();
        let same = doc.get(doc.query_selector("#same").unwrap()).unwrap().computed().unwrap();
        let ovr = doc.get(doc.query_selector("#ovr").unwrap()).unwrap().computed().unwrap();
        let ovr_child = doc
            .get(doc.query_selector("#ovr_child").unwrap())
            .unwrap()
            .computed()
            .unwrap();

        assert!(
            Arc::ptr_eq(&plain.custom_properties, &child.custom_properties),
            "elements without custom property overrides must share the parent Arc"
        );
        assert!(
            Arc::ptr_eq(&plain.custom_properties, &same.custom_properties),
            "re-declaring an identical custom property value must not clone the map"
        );
        assert!(
            !Arc::ptr_eq(&plain.custom_properties, &ovr.custom_properties),
            "overriding a custom property must fork copy-on-write"
        );
        assert!(
            Arc::ptr_eq(&ovr.custom_properties, &ovr_child.custom_properties),
            "descendants of an overridden element must share the forked Arc"
        );
        assert_eq!(plain.custom_properties.get("--accent").map(String::as_str), Some("#ff0000"));
        assert_eq!(ovr.custom_properties.get("--accent").map(String::as_str), Some("#00ff00"));
    }

    #[test]
    fn display_none_subtrees_skip_descendant_cascade() {
        let mut doc = parse_html(
            r#"<html><head><style>
                .hide { display: none; }
                .hit { color: rgb(1, 2, 3); }
            </style></head>
            <body>
              <div class="hide" id="hidden_box"><span class="hit" id="inside_hidden">x</span></div>
              <div id="visible_box"><span class="hit" id="inside_visible">y</span></div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        assert_eq!(
            doc.get(doc.query_selector("#hidden_box").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .display,
            Display::None
        );
        assert_ne!(
            doc.get(doc.query_selector("#inside_hidden").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .color,
            Color::rgb(1, 2, 3),
            "children inside display:none must skip cascade work"
        );
        assert_eq!(
            doc.get(doc.query_selector("#inside_visible").unwrap())
                .unwrap()
                .computed()
                .unwrap()
                .color,
            Color::rgb(1, 2, 3)
        );
    }

    #[test]
    fn tailwind_v4_layer_and_calc_spacing_width() {
        let mut doc = crate::parse_html(
            r#"<html><head><style>
              @layer properties { .w-20 { width: 999px; } }
              @layer theme { :root { --spacing: 0.25rem; } }
              @layer utilities {
                .w-20 { width: calc(var(--spacing) * 20); }
                .w-full { width: 100%; }
              }
            </style></head><body>
              <div id="box" class="w-20"><img id="logo" class="w-full" src="/x.png"></div>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let box_style = doc.get(doc.query_selector("#box").unwrap()).unwrap().computed().unwrap();
        let logo_style = doc.get(doc.query_selector("#logo").unwrap()).unwrap().computed().unwrap();
        assert_eq!(box_style.width, Some(80.0));
        assert_eq!(logo_style.width_pct, Some(100.0));
    }

    #[test]
    fn unitless_calc_line_height_scales_by_font_size() {
        let mut doc = crate::parse_html(
            r#"<html><head><style>
              .tw-xl { font-size: 20px; line-height: calc(1.75 / 1.25); }
              .tw-base { font-size: 16px; line-height: calc(1.5 / 1); }
              .px-calc { font-size: 16px; line-height: calc(20px + 4px); }
            </style></head><body>
              <h2 id="a" class="tw-xl">WELCOME</h2>
              <p id="b" class="tw-base">Body</p>
              <p id="c" class="px-calc">Fixed</p>
            </body></html>"#,
        );
        apply_styles(&mut doc, &[]);
        let a = doc.get(doc.query_selector("#a").unwrap()).unwrap().computed().unwrap().line_height.unwrap();
        let b = doc.get(doc.query_selector("#b").unwrap()).unwrap().computed().unwrap().line_height.unwrap();
        let c = doc.get(doc.query_selector("#c").unwrap()).unwrap().computed().unwrap().line_height.unwrap();
        assert!((a - 28.0).abs() < 0.01, "expected 28px, got {a}");
        assert!((b - 24.0).abs() < 0.01, "expected 24px, got {b}");
        assert!((c - 24.0).abs() < 0.01, "expected 24px, got {c}");
    }
}
