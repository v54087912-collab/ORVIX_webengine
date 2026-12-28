//! CSS table formatting: grid construction, two-pass column widths, and row layout.

use bareweb_dom::{ComputedStyle, Display, NodeId, NodeKind, TextAlign, VerticalAlign};

use crate::font::GLYPH_WIDTH;
use crate::layout::{
    derive_text_style, is_skipped_element, px_i32, resolve_used_height, resolve_used_width,
    Layouter, RenderCommand, TextStyle,
};

const DEFAULT_TABLE_BORDER: bareweb_dom::Color = bareweb_dom::Color {
    r: 120,
    g: 124,
    b: 132,
    a: 255,
};

#[derive(Clone, Copy)]
enum RowGroup {
    Header,
    Body,
    Footer,
}

struct TableRow {
    node_id: Option<NodeId>,
    cells: Vec<NodeId>,
    group: RowGroup,
    specified_h: Option<i32>,
}

struct PlacedCell {
    node_id: NodeId,
    row: usize,
    col: usize,
    colspan: usize,
    rowspan: usize,
}

struct CellMeasure {
    min_w: i32,
    max_w: i32,
    specified: Option<i32>,
}

impl<'a> Layouter<'a> {
    pub(crate) fn layout_table(
        &mut self,
        node_id: NodeId,
        computed: &ComputedStyle,
        content_x: i32,
        content_w: i32,
        inner_y: &mut i32,
        style: &TextStyle,
    ) {
        let (captions, mut rows) = self.collect_table(node_id);
        let spacing_h = if computed.border_collapse {
            0
        } else {
            px_i32(computed.border_spacing_h)
        };
        let spacing_v = if computed.border_collapse {
            0
        } else {
            px_i32(computed.border_spacing_v)
        };

        for caption in &captions {
            let cap_style = self
                .doc
                .get(*caption)
                .and_then(|n| n.computed())
                .cloned()
                .unwrap_or_default();
            let tag = self.doc.tag(*caption).unwrap_or("caption");
            let cap_text = derive_text_style(tag, &cap_style, style, *caption);
            self.layout_block(
                *caption,
                tag,
                &cap_style,
                content_x,
                content_w,
                inner_y,
                &cap_text,
            );
        }

        if rows.is_empty() {
            return;
        }

        // Header rows first, then body, then footer (CSS table painting order).
        rows.sort_by_key(|r| match r.group {
            RowGroup::Header => 0,
            RowGroup::Body => 1,
            RowGroup::Footer => 2,
        });

        let placed = place_cells(self.doc, &rows);
        let ncols = placed
            .iter()
            .map(|c| c.col + c.colspan)
            .max()
            .unwrap_or(1)
            .max(1);

        let specified_w = resolve_used_width(computed, content_w).or_else(|| {
            if let Some(pct) = computed.min_width_pct {
                Some(((content_w.max(0) as f32) * pct / 100.0).round() as i32)
            } else {
                computed.min_width.map(|w| w.round() as i32)
            }
        });
        let avail = content_w.max(GLYPH_WIDTH as i32);

        let measures = self.measure_cells(&placed, avail, spacing_h, node_id, style);
        let mut col_min = vec![GLYPH_WIDTH as i32; ncols];
        let mut col_max = vec![GLYPH_WIDTH as i32; ncols];
        distribute_cell_measures(&placed, &measures, &mut col_min, &mut col_max);

        if computed.table_layout_fixed {
            apply_fixed_layout(&placed, &measures, &mut col_min, &mut col_max, ncols);
        }

        let spacing_total = spacing_h * (ncols as i32 + 1);
        let min_table = col_min.iter().sum::<i32>() + spacing_total;
        let max_table = col_max.iter().sum::<i32>() + spacing_total;
        let mut table_w = if let Some(w) = specified_w {
            w.min(avail).max(GLYPH_WIDTH as i32)
        } else {
            max_table.min(avail).max(min_table.min(avail)).max(GLYPH_WIDTH as i32)
        };
        if specified_w.is_none() && !self.shrink_to_fit && computed.display != Display::InlineTable {
            // Auto tables shrink to content but may grow up to the containing block
            // when preferred widths exceed it (long titles wrap inside cells).
            if max_table >= avail {
                table_w = avail;
            }
        }
        let _ = min_table;

        let mut table_x = content_x;
        if self.table_should_center(node_id) {
            table_x += ((content_w - table_w) / 2).max(0);
        }

        let col_w = assign_column_widths(&col_min, &col_max, table_w - spacing_total, computed.table_layout_fixed);

        let border = computed.border_width.round() as i32;
        let cellpadding = self.table_cellpadding(node_id);

        // Lay out each cell at its assigned width to obtain row heights.
        let mut cell_heights = vec![0; placed.len()];
        let mut row_heights = vec![0; rows.len()];
        for (i, cell) in placed.iter().enumerate() {
            let w = span_width(&col_w, cell.col, cell.colspan, spacing_h);
            let h = self.layout_cell_contents(
                cell.node_id,
                node_id,
                0,
                0,
                w,
                cellpadding,
                style,
                true,
            );
            cell_heights[i] = h;
            if cell.rowspan == 1 {
                row_heights[cell.row] = row_heights[cell.row].max(h);
            }
        }
        for (r, row) in rows.iter().enumerate() {
            if let Some(h) = row.specified_h {
                row_heights[r] = row_heights[r].max(h);
            }
            if row_heights[r] == 0 {
                row_heights[r] = 0;
            }
        }
        // Row-spanning cells can enlarge the last spanned row.
        for (i, cell) in placed.iter().enumerate() {
            if cell.rowspan <= 1 {
                continue;
            }
            let span_h: i32 = (cell.row..cell.row + cell.rowspan)
                .map(|r| row_heights.get(r).copied().unwrap_or(0))
                .sum::<i32>()
                + spacing_v * (cell.rowspan as i32 - 1);
            if cell_heights[i] > span_h {
                let last = (cell.row + cell.rowspan - 1).min(row_heights.len() - 1);
                row_heights[last] += cell_heights[i] - span_h;
            }
        }

        let mut row_y = Vec::with_capacity(rows.len());
        let mut y = *inner_y + spacing_v;
        for h in &row_heights {
            row_y.push(y);
            y += *h + spacing_v;
        }
        let table_h = (y - *inner_y).max(0);

        if let Some(bg) = computed.background {
            if bg.a > 0 {
                self.commands.push(RenderCommand::FillRect {
                    x: table_x,
                    y: *inner_y,
                    w: table_w,
                    h: table_h,
                    color: bg,
                });
            }
        }

        for (_i, cell) in placed.iter().enumerate() {
            let x = table_x + spacing_h + col_w[..cell.col].iter().sum::<i32>() + spacing_h * cell.col as i32;
            let w = span_width(&col_w, cell.col, cell.colspan, spacing_h);
            let y0 = row_y[cell.row];
            let mut h = 0;
            for r in cell.row..cell.row + cell.rowspan {
                h += row_heights.get(r).copied().unwrap_or(0);
                if r + 1 < cell.row + cell.rowspan {
                    h += spacing_v;
                }
            }
            let content_h = self.layout_cell_contents(
                cell.node_id,
                node_id,
                x,
                y0,
                w,
                cellpadding,
                style,
                false,
            );
            let valign = self
                .doc
                .get(cell.node_id)
                .and_then(|n| n.computed())
                .map(|c| c.vertical_align)
                .unwrap_or(VerticalAlign::Middle);
            let extra = (h - content_h).max(0);
            let dy = match valign {
                VerticalAlign::Middle => extra / 2,
                VerticalAlign::Bottom => extra,
                VerticalAlign::Top | VerticalAlign::Baseline => 0,
            };
            if dy > 0 {
                // Content was painted at y0; shift it down inside the cell.
                // The last layout_cell_contents call appended commands; shift those.
                // We recorded ranges inside layout_cell_contents via boxes; shift by scanning
                // commands whose origin is inside the cell content box.
                self.shift_cell_content(cell.node_id, x, y0, w, content_h, dy);
            }
            if let Some(bg) = self
                .doc
                .get(cell.node_id)
                .and_then(|n| n.computed())
                .and_then(|c| c.background)
            {
                if bg.a > 0 {
                    // Paint cell background behind content: insert by drawing now would cover text.
                    // Background is painted at the start of layout_cell_contents.
                    let _ = bg;
                }
            }
            let cell_style = self
                .doc
                .get(cell.node_id)
                .and_then(|n| n.computed())
                .cloned()
                .unwrap_or_default();
            if cell_style.border_bottom_width > 0.0
                && cell_style.border_top_width == 0.0
                && cell_style.border_left_width == 0.0
                && cell_style.border_right_width == 0.0
            {
                let bw = cell_style.border_bottom_width.round().max(1.0) as i32;
                self.commands.push(RenderCommand::FillRect {
                    x,
                    y: y0 + h - bw,
                    w,
                    h: bw,
                    color: cell_style.border_color,
                });
            } else if border > 0 || cell_style.border_width > 0.0 {
                self.commands.push(RenderCommand::StrokeRect {
                    x,
                    y: y0,
                    w,
                    h,
                    color: if cell_style.border_width > 0.0 {
                        cell_style.border_color
                    } else {
                        DEFAULT_TABLE_BORDER
                    },
                });
            }
            self.record_box(cell.node_id, x, y0, w, h.max(content_h));
            if let Some(row_id) = rows[cell.row].node_id {
                self.record_box(row_id, table_x, y0, table_w, row_heights[cell.row]);
            }
        }

        if border > 0 {
            self.commands.push(RenderCommand::StrokeRect {
                x: table_x,
                y: *inner_y,
                w: table_w,
                h: table_h,
                color: DEFAULT_TABLE_BORDER,
            });
        }

        self.record_box(node_id, table_x, *inner_y, table_w, table_h);
        *inner_y += table_h;
        self.note_bottom(*inner_y);
    }

    fn table_should_center(&self, table_id: NodeId) -> bool {
        if matches!(self.doc.attr(table_id, "align"), Some(a) if a.eq_ignore_ascii_case("center")) {
            return true;
        }
        self.doc
            .get(table_id)
            .and_then(|n| n.parent)
            .and_then(|p| self.doc.tag(p))
            == Some("center")
    }

    fn table_cellpadding(&self, table_id: NodeId) -> Option<i32> {
        let raw = self.doc.attr(table_id, "cellpadding")?;
        raw.trim().parse::<f32>().ok().map(|n| n.max(0.0).round() as i32)
    }

    fn collect_table(&self, table_id: NodeId) -> (Vec<NodeId>, Vec<TableRow>) {
        let mut captions = Vec::new();
        let mut rows = Vec::new();
        self.collect_table_children(table_id, RowGroup::Body, &mut captions, &mut rows);
        (captions, rows)
    }

    fn collect_table_children(
        &self,
        parent: NodeId,
        group: RowGroup,
        captions: &mut Vec<NodeId>,
        rows: &mut Vec<TableRow>,
    ) {
        let mut anonymous_cells: Vec<NodeId> = Vec::new();
        for &cid in self.doc.children(parent) {
            let Some(node) = self.doc.get(cid) else {
                continue;
            };
            match &node.kind {
                NodeKind::Comment(_)
                | NodeKind::Document
                | NodeKind::ShadowRoot { .. }
                | NodeKind::DocumentFragment => {}
                NodeKind::Text(t) => {
                    if !t.trim().is_empty() {
                        // Anonymous cells are created from leftover elements, not raw text.
                    }
                }
                NodeKind::Element { tag, computed, .. } => {
                    if is_skipped_element(tag, computed) {
                        continue;
                    }
                    match computed.display {
                        Display::TableCaption => captions.push(cid),
                        Display::TableHeaderGroup => {
                            flush_anonymous_row(&mut anonymous_cells, group, rows);
                            self.collect_table_children(cid, RowGroup::Header, captions, rows);
                        }
                        Display::TableFooterGroup => {
                            flush_anonymous_row(&mut anonymous_cells, group, rows);
                            self.collect_table_children(cid, RowGroup::Footer, captions, rows);
                        }
                        Display::TableRowGroup => {
                            flush_anonymous_row(&mut anonymous_cells, group, rows);
                            self.collect_table_children(cid, RowGroup::Body, captions, rows);
                        }
                        Display::TableRow => {
                            flush_anonymous_row(&mut anonymous_cells, group, rows);
                            rows.push(self.collect_row(cid, group));
                        }
                        Display::TableCell => anonymous_cells.push(cid),
                        _ => {
                            if tag == "caption" {
                                captions.push(cid);
                            } else if tag == "tr" {
                                flush_anonymous_row(&mut anonymous_cells, group, rows);
                                rows.push(self.collect_row(cid, group));
                            } else if matches!(tag.as_str(), "td" | "th") {
                                anonymous_cells.push(cid);
                            }
                        }
                    }
                }
            }
        }
        flush_anonymous_row(&mut anonymous_cells, group, rows);
    }

    fn collect_row(&self, row_id: NodeId, group: RowGroup) -> TableRow {
        let mut cells = Vec::new();
        for &cid in self.doc.children(row_id) {
            let Some(node) = self.doc.get(cid) else {
                continue;
            };
            if let NodeKind::Element { tag, computed, .. } = &node.kind {
                if is_skipped_element(tag, computed) {
                    continue;
                }
                if computed.display == Display::TableCell || matches!(tag.as_str(), "td" | "th") {
                    cells.push(cid);
                }
            }
        }
        let specified_h = self
            .doc
            .get(row_id)
            .and_then(|n| n.computed())
            .and_then(|c| resolve_used_height(c, 0).or_else(|| c.height.filter(|h| *h > 0.0).map(|h| h.round() as i32)));
        TableRow {
            node_id: Some(row_id),
            cells,
            group,
            specified_h,
        }
    }

    fn measure_cells(
        &mut self,
        placed: &[PlacedCell],
        avail: i32,
        spacing_h: i32,
        table_id: NodeId,
        style: &TextStyle,
    ) -> Vec<CellMeasure> {
        let cellpadding = self.table_cellpadding(table_id);
        let mut out = Vec::with_capacity(placed.len());
        for cell in placed {
            let specified = self
                .doc
                .get(cell.node_id)
                .and_then(|n| n.computed())
                .and_then(|c| resolve_used_width(c, avail));
            // Measure max-content at a wide constraint so wrapped lines do not
            // collapse every column toward the table's available width.
            let measure_avail = avail.max(2048);
            let max_w = self.layout_cell_contents(
                cell.node_id,
                table_id,
                0,
                0,
                measure_avail,
                cellpadding,
                style,
                true,
            );
            let _ = max_w;
            let measured_max = self.last_cell_used_width.max(GLYPH_WIDTH as i32).min(measure_avail);
            let min_guess = self.min_content_guess(cell.node_id, cellpadding);
            let mut max_w = measured_max;
            let nowrap = self
                .doc
                .get(cell.node_id)
                .and_then(|n| n.computed())
                .map(|c| c.white_space_nowrap)
                .unwrap_or(false);
            let short = self.collect_plain_text(cell.node_id).trim().chars().count() <= 16;
            let mut min_w = if nowrap || short {
                max_w
            } else {
                min_guess.min(max_w).max(GLYPH_WIDTH as i32)
            };
            if let Some(sw) = specified {
                max_w = max_w.max(sw);
                min_w = min_w.max(sw.min(avail));
            }
            // colspan cells contribute after divide.
            let span = cell.colspan.max(1) as i32;
            out.push(CellMeasure {
                min_w: ((min_w - spacing_h * (span - 1)) / span).max(1),
                max_w: ((max_w - spacing_h * (span - 1)) / span).max(1),
                specified: specified.map(|s| (s / span).max(1)),
            });
        }
        out
    }

    fn min_content_guess(&self, cell_id: NodeId, cellpadding: Option<i32>) -> i32 {
        let text = self.collect_plain_text(cell_id);
        let computed = self.doc.get(cell_id).and_then(|n| n.computed());
        let spec = computed
            .map(|c| crate::metrics::FontSpec {
                font_size: c.font_size,
                family: c.font_family,
                bold: c.bold,
                scale: 1,
            })
            .unwrap_or_else(|| crate::metrics::FontSpec::bitmap(1, false));
        let nowrap = computed.map(|c| c.white_space_nowrap).unwrap_or(false);
        let content = if nowrap {
            crate::metrics::text_width(text.trim(), spec)
        } else {
            text.split_whitespace()
                .map(|w| crate::metrics::text_width(w, spec))
                .max()
                .unwrap_or(GLYPH_WIDTH as i32)
        };
        let pad = computed
            .map(|c| px_i32(c.padding_left) + px_i32(c.padding_right))
            .unwrap_or_else(|| cellpadding.unwrap_or(1) * 2);
        (content + pad).max(GLYPH_WIDTH as i32)
    }

    /// Layout a cell. When `measure` is true, paint is discarded and used width is stored.
    fn layout_cell_contents(
        &mut self,
        cell_id: NodeId,
        table_id: NodeId,
        x: i32,
        y: i32,
        w: i32,
        cellpadding: Option<i32>,
        inherited: &TextStyle,
        measure: bool,
    ) -> i32 {
        let computed = self
            .doc
            .get(cell_id)
            .and_then(|n| n.computed())
            .cloned()
            .unwrap_or_default();
        let tag = self.doc.tag(cell_id).unwrap_or("td");
        let mut style = derive_text_style(tag, &computed, inherited, cell_id);
        if measure {
            // Right/center alignment would push glyphs to the measure edge and
            // inflate max-content width. Measure as left-aligned instead.
            style.align = TextAlign::Left;
        }
        let (pt, pr, pb, pl) = cell_padding(&computed, cellpadding, self.doc.attr(cell_id, "style"));
        let inner_x = x + pl;
        let inner_w = (w - pl - pr).max(GLYPH_WIDTH as i32);
        let cmd_start = self.commands.len();
        let hit_start = self.hits.len();
        let box_start = self.boxes.len();
        let saved_h = self.content_height;
        let prev_shrink = self.shrink_to_fit;

        if !measure {
            if let Some(bg) = computed.background {
                if bg.a > 0 {
                    self.commands.push(RenderCommand::FillRect {
                        x,
                        y,
                        w,
                        h: 0,
                        color: bg,
                    });
                }
            }
        }

        let mut inner_y = y + pt;
        self.shrink_to_fit = measure;
        self.layout_children(cell_id, inner_x, inner_w, &mut inner_y, &style);
        self.shrink_to_fit = prev_shrink;
        let content_h = (inner_y + pb - y).max(pt + pb);
        let used_w = (self.used_right_from(cmd_start, hit_start, x, y) - x + pr).max(pl + pr + 1);

        if measure {
            self.last_cell_used_width = used_w;
            self.commands.truncate(cmd_start);
            self.hits.truncate(hit_start);
            self.boxes.truncate(box_start);
            self.content_height = saved_h;
            return content_h;
        }

        // Stretch the cell background to the content height; row layout may grow it later.
        if computed.background.is_some() {
            for cmd in self.commands[cmd_start..].iter_mut() {
                if let RenderCommand::FillRect { h, y: fy, x: fx, w: fw, .. } = cmd {
                    if *fx == x && *fy == y && *fw == w && *h == 0 {
                        *h = content_h;
                        break;
                    }
                }
            }
        }
        let _ = table_id;
        content_h
    }

    fn shift_cell_content(
        &mut self,
        cell_id: NodeId,
        x: i32,
        y: i32,
        w: i32,
        content_h: i32,
        dy: i32,
    ) {
        if dy == 0 {
            return;
        }
        let x1 = x + w;
        let y1 = y + content_h + 2;
        for cmd in &mut self.commands {
            match cmd {
                RenderCommand::FillRect { x: cx, y: cy, w: cw, h: ch, .. }
                | RenderCommand::StrokeRect { x: cx, y: cy, w: cw, h: ch, .. }
                | RenderCommand::FillRoundRect { x: cx, y: cy, w: cw, h: ch, .. }
                | RenderCommand::StrokeRoundRect { x: cx, y: cy, w: cw, h: ch, .. }
                | RenderCommand::BlitImage { x: cx, y: cy, w: cw, h: ch, .. } => {
                    // Skip the cell background (full cell width at the cell origin).
                    if *cx == x && *cy == y && *cw == w {
                        continue;
                    }
                    if *cx >= x && *cx < x1 && *cy >= y && *cy < y1 {
                        *cy += dy;
                    }
                    let _ = ch;
                }
                RenderCommand::DrawLine { x0, y0, x1: lx1, y1: ly1, .. } => {
                    if *x0 >= x && *x0 < x1 && *y0 >= y && *y0 < y1 {
                        *y0 += dy;
                        *ly1 += dy;
                    }
                    let _ = lx1;
                }
                RenderCommand::DrawText { x: cx, y: cy, .. } => {
                    if *cx >= x && *cx < x1 && *cy >= y && *cy < y1 {
                        *cy += dy;
                    }
                }
            }
        }
        for hit in &mut self.hits {
            if hit.node_id == cell_id || (hit.x >= x && hit.x < x1 && hit.y >= y && hit.y < y1) {
                if hit.y >= y && hit.y < y1 && hit.x >= x && hit.x < x1 {
                    hit.y += dy;
                }
            }
        }
        for b in &mut self.boxes {
            if b.node_id != cell_id && b.x >= x && b.x < x1 && b.y >= y && b.y < y1 {
                b.y += dy;
            }
        }
    }
}

// Scratch field stored on Layouter via an extension-like helper. We keep it on the struct.
impl<'a> Layouter<'a> {}

fn flush_anonymous_row(cells: &mut Vec<NodeId>, group: RowGroup, rows: &mut Vec<TableRow>) {
    if cells.is_empty() {
        return;
    }
    rows.push(TableRow {
        node_id: None,
        cells: std::mem::take(cells),
        group,
        specified_h: None,
    });
}

fn span_attr(doc: &bareweb_dom::Document, id: NodeId, name: &str) -> usize {
    doc.attr(id, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 64)
}

fn place_cells(doc: &bareweb_dom::Document, rows: &[TableRow]) -> Vec<PlacedCell> {
    let mut placed = Vec::new();
    let mut occupy: Vec<Vec<bool>> = vec![Vec::new(); rows.len().max(1)];
    let mut ncols = 0usize;

    for (r, row) in rows.iter().enumerate() {
        if occupy.len() <= r {
            occupy.resize(r + 1, Vec::new());
        }
        let mut col = 0usize;
        for &cell_id in &row.cells {
            loop {
                if occupy[r].len() <= col {
                    occupy[r].resize(col + 1, false);
                }
                if !occupy[r][col] {
                    break;
                }
                col += 1;
            }
            let colspan = span_attr(doc, cell_id, "colspan");
            let rowspan = span_attr(doc, cell_id, "rowspan");
            ncols = ncols.max(col + colspan);
            for rr in r..r + rowspan {
                if occupy.len() <= rr {
                    occupy.resize(rr + 1, vec![false; ncols]);
                }
                if occupy[rr].len() < ncols {
                    occupy[rr].resize(ncols, false);
                }
                for cc in col..col + colspan {
                    if occupy[rr].len() <= cc {
                        occupy[rr].resize(cc + 1, false);
                    }
                    occupy[rr][cc] = true;
                }
            }
            placed.push(PlacedCell {
                node_id: cell_id,
                row: r,
                col,
                colspan,
                rowspan,
            });
            col += colspan;
        }
    }
    placed
}

fn distribute_cell_measures(
    placed: &[PlacedCell],
    measures: &[CellMeasure],
    col_min: &mut [i32],
    col_max: &mut [i32],
) {
    for (cell, m) in placed.iter().zip(measures.iter()) {
        if cell.colspan == 1 {
            if let Some(slot) = col_min.get_mut(cell.col) {
                *slot = (*slot).max(m.min_w);
            }
            if let Some(slot) = col_max.get_mut(cell.col) {
                *slot = (*slot).max(m.max_w);
            }
            if let Some(sw) = m.specified {
                if let Some(slot) = col_max.get_mut(cell.col) {
                    *slot = (*slot).max(sw);
                }
                if let Some(slot) = col_min.get_mut(cell.col) {
                    *slot = (*slot).max(sw.min(m.max_w.max(sw)));
                }
            }
        }
    }
    for (cell, m) in placed.iter().zip(measures.iter()) {
        if cell.colspan <= 1 {
            continue;
        }
        let end = (cell.col + cell.colspan).min(col_max.len());
        if cell.col >= end {
            continue;
        }
        let span_max: i32 = col_max[cell.col..end].iter().sum();
        let span_min: i32 = col_min[cell.col..end].iter().sum();
        if m.max_w * cell.colspan as i32 > span_max {
            let extra = m.max_w * cell.colspan as i32 - span_max;
            let n = (end - cell.col) as i32;
            for slot in &mut col_max[cell.col..end] {
                *slot += extra / n;
            }
        }
        if m.min_w * cell.colspan as i32 > span_min {
            let extra = m.min_w * cell.colspan as i32 - span_min;
            let n = (end - cell.col) as i32;
            for slot in &mut col_min[cell.col..end] {
                *slot += extra / n;
            }
        }
    }
    for i in 0..col_max.len() {
        col_max[i] = col_max[i].max(col_min[i]);
    }
}

fn apply_fixed_layout(
    placed: &[PlacedCell],
    measures: &[CellMeasure],
    col_min: &mut [i32],
    col_max: &mut [i32],
    ncols: usize,
) {
    let mut seen = vec![false; ncols];
    for (cell, m) in placed.iter().zip(measures.iter()) {
        if cell.row != 0 {
            continue;
        }
        if cell.colspan == 1 && cell.col < ncols {
            // CSS fixed layout uses specified widths from the first row.
            // Auto columns stay unset so leftover space is divided equally.
            if let Some(sw) = m.specified {
                let w = sw.max(1);
                col_min[cell.col] = w;
                col_max[cell.col] = w;
                seen[cell.col] = true;
            } else {
                col_min[cell.col] = 1;
                col_max[cell.col] = 1;
            }
        }
    }
    let _ = seen;
}

fn assign_column_widths(col_min: &[i32], col_max: &[i32], avail: i32, fixed: bool) -> Vec<i32> {
    let n = col_min.len();
    if n == 0 {
        return Vec::new();
    }
    let avail = avail.max(n as i32);
    let sum_min: i32 = col_min.iter().sum();
    let sum_max: i32 = col_max.iter().sum();
    let mut widths = vec![0; n];

    if fixed {
        let specified: i32 = col_max.iter().sum();
        if specified >= avail {
            // Scale down to fit.
            for i in 0..n {
                widths[i] = ((col_max[i] as i64 * avail as i64) / specified.max(1) as i64) as i32;
                widths[i] = widths[i].max(1);
            }
        } else {
            widths.copy_from_slice(col_max);
            let extra = avail - specified;
            let unset: Vec<usize> = (0..n).filter(|&i| col_max[i] <= 1).collect();
            if unset.is_empty() {
                for i in 0..n {
                    widths[i] += extra / n as i32;
                }
            } else {
                for i in unset {
                    widths[i] += extra / (n as i32).max(1);
                }
            }
        }
        return widths;
    }

    if sum_max <= avail {
        widths.copy_from_slice(col_max);
        let extra = avail - sum_max;
        if extra > 0 && sum_max > 0 {
            for i in 0..n {
                widths[i] += ((extra as i64 * col_max[i] as i64) / sum_max as i64) as i32;
            }
        } else if extra > 0 {
            for i in 0..n {
                widths[i] = avail / n as i32;
            }
        }
    } else if sum_min <= avail {
        let flex = (avail - sum_min).max(0);
        let range: i32 = (sum_max - sum_min).max(1);
        for i in 0..n {
            let grow = col_max[i] - col_min[i];
            widths[i] = col_min[i] + ((flex as i64 * grow as i64) / range as i64) as i32;
        }
    } else {
        // Keep compact columns (dates, times, badges) at min-content and shrink
        // wider columns first so short labels do not wrap or collide.
        let mut remaining = avail;
        let mut pending: Vec<usize> = (0..n).collect();
        pending.sort_by_key(|&i| col_min[i]);
        for (rank, &i) in pending.iter().enumerate() {
            let left = (pending.len() - rank) as i32;
            let share = (remaining / left.max(1)).max(1);
            widths[i] = col_min[i].min(share).max(1);
            remaining = (remaining - widths[i]).max(0);
        }
        if remaining > 0 {
            widths[n - 1] += remaining;
        }
    }

    let used: i32 = widths.iter().sum();
    if used < avail {
        widths[n - 1] += avail - used;
    } else if used > avail {
        let mut overflow = used - avail;
        for w in widths.iter_mut().rev() {
            if overflow <= 0 {
                break;
            }
            let take = (*w - 1).min(overflow);
            *w -= take;
            overflow -= take;
        }
    }
    widths
}

fn span_width(col_w: &[i32], col: usize, colspan: usize, spacing: i32) -> i32 {
    let end = (col + colspan).min(col_w.len());
    if col >= end {
        return GLYPH_WIDTH as i32;
    }
    col_w[col..end].iter().sum::<i32>() + spacing * (end - col - 1) as i32
}

fn cell_padding(
    computed: &ComputedStyle,
    table_cellpadding: Option<i32>,
    style_attr: Option<&str>,
) -> (i32, i32, i32, i32) {
    let css_pad = style_attr
        .map(|s| s.to_ascii_lowercase().contains("padding"))
        .unwrap_or(false);
    if !css_pad {
        if let Some(p) = table_cellpadding {
            return (p, p, p, p);
        }
    }
    (
        px_i32(computed.padding_top),
        px_i32(computed.padding_right),
        px_i32(computed.padding_bottom),
        px_i32(computed.padding_left),
    )
}
