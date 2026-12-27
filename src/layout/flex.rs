//! Flexbox layout, following the CSS Flexible Box algorithm (§9): flex base
//! sizes, line collection, flexible length resolution with min/max freezing
//! per line, then cross-axis sizing, `align-content` and alignment.
//!
//! A `nowrap` container is the one-line case of the same code: its line takes
//! the container's definite cross size (§9.4 step 8) and `align-content` does
//! not apply. Reversed directions only change the edge positions are counted
//! from, since margins stay physical.

use std::ops::Range;
use std::rc::Rc;

use super::{Constraint, Ctx, EPSILON, Edges, FragKind, Fragment, WidthMode};
use crate::boxes::BoxNode;
use crate::style::*;

pub struct FlexOut<'a> {
    pub children: Vec<Fragment<'a>>,
    pub height: f32,
    /// The container holds several flex lines stacked vertically, each
    /// wrapped in an anonymous box, so that it can break between lines
    /// across pages (and inside a line, its items side by side).
    pub breakable: bool,
    /// A column container wrapped into several columns, each wrapped in an
    /// anonymous box: the columns break side by side across pages, like
    /// the cells of a table row.
    pub columns: bool,
}

/// One flex line: its items and what sizing them taught.
struct Line {
    items: Range<usize>,
    /// Sum of the main-axis gaps between its items.
    gaps: f32,
    max_ascent: f32,
    max_descent: f32,
    cross: f32,
}

struct Item<'a> {
    node: &'a BoxNode,
    edges: Edges,
    /// Flex base size and min/max, all as content-box main sizes.
    base: f32,
    min: f32,
    max: f32,
    /// Resolved content-box main size.
    target: f32,
    frozen: bool,
    frag: Option<Fragment<'a>>,
}

impl Item<'_> {
    /// Main-axis padding, border and margins around the content box.
    fn outer_extra(&self, row: bool) -> f32 {
        if row {
            self.edges.inset_x() + self.edges.margin_x()
        } else {
            self.edges.inset_y() + self.edges.margin_y()
        }
    }
}

/// Resolves flexible lengths (CSS Flexbox §9.7) over content-box main sizes.
fn resolve_flexible(items: &mut [Item<'_>], row: bool, available: f32) {
    let hypothetical = |item: &Item<'_>| item.base.clamp(item.min, item.max.max(item.min));
    let total: f32 = items
        .iter()
        .map(|i| hypothetical(i) + i.outer_extra(row))
        .sum();
    let growing = total < available;
    for item in items.iter_mut() {
        let factor = if growing {
            item.node.style.flex_grow
        } else {
            item.node.style.flex_shrink
        };
        let hypo = hypothetical(item);
        item.target = hypo;
        item.frozen =
            factor == 0.0 || (growing && item.base > hypo) || (!growing && item.base < hypo);
    }
    let initial_free: f32 = available
        - items
            .iter()
            .map(|i| if i.frozen { i.target } else { i.base } + i.outer_extra(row))
            .sum::<f32>();

    for _ in 0..items.len() + 1 {
        if items.iter().all(|i| i.frozen) {
            break;
        }
        let mut free: f32 = available
            - items
                .iter()
                .map(|i| if i.frozen { i.target } else { i.base } + i.outer_extra(row))
                .sum::<f32>();
        let factor_sum: f32 = items
            .iter()
            .filter(|i| !i.frozen)
            .map(|i| {
                if growing {
                    i.node.style.flex_grow
                } else {
                    i.node.style.flex_shrink
                }
            })
            .sum();
        if factor_sum < 1.0 {
            let scaled = initial_free * factor_sum;
            if scaled.abs() < free.abs() {
                free = scaled;
            }
        }
        let scaled_shrink_sum: f32 = items
            .iter()
            .filter(|i| !i.frozen)
            .map(|i| i.node.style.flex_shrink * i.base)
            .sum();

        let mut violation = 0.0f32;
        let mut clamped: Vec<(usize, f32, f32)> = Vec::new();
        for (index, item) in items.iter().enumerate().filter(|(_, i)| !i.frozen) {
            let unclamped = if growing {
                if factor_sum > 0.0 {
                    item.base + free * item.node.style.flex_grow / factor_sum
                } else {
                    item.base
                }
            } else if scaled_shrink_sum > 0.0 {
                item.base + free * (item.node.style.flex_shrink * item.base) / scaled_shrink_sum
            } else {
                item.base
            };
            let target = unclamped.clamp(item.min, item.max.max(item.min)).max(0.0);
            violation += target - unclamped;
            clamped.push((index, target, target - unclamped));
        }
        for (index, target, delta) in clamped {
            let item = &mut items[index];
            item.target = target;
            item.frozen = violation.abs() < EPSILON
                || (violation > 0.0 && delta > 0.0)
                || (violation < 0.0 && delta < 0.0);
        }
    }
}

/// The physical margin edges at the main-start and main-end of an item.
fn main_edges(row: bool, reverse: bool) -> (usize, usize) {
    match (row, reverse) {
        (true, false) => (LEFT, RIGHT),
        (true, true) => (RIGHT, LEFT),
        (false, false) => (TOP, BOTTOM),
        (false, true) => (BOTTOM, TOP),
    }
}

/// All the items on one line, as in a `nowrap` container.
fn single_line(items: &[Item<'_>]) -> Vec<Range<usize>> {
    std::iter::once(0..items.len()).collect()
}

/// Collects items into flex lines by hypothetical outer main size (§9.3
/// step 5): a line takes items until the next one would not fit, and always
/// at least one.
fn collect_lines(items: &[Item<'_>], row: bool, available: f32, gap: f32) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut used = 0.0f32;
    for (index, item) in items.iter().enumerate() {
        let size = item.base.clamp(item.min, item.max.max(item.min)) + item.outer_extra(row);
        if index > start && used + gap + size > available + EPSILON {
            lines.push(start..index);
            start = index;
            used = size;
        } else {
            used += if index > start { gap } else { 0.0 } + size;
        }
    }
    lines.push(start..items.len());
    lines
}

/// Packs flex lines along the cross axis (§9.4 step 9 and §9.6 step 16).
/// Returns the container's cross size and each line's offset from the
/// cross-start edge; with `stretch`, free space is first shared out equally
/// between the lines. `reverse` (wrap-reverse) counts from the far edge.
fn pack_lines(
    lines: &mut [Line],
    definite: Option<f32>,
    gap: f32,
    align: AlignContent,
    reverse: bool,
) -> (f32, Vec<f32>) {
    let count = lines.len();
    let gaps = gap * count.saturating_sub(1) as f32;
    let content: f32 = lines.iter().map(|l| l.cross).sum::<f32>() + gaps;
    let total = definite.unwrap_or(content);
    let mut free = total - content;
    let mode = match align {
        AlignContent::Normal | AlignContent::Stretch => {
            if free > 0.0 {
                let share = free / count as f32;
                for line in lines.iter_mut() {
                    line.cross += share;
                }
                free = 0.0;
            }
            Justify::Start
        }
        AlignContent::Start => Justify::Start,
        AlignContent::End => Justify::End,
        AlignContent::Center => Justify::Center,
        AlignContent::SpaceBetween => Justify::SpaceBetween,
        AlignContent::SpaceAround => Justify::SpaceAround,
        AlignContent::SpaceEvenly => Justify::SpaceEvenly,
    };
    let (mut position, between) = justify(mode, free, count);
    let mut offsets = Vec::with_capacity(count);
    for line in lines.iter() {
        offsets.push(if reverse {
            total - position - line.cross
        } else {
            position
        });
        position += line.cross + gap + between;
    }
    (total, offsets)
}

fn content_box(style: &Style, edges: &Edges, value: f32, row: bool) -> f32 {
    match style.box_sizing {
        BoxSizing::BorderBox => (value
            - if row {
                edges.inset_x()
            } else {
                edges.inset_y()
            })
        .max(0.0),
        BoxSizing::ContentBox => value.max(0.0),
    }
}

pub fn layout<'a>(
    ctx: &Ctx<'a, '_>,
    b: &'a BoxNode,
    width: f32,
    height: Option<f32>,
) -> FlexOut<'a> {
    let style = &b.style;
    let row = style.flex_direction == FlexDirection::Row;
    let mut placeholders: Vec<Fragment<'a>> = Vec::new();
    let mut items: Vec<Item<'a>> = Vec::new();
    for child in &b.children {
        if child.is_out_of_flow() {
            let mut placeholder =
                Fragment::new(FragKind::Placeholder(child), child.style.clone(), 0.0, 0.0);
            placeholder.brk.out_of_flow = true;
            placeholders.push(placeholder);
            continue;
        }
        items.push(Item {
            node: child,
            edges: Edges::of(&child.style, width),
            base: 0.0,
            min: 0.0,
            max: f32::INFINITY,
            target: 0.0,
            frozen: false,
            frag: None,
        });
    }
    // `order` rearranges items before they are collected into lines; the
    // sort is stable, so document order breaks ties.
    if items.iter().any(|item| item.node.style.order != 0) {
        items.sort_by_key(|item| item.node.style.order);
    }

    let out = if row {
        layout_row(ctx, b, &mut items, width, height)
    } else {
        layout_column(ctx, b, &mut items, width, height)
    };
    let mut children = out.children;
    children.extend(placeholders);
    FlexOut {
        children,
        height: out.height,
        breakable: out.breakable,
        columns: out.columns,
    }
}

fn layout_row<'a>(
    ctx: &Ctx<'a, '_>,
    b: &'a BoxNode,
    items: &mut [Item<'a>],
    width: f32,
    height: Option<f32>,
) -> FlexOut<'a> {
    let style = &b.style;
    let wrap = style.flex_wrap != FlexWrap::NoWrap;
    let wrap_reverse = style.flex_wrap == FlexWrap::WrapReverse;
    // The main axis of a row runs in the inline direction: from the right
    // in a right-to-left container, and the other way with `row-reverse`.
    let rtl = style.direction == Direction::Rtl;
    let reverse = style.flex_reverse != rtl;
    let (m_start, m_end) = main_edges(true, reverse);
    let justify_mode = oriented(
        style.justify_content,
        match style.justify_anchor {
            JustifyAnchor::Flex => false,
            // `start` is the inline start, which is the main start unless
            // `row-reverse` turned the axis around.
            JustifyAnchor::Inline => style.flex_reverse,
            // `left` is the main start only when the axis runs rightwards.
            JustifyAnchor::Physical => reverse,
        },
    );
    let gap = style.gap.1;
    for item in items.iter_mut() {
        let s = &item.node.style;
        let e = &item.edges;
        let specified = s.width.resolve(width).map(|v| content_box(s, e, v, true));
        let content = || {
            let (min, max) = ctx.intrinsic_content(item.node);
            (min, max)
        };
        item.base = match s.flex_basis.resolve(width) {
            Some(basis) => content_box(s, e, basis, true),
            None => specified.unwrap_or_else(|| content().1),
        };
        item.min = match s.min_width.resolve(width) {
            Some(v) => content_box(s, e, v, true),
            // Automatic minimum: the content size, capped by a specified size.
            None => {
                let min_content = content().0;
                specified.map_or(min_content, |w| min_content.min(w))
            }
        };
        item.max = s
            .max_width
            .resolve(width)
            .map_or(f32::INFINITY, |v| content_box(s, e, v, true));
    }
    let ranges = if wrap {
        collect_lines(items, true, width, gap)
    } else {
        single_line(items)
    };

    // Lay items out at their resolved widths to learn their heights.
    let layout_item = |item: &Item<'a>, imposed_height: Option<f32>| {
        ctx.layout_box(
            item.node,
            Constraint {
                cb_width: width,
                cb_height: height,
                width: WidthMode::Exact(item.target + item.edges.inset_x()),
                height: imposed_height,
            },
        )
        .frag
    };
    let mut lines: Vec<Line> = Vec::with_capacity(ranges.len());
    for range in ranges {
        let line_items = &mut items[range.clone()];
        let gaps = gap * line_items.len().saturating_sub(1) as f32;
        resolve_flexible(line_items, true, width - gaps);
        let mut max_ascent = 0.0f32;
        let mut max_descent = 0.0f32;
        let mut line_cross = 0.0f32;
        for item in line_items.iter_mut() {
            let frag = layout_item(item, None);
            let outer = frag.h + item.edges.margin_y();
            if item.node.style.align_in(style) == Align::Baseline {
                let ascent = item.edges.margin[TOP] + frag.first_baseline().unwrap_or(frag.h);
                max_ascent = max_ascent.max(ascent);
                max_descent = max_descent.max(outer - ascent);
            } else {
                line_cross = line_cross.max(outer);
            }
            item.frag = Some(frag);
        }
        line_cross = line_cross.max(max_ascent + max_descent);
        lines.push(Line {
            items: range,
            gaps,
            max_ascent,
            max_descent,
            cross: line_cross,
        });
    }

    // Cross size and position of each line.
    let (total_cross, offsets) = if wrap {
        pack_lines(
            &mut lines,
            height,
            style.gap.0,
            style.align_content,
            wrap_reverse,
        )
    } else {
        // A single-line container with a definite cross size gives it to its line.
        let cross = height.unwrap_or(lines[0].cross);
        lines[0].cross = cross;
        (cross, vec![0.0])
    };
    // Several lines become boxes of their own, which pagination can separate.
    let breakable = lines.len() > 1;
    let line_style = breakable.then(|| Rc::new(Style::anonymous(style, Display::Block)));

    let mut children = Vec::with_capacity(items.len());
    for (line, line_y) in lines.iter().zip(offsets) {
        let line_items = &mut items[line.items.clone()];
        let cross = line.cross;
        let max_ascent = line.max_ascent;

        // Main-axis free space: auto margins first, then justify-content.
        let used: f32 = line_items
            .iter()
            .map(|i| i.target + i.outer_extra(true))
            .sum::<f32>()
            + line.gaps;
        let free = width - used;
        let auto_margins = line_items
            .iter()
            .map(|i| {
                usize::from(i.edges.margin_auto[LEFT]) + usize::from(i.edges.margin_auto[RIGHT])
            })
            .sum::<usize>();
        let per_auto = if auto_margins > 0 && free > 0.0 {
            free / auto_margins as f32
        } else {
            0.0
        };
        let (mut x, between) = if auto_margins > 0 {
            (0.0, 0.0)
        } else {
            justify(justify_mode, free, line_items.len())
        };

        let mut placed = Vec::with_capacity(line_items.len());
        for item in line_items.iter_mut() {
            let s = &item.node.style;
            let align = s.align_in(style);
            let mut frag = item.frag.take().expect("laid out above");
            let e = item.edges;
            let stretch = align == Align::Stretch
                && s.height.is_auto()
                && !e.margin_auto[TOP]
                && !e.margin_auto[BOTTOM];
            if stretch {
                let stretched = (cross - e.margin_y()).max(0.0);
                if (stretched - frag.h).abs() > EPSILON {
                    frag = layout_item(item, Some(stretched));
                }
            }
            let outer = frag.h + e.margin_y();
            let cross_free = cross - outer;
            // With wrap-reverse the cross-start edge is the bottom of the line.
            let y = match (e.margin_auto[TOP], e.margin_auto[BOTTOM]) {
                (true, true) => cross_free.max(0.0) / 2.0,
                (true, false) => cross_free.max(0.0),
                (false, true) => 0.0,
                (false, false) => match align {
                    Align::Center => cross_free / 2.0,
                    Align::End if wrap_reverse => 0.0,
                    Align::End => cross_free,
                    Align::Baseline => {
                        let y =
                            max_ascent - (e.margin[TOP] + frag.first_baseline().unwrap_or(frag.h));
                        if wrap_reverse {
                            y + (cross - (max_ascent + line.max_descent))
                        } else {
                            y
                        }
                    }
                    _ if wrap_reverse => cross_free,
                    _ => 0.0,
                },
            };
            if e.margin_auto[m_start] {
                x += per_auto;
            }
            let start = x + e.margin[m_start];
            frag.x = if reverse {
                width - start - frag.w
            } else {
                start
            };
            frag.y = y + e.margin[TOP];
            x += e.margin[m_start] + frag.w + e.margin[m_end] + gap + between;
            if e.margin_auto[m_end] {
                x += per_auto;
            }
            ctx.apply_relative(&mut frag, width, height);
            placed.push(frag);
        }
        match &line_style {
            Some(line_style) => {
                let mut line_box = Fragment::new(FragKind::Box, line_style.clone(), width, cross);
                line_box.y = line_y;
                // The items of a line break side by side, like the cells
                // of a table row.
                line_box.brk.parallel = true;
                line_box.brk.cohesive = true;
                line_box.children = placed;
                children.push(line_box);
            }
            None => {
                if line_y != 0.0 {
                    for frag in &mut placed {
                        frag.y += line_y;
                    }
                }
                children.append(&mut placed);
            }
        }
    }
    if wrap_reverse && breakable {
        // Keep the line boxes in visual order, as pagination expects of
        // in-flow siblings.
        children.reverse();
    }
    FlexOut {
        children,
        height: total_cross,
        breakable,
        columns: false,
    }
}

fn layout_column<'a>(
    ctx: &Ctx<'a, '_>,
    b: &'a BoxNode,
    items: &mut [Item<'a>],
    width: f32,
    height: Option<f32>,
) -> FlexOut<'a> {
    let style = &b.style;
    let wrap = style.flex_wrap != FlexWrap::NoWrap;
    let wrap_reverse = style.flex_wrap == FlexWrap::WrapReverse;
    let reverse = style.flex_reverse;
    let (m_start, m_end) = main_edges(false, reverse);
    // `start` and `end` are the block start and end, the top and bottom;
    // `left` and `right` behave as `start` on this vertical axis.
    let justify_mode = match style.justify_anchor {
        JustifyAnchor::Flex => style.justify_content,
        JustifyAnchor::Inline => oriented(style.justify_content, reverse),
        JustifyAnchor::Physical => oriented(Justify::Start, reverse),
    };
    // The cross axis is the inline axis: its start is on the right in a
    // right-to-left container, where items and lines are mirrored.
    let rtl = style.direction == Direction::Rtl;
    let (c_start, c_end) = if rtl { (RIGHT, LEFT) } else { (LEFT, RIGHT) };
    let gap = style.gap.0;
    let stretches = |item: &Item<'a>| {
        let s = &item.node.style;
        s.align_in(style) == Align::Stretch
            && s.width.is_auto()
            && !item.edges.margin_auto[LEFT]
            && !item.edges.margin_auto[RIGHT]
    };
    // `cross` is the width of the item's line once known: a stretched item
    // fills it, and is sized as fit-content until then (§9.2 step 3).
    let layout_item = |item: &Item<'a>, imposed_height: Option<f32>, cross: Option<f32>| {
        ctx.layout_box(
            item.node,
            Constraint {
                cb_width: width,
                cb_height: height,
                width: match cross {
                    Some(cross) if stretches(item) => {
                        WidthMode::Exact((cross - item.edges.margin_x()).max(0.0))
                    }
                    _ => WidthMode::FitContent,
                },
                height: imposed_height,
            },
        )
        .frag
    };
    // The only line of a single-line container is as wide as the container.
    let known_cross = if wrap { None } else { Some(width) };

    for item in items.iter_mut() {
        let frag = layout_item(item, None, known_cross);
        let s = &item.node.style;
        let e = &item.edges;
        let natural = (frag.h - e.inset_y()).max(0.0);
        let specified = s
            .height
            .resolve_opt(height)
            .map(|v| content_box(s, e, v, false));
        item.base = match s.flex_basis.resolve_opt(height) {
            Some(basis) if !s.flex_basis.is_auto() => content_box(s, e, basis, false),
            _ => specified.unwrap_or(natural),
        };
        item.min = match s.min_height.resolve_opt(height) {
            Some(v) => content_box(s, e, v, false),
            None => specified.map_or(natural, |h| natural.min(h)),
        };
        item.max = s
            .max_height
            .resolve_opt(height)
            .map_or(f32::INFINITY, |v| content_box(s, e, v, false));
        item.target = item.base.clamp(item.min, item.max.max(item.min));
        item.frag = Some(frag);
    }

    // A column container only wraps against a definite height.
    let ranges = match height {
        Some(available) if wrap => collect_lines(items, false, available, gap),
        _ => single_line(items),
    };
    let mut lines: Vec<Line> = Vec::with_capacity(ranges.len());
    let mut longest = 0.0f32;
    for range in ranges {
        let line_items = &mut items[range.clone()];
        let gaps = gap * line_items.len().saturating_sub(1) as f32;
        if let Some(available) = height {
            resolve_flexible(line_items, false, available - gaps);
        }
        let used: f32 = line_items
            .iter()
            .map(|i| i.target + i.outer_extra(false))
            .sum::<f32>()
            + gaps;
        longest = longest.max(used);
        let cross = line_items
            .iter()
            .map(|i| i.frag.as_ref().map_or(0.0, |f| f.w) + i.edges.margin_x())
            .fold(0.0f32, f32::max);
        lines.push(Line {
            items: range,
            gaps,
            max_ascent: 0.0,
            max_descent: 0.0,
            cross,
        });
    }
    let main = height.unwrap_or(longest);

    // Width and horizontal position of each line.
    let offsets = if wrap {
        pack_lines(
            &mut lines,
            Some(width),
            style.gap.1,
            style.align_content,
            wrap_reverse,
        )
        .1
    } else {
        lines[0].cross = width;
        vec![0.0]
    };

    // Several columns become boxes of their own, which break side by side.
    let columns = lines.len() > 1;
    let line_style = columns.then(|| Rc::new(Style::anonymous(style, Display::Block)));

    let mut children = Vec::with_capacity(items.len());
    for (line, line_x) in lines.iter().zip(offsets) {
        let line_items = &mut items[line.items.clone()];
        let cross = line.cross;
        let mut placed = Vec::with_capacity(line_items.len());
        let used: f32 = line_items
            .iter()
            .map(|i| i.target + i.outer_extra(false))
            .sum::<f32>()
            + line.gaps;
        let free = main - used;
        let auto_margins = line_items
            .iter()
            .map(|i| {
                usize::from(i.edges.margin_auto[TOP]) + usize::from(i.edges.margin_auto[BOTTOM])
            })
            .sum::<usize>();
        let per_auto = if auto_margins > 0 && free > 0.0 {
            free / auto_margins as f32
        } else {
            0.0
        };
        let (mut y, between) = if auto_margins > 0 {
            (0.0, 0.0)
        } else {
            justify(justify_mode, free, line_items.len())
        };

        for item in line_items.iter_mut() {
            let e = item.edges;
            let mut frag = item.frag.take().expect("laid out above");
            let wanted = item.target + e.inset_y();
            let refit = wrap && stretches(item) && (cross - e.margin_x() - frag.w).abs() > EPSILON;
            if refit || (wanted - frag.h).abs() > EPSILON {
                frag = layout_item(item, Some(wanted), Some(cross));
            }
            let cross_free = cross - frag.w - e.margin_x();
            // With wrap-reverse the cross-start edge is the right of the line.
            let x = match (e.margin_auto[c_start], e.margin_auto[c_end]) {
                (true, true) => cross_free.max(0.0) / 2.0,
                (true, false) => cross_free.max(0.0),
                (false, true) => 0.0,
                (false, false) => match item.node.style.align_in(style) {
                    Align::Center => cross_free / 2.0,
                    Align::End if wrap_reverse => 0.0,
                    Align::End => cross_free,
                    _ if wrap_reverse => cross_free,
                    _ => 0.0,
                },
            };
            if e.margin_auto[m_start] {
                y += per_auto;
            }
            frag.x = x + e.margin[c_start];
            if line_x != 0.0 && line_style.is_none() {
                frag.x += line_x;
            }
            if rtl {
                // Mirrored within the column box when the lines have their
                // own, within the container otherwise.
                let extent = if line_style.is_some() { cross } else { width };
                frag.x = extent - frag.x - frag.w;
            }
            let start = y + e.margin[m_start];
            frag.y = if reverse {
                main - start - frag.h
            } else {
                start
            };
            y += e.margin[m_start] + frag.h + e.margin[m_end] + gap + between;
            if e.margin_auto[m_end] {
                y += per_auto;
            }
            ctx.apply_relative(&mut frag, width, height);
            placed.push(frag);
        }
        match &line_style {
            Some(line_style) => {
                let mut column = Fragment::new(FragKind::Box, line_style.clone(), cross, main);
                // The first column is on the right in a right-to-left container.
                column.x = if rtl { width - line_x - cross } else { line_x };
                column.children = placed;
                children.push(column);
            }
            None => children.append(&mut placed),
        }
    }
    FlexOut {
        children,
        height: main,
        breakable: false,
        columns,
    }
}

/// `mode` with its start and end swapped when `swap` is set.
fn oriented(mode: Justify, swap: bool) -> Justify {
    match mode {
        Justify::Start | Justify::Normal if swap => Justify::End,
        Justify::End if swap => Justify::Start,
        mode => mode,
    }
}

/// Returns the leading offset and the extra spacing between items.
fn justify(mode: Justify, free: f32, count: usize) -> (f32, f32) {
    if free <= 0.0 || count == 0 {
        // Overflowing content stays start-aligned, except for centering and end.
        return match mode {
            Justify::Center => (free / 2.0, 0.0),
            Justify::End => (free, 0.0),
            _ => (0.0, 0.0),
        };
    }
    let n = count as f32;
    match mode {
        Justify::Normal | Justify::Start => (0.0, 0.0),
        Justify::End => (free, 0.0),
        Justify::Center => (free / 2.0, 0.0),
        Justify::SpaceBetween if count > 1 => (0.0, free / (n - 1.0)),
        Justify::SpaceBetween => (0.0, 0.0),
        Justify::SpaceAround => (free / n / 2.0, free / n),
        Justify::SpaceEvenly => (free / (n + 1.0), free / (n + 1.0)),
    }
}

/// Min-content and max-content widths of a flex container's content box.
pub fn intrinsic<'a>(ctx: &Ctx<'a, '_>, b: &'a BoxNode) -> (f32, f32) {
    let row = b.style.flex_direction == FlexDirection::Row;
    // A wrapping row can put every item on a line of its own.
    let wraps = row && b.style.flex_wrap != FlexWrap::NoWrap;
    let mut min = 0.0f32;
    let mut max = 0.0f32;
    let mut count = 0usize;
    for child in b.children.iter().filter(|c| !c.is_out_of_flow()) {
        let (mut cmin, cmax) = ctx.intrinsic_outer(child);
        // `min-width: 0` lets an item shrink below its content.
        if row
            && matches!(child.style.min_width, Len::Abs(v) if v == 0.0)
            && child.style.flex_shrink > 0.0
        {
            let e = Edges::of(&child.style, 0.0);
            cmin = e.inset_x() + e.margin_x();
        }
        if wraps {
            min = min.max(cmin);
            max += cmax;
        } else if row {
            min += cmin;
            max += cmax;
        } else {
            min = min.max(cmin);
            max = max.max(cmax);
        }
        count += 1;
    }
    if row {
        let gaps = b.style.gap.1 * count.saturating_sub(1) as f32;
        if !wraps {
            min += gaps;
        }
        max += gaps;
    }
    (min, max)
}
