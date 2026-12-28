//! CSS Grid formatting: track sizing (`px`, `%`, `fr`, `auto`, `repeat`, `minmax`)
//! and auto-placement of children into rows and columns.

use bareweb_dom::{ComputedStyle, GridColumn, NodeId, NodeKind, TrackPiece, TrackRepeat, TrackSize};

use crate::layout::{derive_text_style, is_skipped_element, Layouter, TextStyle};

pub(crate) fn layout_grid(
    layouter: &mut Layouter<'_>,
    node_id: NodeId,
    computed: &ComputedStyle,
    content_x: i32,
    content_w: i32,
    inner_y: &mut i32,
    style: &TextStyle,
) {
    let col_gap = computed.column_gap.round().max(0.0) as i32;
    let row_gap = computed.row_gap.round().max(0.0) as i32;

    let children = collect_grid_items(layouter, node_id);
    if children.is_empty() {
        return;
    }

    let mut tracks = expand_tracks(computed, content_w, col_gap, children.len());
    if tracks.is_empty() {
        tracks.push(TrackSize::Auto);
    }
    let col_count = tracks.len().max(1);

    let placed = place_items(layouter, &children, col_count);
    let row_count = placed
        .iter()
        .map(|p| p.row + 1)
        .max()
        .unwrap_or(1)
        .max(1);

    let col_widths = size_columns(&tracks, content_w, col_gap, layouter, &placed, style);
    let mut col_x = vec![0i32; col_count];
    let mut acc = content_x;
    for (i, w) in col_widths.iter().enumerate() {
        col_x[i] = acc;
        acc += *w + col_gap;
    }

    // Measure row heights by laying out each item into its column span.
    let mut row_heights = vec![0i32; row_count];
    let mut measured: Vec<(usize, i32, i32, usize, usize, usize, i32)> = Vec::new();

    for item in &placed {
        let span = item.span.min(col_count.saturating_sub(item.col)).max(1);
        let mut cell_w = 0;
        for c in item.col..item.col + span {
            cell_w += col_widths.get(c).copied().unwrap_or(0);
        }
        cell_w += col_gap * (span.saturating_sub(1) as i32);
        cell_w = cell_w.max(1);

        let cmd_start = layouter.commands.len();
        let hit_start = layouter.hits.len();
        let box_start = layouter.boxes.len();
        let mut y = 0;
        layout_grid_child(layouter, item.node_id, 0, cell_w, &mut y, style);
        let h = y.max(
            layouter
                .boxes
                .iter()
                .rev()
                .find(|b| b.node_id == item.node_id)
                .map(|b| b.height)
                .unwrap_or(0),
        );
        row_heights[item.row] = row_heights[item.row].max(h.max(0));
        measured.push((
            item.row,
            cell_w,
            h,
            cmd_start,
            hit_start,
            box_start,
            item.col as i32,
        ));
        let _ = item;
    }

    let mut row_y = vec![0i32; row_count];
    let mut y = *inner_y;
    for r in 0..row_count {
        row_y[r] = y;
        y += row_heights[r];
        if r + 1 < row_count {
            y += row_gap;
        }
    }

    for (idx, item) in placed.iter().enumerate() {
        let (row, _cell_w, _h, cmd_start, hit_start, box_start, col) = measured[idx];
        let dx = col_x.get(col as usize).copied().unwrap_or(content_x);
        let dy = row_y[row];
        let cmd_end = measured
            .get(idx + 1)
            .map(|m| m.3)
            .unwrap_or(layouter.commands.len());
        let hit_end = measured
            .get(idx + 1)
            .map(|m| m.4)
            .unwrap_or(layouter.hits.len());
        let box_end = measured
            .get(idx + 1)
            .map(|m| m.5)
            .unwrap_or(layouter.boxes.len());
        layouter.translate_range(
            cmd_start, cmd_end, hit_start, hit_end, box_start, box_end, dx, dy,
        );
        let _ = item;
    }

    *inner_y = y;
    layouter.note_bottom(*inner_y);
}

fn collect_grid_items(layouter: &mut Layouter<'_>, parent: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    for child in layouter.doc.composed_children(parent) {
        let Some(node) = layouter.doc.get(child) else {
            continue;
        };
        match &node.kind {
            NodeKind::Comment(_) => {}
            NodeKind::Text(t) => {
                if !t.trim().is_empty() {
                    // Anonymous text is wrapped by generating a synthetic layout via the parent
                    // child list; skip pure whitespace. Non-empty text nodes are uncommon as
                    // direct grid children but still occupy a cell if they have ink.
                    out.push(child);
                }
            }
            NodeKind::Document | NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => {
                out.extend(collect_grid_items(layouter, child));
            }
            NodeKind::Element { tag, computed, .. } => {
                if is_skipped_element(tag, computed) {
                    continue;
                }
                if computed.position.is_out_of_flow() {
                    layouter.defer_out_of_flow(child);
                    continue;
                }
                out.push(child);
            }
        }
    }
    let mut indexed: Vec<(usize, NodeId)> = out.into_iter().enumerate().collect();
    indexed.sort_by_key(|(src, id)| {
        let order = layouter
            .doc
            .get(*id)
            .and_then(|n| n.computed())
            .map(|c| c.order)
            .unwrap_or(0);
        (order, *src)
    });
    indexed.into_iter().map(|(_, id)| id).collect()
}

struct Placed {
    node_id: NodeId,
    row: usize,
    col: usize,
    span: usize,
}

fn place_items(layouter: &Layouter<'_>, children: &[NodeId], col_count: usize) -> Vec<Placed> {
    let mut occupied: Vec<Vec<bool>> = vec![vec![false; col_count]; 1];
    let mut placed = Vec::new();
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;

    for &child in children {
        let grid_column = layouter
            .doc
            .get(child)
            .and_then(|n| n.computed())
            .map(|c| c.grid_column.clone())
            .unwrap_or_else(GridColumn::default);
        let mut span = grid_column.span.unwrap_or(1) as usize;
        if let (Some(start), Some(end)) = (grid_column.start, grid_column.end) {
            if end > start {
                span = (end - start) as usize;
            }
        }
        span = span.max(1).min(col_count);

        let mut row;
        let mut col;
        if let Some(start) = grid_column.start {
            col = if start > 0 {
                (start as usize - 1).min(col_count - 1)
            } else {
                0
            };
            row = cursor_row;
            if col + span > col_count {
                col = col_count - span;
            }
            ensure_row(&mut occupied, row, col_count);
            if occupied[row][col..col + span].iter().any(|c| *c) {
                row = next_free_row(&occupied, col, span, col_count);
                ensure_row(&mut occupied, row, col_count);
            }
        } else {
            loop {
                ensure_row(&mut occupied, cursor_row, col_count);
                if cursor_col + span <= col_count
                    && occupied[cursor_row][cursor_col..cursor_col + span]
                        .iter()
                        .all(|c| !*c)
                {
                    break;
                }
                cursor_col += 1;
                if cursor_col >= col_count {
                    cursor_col = 0;
                    cursor_row += 1;
                }
            }
            row = cursor_row;
            col = cursor_col;
            cursor_col += span;
            if cursor_col >= col_count {
                cursor_col = 0;
                cursor_row += 1;
            }
        }

        ensure_row(&mut occupied, row, col_count);
        for c in col..col + span {
            occupied[row][c] = true;
        }
        placed.push(Placed {
            node_id: child,
            row,
            col,
            span,
        });
    }
    placed
}

fn ensure_row(occupied: &mut Vec<Vec<bool>>, row: usize, col_count: usize) {
    while occupied.len() <= row {
        occupied.push(vec![false; col_count]);
    }
}

fn next_free_row(occupied: &[Vec<bool>], col: usize, span: usize, col_count: usize) -> usize {
    let mut row = 0;
    loop {
        if row >= occupied.len() {
            return row;
        }
        if col + span <= col_count && occupied[row][col..col + span].iter().all(|c| !*c) {
            return row;
        }
        row += 1;
    }
}

fn expand_tracks(computed: &ComputedStyle, content_w: i32, gap: i32, child_count: usize) -> Vec<TrackSize> {
    if computed.grid_template_columns.is_empty() {
        // Default: one column per item if few items, otherwise a single auto column stack.
        let _ = child_count;
        return vec![TrackSize::Auto];
    }
    let mut out = Vec::new();
    for piece in &computed.grid_template_columns {
        match piece {
            TrackPiece::Size(sz) => out.push(sz.clone()),
            TrackPiece::Repeat { kind, tracks } => {
                let count = match kind {
                    TrackRepeat::Count(n) => *n as usize,
                    TrackRepeat::AutoFill | TrackRepeat::AutoFit => {
                        auto_repeat_count(tracks, content_w, gap)
                    }
                };
                for _ in 0..count.max(1) {
                    out.extend(tracks.iter().cloned());
                }
            }
        }
    }
    out
}

fn auto_repeat_count(tracks: &[TrackSize], content_w: i32, gap: i32) -> usize {
    let mut min_sum = 0.0f32;
    for t in tracks {
        min_sum += track_min_px(t, content_w);
    }
    let unit = min_sum.max(1.0) + gap as f32;
    let n = ((content_w as f32 + gap as f32) / unit).floor() as usize;
    n.max(1)
}

fn track_min_px(track: &TrackSize, content_w: i32) -> f32 {
    match track {
        TrackSize::Px(v) => *v,
        TrackSize::Pct(p) => content_w as f32 * *p / 100.0,
        TrackSize::Fr(_) => 0.0,
        TrackSize::Auto => 0.0,
        TrackSize::MinMax { min, max: _ } => track_min_px(min, content_w),
    }
}

fn size_columns(
    tracks: &[TrackSize],
    content_w: i32,
    gap: i32,
    layouter: &mut Layouter<'_>,
    placed: &[Placed],
    style: &TextStyle,
) -> Vec<i32> {
    let n = tracks.len();
    let gaps = gap * (n.saturating_sub(1) as i32);
    let avail = (content_w - gaps).max(0);
    let mut base = vec![0f32; n];
    let mut fr = vec![0f32; n];
    let mut is_auto = vec![false; n];
    let mut max_limit = vec![f32::INFINITY; n];

    for (i, track) in tracks.iter().enumerate() {
        resolve_track_base(track, avail, &mut base[i], &mut fr[i], &mut is_auto[i], &mut max_limit[i]);
    }

    // Auto tracks take the max content contribution of items that occupy only that column.
    for item in placed {
        if item.span != 1 {
            continue;
        }
        if !is_auto[item.col] && fr[item.col] == 0.0 {
            continue;
        }
        if is_auto[item.col] {
            let measured = measure_item_width(layouter, item.node_id, avail, style);
            base[item.col] = base[item.col].max(measured as f32);
        }
    }

    let used: f32 = base.iter().sum();
    let leftover = (avail as f32 - used).max(0.0);
    let fr_sum: f32 = fr.iter().sum();
    if fr_sum > 0.0 && leftover > 0.0 {
        for i in 0..n {
            if fr[i] > 0.0 {
                let add = leftover * fr[i] / fr_sum;
                let capped = if max_limit[i].is_finite() {
                    add.min((max_limit[i] - base[i]).max(0.0) + base[i])
                } else {
                    base[i] + add
                };
                base[i] = if max_limit[i].is_finite() {
                    (base[i] + add).min(max_limit[i]).max(base[i])
                } else {
                    capped
                };
            }
        }
    } else if leftover > 0.0 {
        let auto_count = is_auto.iter().filter(|a| **a).count();
        if auto_count > 0 {
            let add = leftover / auto_count as f32;
            for i in 0..n {
                if is_auto[i] {
                    base[i] += add;
                }
            }
        }
    }

    let mut widths: Vec<i32> = base.iter().map(|v| v.round().max(0.0) as i32).collect();
    let used_i: i32 = widths.iter().sum::<i32>() + gaps;
    if used_i < content_w && !widths.is_empty() {
        let extra = content_w - used_i;
        if let Some(last_fr) = fr.iter().rposition(|f| *f > 0.0) {
            widths[last_fr] += extra;
        }
    }
    widths
}

fn resolve_track_base(
    track: &TrackSize,
    avail: i32,
    base: &mut f32,
    fr: &mut f32,
    is_auto: &mut bool,
    max_limit: &mut f32,
) {
    match track {
        TrackSize::Px(v) => *base = *v,
        TrackSize::Pct(p) => *base = avail as f32 * *p / 100.0,
        TrackSize::Fr(f) => {
            *fr = (*f).max(0.0);
            *base = 0.0;
        }
        TrackSize::Auto => {
            *is_auto = true;
            *base = 0.0;
        }
        TrackSize::MinMax { min, max } => {
            resolve_track_base(min, avail, base, fr, is_auto, max_limit);
            match max.as_ref() {
                TrackSize::Fr(f) => {
                    *fr = (*f).max(0.0);
                }
                TrackSize::Px(v) => *max_limit = *v,
                TrackSize::Pct(p) => *max_limit = avail as f32 * *p / 100.0,
                TrackSize::Auto => {}
                TrackSize::MinMax { .. } => {}
            }
            if let TrackSize::Px(v) = min.as_ref() {
                *base = base.max(*v);
            }
        }
    }
}

fn measure_item_width(
    layouter: &mut Layouter<'_>,
    node_id: NodeId,
    avail: i32,
    style: &TextStyle,
) -> i32 {
    let cmd_start = layouter.commands.len();
    let hit_start = layouter.hits.len();
    let box_start = layouter.boxes.len();
    let saved_h = layouter.content_height;
    let mut y = 0;
    layout_grid_child(layouter, node_id, 0, avail.max(1), &mut y, style);
    let w = layouter
        .boxes
        .iter()
        .rev()
        .find(|b| b.node_id == node_id)
        .map(|b| b.width)
        .unwrap_or(0)
        .max(layouter.used_right_from(cmd_start, hit_start, 0, 0));
    layouter.commands.truncate(cmd_start);
    layouter.hits.truncate(hit_start);
    layouter.boxes.truncate(box_start);
    layouter.content_height = saved_h;
    w.max(1)
}

fn layout_grid_child(
    layouter: &mut Layouter<'_>,
    node_id: NodeId,
    x: i32,
    w: i32,
    cursor_y: &mut i32,
    inherited: &TextStyle,
) {
    let Some(node) = layouter.doc.get(node_id) else {
        return;
    };
    match &node.kind {
        NodeKind::Text(text) => {
            let spec = inherited.font_spec();
            let h = crate::metrics::line_height(spec).max(1);
            layouter.emit_text_public(x, *cursor_y, text.trim().to_string(), inherited.color, inherited);
            *cursor_y += h;
        }
        NodeKind::Element { tag, computed, .. } => {
            let tag_l = tag.as_str();
            let child_style = derive_text_style(tag_l, computed, inherited, node_id);
            match tag_l {
                "img" => layouter.layout_img_public(node_id, x, w, cursor_y),
                "input" => {
                    let t = layouter
                        .doc
                        .attr(node_id, "type")
                        .unwrap_or("text")
                        .to_ascii_lowercase();
                    if t != "hidden" {
                        layouter.layout_input_public(node_id, &t, x, w, cursor_y);
                    }
                }
                "textarea" => layouter.layout_textarea_public(node_id, x, w, cursor_y),
                "button" => layouter.layout_button_public(node_id, x, w, cursor_y),
                "select" => layouter.layout_select_public(node_id, x, w, cursor_y),
                "svg" => layouter.layout_svg_public(node_id, x, w, cursor_y),
                _ => {
                    let prev = layouter.shrink_to_fit;
                    layouter.shrink_to_fit = false;
                    let mut forced = computed.clone();
                    if forced.width.is_none() && forced.width_pct.is_none() {
                        forced.width = Some(w as f32);
                    }
                    layouter.layout_block(node_id, tag_l, &forced, x, w, cursor_y, &child_style);
                    layouter.shrink_to_fit = prev;
                }
            }
        }
        NodeKind::Document | NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment | NodeKind::Comment(_) => {}
    }
}
