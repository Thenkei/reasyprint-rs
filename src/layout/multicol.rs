//! Multi-column layout (CSS Multi-column Layout Level 1).
//!
//! The content of a multi-column container is laid out as a galley one
//! column wide, exactly like the content of a page, and the pagination break
//! rules ([`column_cuts`]) decide where each column ends: orphans and widows,
//! `break-inside: avoid`, forced breaks and monolithic boxes behave in a
//! column as they do on a page. Balancing searches for the smallest column
//! height at which the content fits in the used number of columns.
//!
//! Unlike pages, columns sit side by side inside one box of the enclosing
//! galley, so the column galley is then *physically* split: every box cut by
//! a column break becomes two fragments that share its element, the lower
//! one moved to the top of the next column ([`split`]). The result is an
//! ordinary fragment tree in which every fragment is where it is painted,
//! which is what links, bookmarks, `target-counter()`, the layout trace and
//! absolutely positioned descendants rely on; nothing downstream needs to
//! know about columns. A box cut by a column break is drawn as
//! `box-decoration-break: slice` does: its border and radii are open on the
//! cut side.
//!
//! `column-span: all` is honored on children of the container: each spanner
//! separates two column rows that are balanced on their own.
//!
//! # Pages
//!
//! A container whose balanced columns fit in the room left on its page is
//! one row of columns that never breaks. One that is taller than a page is
//! laid out as several rows of columns, one row per page, and breaks
//! between rows. How tall the first row may be depends on where the
//! container lands on its page, which is only known once the galley is
//! paginated, so this takes a second layout pass ([`PageFlow`]): the first
//! pass gives such a container a short first row, pagination tells how much
//! room is left below it, and the next pass fills exactly that.
//!
//! A container that fits on a page but not in the room left where it lands
//! breaks the same way: its columns fill the rest of that page and continue
//! on the next, as CSS Fragmentation asks, instead of moving whole to the
//! next page and leaving the room empty. The first pass lays it out whole
//! and records its height ([`PageFlow::fitting`]); only when pagination
//! finds less room than that does a second pass break it. A container that
//! cannot break (`break-inside: avoid`, a float, a transformed box...) or
//! whose first lines do not fit in the room still moves whole. Forced page
//! breaks inside a container act as column breaks.
//!
//! A container nested in side-by-side boxes (a table cell, a flex item)
//! breaks the same way: its box resumes at the top of the next page with the
//! rest of its row, where a repeated table header and footer take room, so
//! its later rows are as tall as the smallest room any page of its galley
//! leaves ([`RowSpace::later`]).
//!
//! # Containers nested in columns
//!
//! A container in another one's column is fragmented by the outer columns
//! the way a container is by pages: its first row of columns fills the room
//! left in the outer column where it starts, and each further row one of the
//! following outer columns, which on a page break may be on the next page.
//! The outer container gives that room through a [`PageFlow`] of its own
//! (`Rows::fit_nested`), iterating because the outer columns are balanced on
//! the nested rows.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{
    BlockFlow, BreakInfo, Constraint, Ctx, EPSILON, FragKind, Fragment, WidthMode, inline,
};
use crate::boxes::{BoxKind, BoxNode};
use crate::diag;
use crate::dom::NodeId;
use crate::paginate::column_cuts;
use crate::style::*;

/// Upper bound on the columns of one row, so that a degenerate height (a
/// zero-height container with `column-fill: auto`) cannot explode.
const MAX_COLUMNS: usize = 1000;
/// Upper bound on the rows of a container broken across pages.
const MAX_ROWS: usize = 10_000;
/// Upper bound on the layouts that fit the runs of columns nested in a
/// container's columns to those columns.
const NESTED_PASSES: usize = 6;

/// A run of columns in a container: the element and how many spanners
/// precede the run.
pub type RowKey = (NodeId, u32);

/// What multi-column containers and pagination tell each other between
/// layout passes, so that containers taller than a page break across pages.
#[derive(Default)]
pub struct PageFlow {
    /// Content height of the pages the current galley is cut into; `None`
    /// for content that is not paginated (margin boxes, fixed boxes).
    pub page_height: Cell<Option<f32>>,
    /// Room left on its page below the top of each run of columns that was
    /// taller than a page in the previous pass; `None` on the first pass.
    /// A run without an entry cannot break (it sits in another column, a
    /// box that never splits...) and stays in one piece.
    pub space: Option<HashMap<RowKey, RowSpace>>,
    /// Elements whose columns were taller than a page in this pass.
    pub tall: RefCell<HashSet<NodeId>>,
    /// Runs of columns laid out whole in this pass because they fit on a
    /// page, which could break if they land too low on it: their height
    /// and the room they were laid out for (`None` before pagination).
    pub fitting: RefCell<HashMap<RowKey, Fitting>>,
    /// For runs of columns nested in the columns of another container, the
    /// heights of the columns they continue in after the first, in order;
    /// rows beyond the list are as tall as `page_height`.
    pub following: Option<HashMap<RowKey, Vec<f32>>>,
}

/// A run of columns laid out whole, as [`PageFlow::fitting`] records it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fitting {
    /// Height of its balanced columns.
    pub height: f32,
    /// Room on its page the decision was made with; `None` when it was laid
    /// out before pagination.
    pub room: Option<f32>,
}

impl Fitting {
    /// Whether a run that pagination now gives `room` would be laid out
    /// differently: it no longer fits, or it was held whole in less room.
    pub fn changes_with(&self, room: f32) -> bool {
        let short = |room: f32| self.height > room + EPSILON;
        (self.room.is_none_or(|was| (was - room).abs() > EPSILON))
            && (short(room) || self.room.is_some_and(short))
    }
}

/// The room a run of columns taller than a page has on the pages it spans.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSpace {
    /// Below the top of the run, on the page where it starts.
    pub first: f32,
    /// On each later page, when it is less than a page: the run sits in
    /// side-by-side boxes, which resume under a repeated table header.
    pub later: Option<f32>,
}

pub struct MulticolOut<'a> {
    /// Column rows and spanners, relative to the content box.
    pub children: Vec<Fragment<'a>>,
    pub height: f32,
    /// The container holds several rows of columns and can break between
    /// them across pages.
    pub breakable: bool,
}

/// Whether a block container with this style is a multi-column container.
pub fn applies(style: &Style) -> bool {
    style.column_count.is_some() || style.column_width.is_some()
}

/// Used column count, column width and gap.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    count: usize,
    width: f32,
    gap: f32,
}

fn column_gap(style: &Style) -> f32 {
    if style.column_gap_normal {
        // `normal` is 1em in a multi-column container.
        style.font_size
    } else {
        style.gap.1.max(0.0)
    }
}

/// The pseudo-algorithm of CSS Multi-column §3.4.
fn geometry(style: &Style, available: f32) -> Geometry {
    let gap = column_gap(style);
    let fitting = |width: f32| {
        let count = ((available + gap) / (width + gap)).floor();
        if count >= 1.0 {
            (count as usize).min(MAX_COLUMNS)
        } else {
            1
        }
    };
    let count = match (style.column_count, style.column_width) {
        (Some(count), None) => (count as usize).clamp(1, MAX_COLUMNS),
        (None, Some(width)) => fitting(width),
        (Some(count), Some(width)) => (count as usize).clamp(1, fitting(width)),
        (None, None) => 1,
    };
    let width = ((available + gap) / count as f32 - gap).max(0.0);
    Geometry { count, width, gap }
}

/// A child that spans all columns.
fn is_spanner(b: &BoxNode) -> bool {
    b.style.column_span_all
        && !b.is_out_of_flow()
        && !b.is_float()
        && !b.is_inline_level()
        && !matches!(b.kind, BoxKind::RunningAnchor(_))
}

/// Min-content and max-content widths of a multi-column container's content box.
pub fn intrinsic<'a>(ctx: &Ctx<'a, '_>, b: &'a BoxNode) -> (f32, f32) {
    let (mut min, mut max) = (0.0f32, 0.0f32);
    if b.has_inline_children() {
        (min, max) = inline::intrinsic(ctx, b);
    } else {
        for child in b.children.iter().filter(|c| !c.is_out_of_flow()) {
            let (cmin, cmax) = ctx.intrinsic_outer(child);
            min = min.max(cmin);
            max = max.max(cmax);
        }
    }
    let style = &b.style;
    let gap = column_gap(style);
    match (style.column_count, style.column_width) {
        // Every column holds at least the narrowest content.
        (Some(count), None) => {
            let count = (count as usize).clamp(1, MAX_COLUMNS) as f32;
            let gaps = (count - 1.0) * gap;
            (count * min + gaps, count * max + gaps)
        }
        // With a column width, one column is always enough.
        (Some(count), Some(width)) => {
            let count = (count as usize).clamp(1, MAX_COLUMNS) as f32;
            (min.min(width), count * width + (count - 1.0) * gap)
        }
        (None, Some(width)) => (min.min(width), max.max(width)),
        (None, None) => (min, max),
    }
}

/// Lays out the content of a multi-column container whose content box is
/// `width` wide. `height` is its definite content height, if any, and
/// `max_height` its `max-height`: both cap the height of the columns.
pub fn layout<'a>(
    ctx: &Ctx<'a, '_>,
    b: &'a BoxNode,
    width: f32,
    height: Option<f32>,
    max_height: Option<f32>,
) -> MulticolOut<'a> {
    let style = &b.style;
    let mut rows = Rows {
        ctx,
        geometry: geometry(style, width),
        column_style: Rc::new(Style::anonymous(style, Display::Block)),
        rule: rule(style),
        sequential: style.column_fill == ColumnFill::Auto && height.is_some(),
        limit: height.or(max_height),
        may_break: style.break_inside != Break::Avoid
            && style.transform.is_none()
            && !b.is_inline_level()
            && !b.is_out_of_flow()
            && !b.is_float(),
        node: b.node,
        segment: 0,
        width,
        children: Vec::new(),
        y: 0.0,
        row_count: 0,
        extra_columns: 0,
        unsplittable: false,
    };
    if b.has_inline_children() {
        let out = inline::layout(ctx, b, rows.geometry.width, None);
        rows.columns(out.lines, out.height);
    } else {
        let mut start = 0;
        for (index, child) in b.children.iter().enumerate() {
            if !is_spanner(child) {
                continue;
            }
            rows.flow(&b.children[start..index]);
            rows.spanner(child, width, height);
            rows.segment += 1;
            start = index + 1;
        }
        rows.flow(&b.children[start..]);
    }
    if rows.extra_columns > 0 {
        diag::warn(format!(
            "multi-column content does not fit its container's height: {} column(s) overflow to the side",
            rows.extra_columns
        ));
    }
    if rows.unsplittable {
        diag::warn("content taller than its column could not be split and overflows the column");
    }
    MulticolOut {
        breakable: rows.row_count > 1,
        children: rows.children,
        height: rows.y,
    }
}

/// A run of columns that can break across pages, found by [`first_rows`].
#[derive(Clone, Copy, Debug)]
pub struct FirstRow {
    pub key: RowKey,
    /// Galley position of its first row.
    pub y: f32,
    /// The container sits in side-by-side boxes (a table cell, a flex item).
    pub nested: bool,
}

/// Collects the first row of every run of columns that can break across
/// pages: for the elements in `tall`, taller than a page, and in `whole`,
/// laid out as one row because they fit on a page (monolithic as laid out,
/// but able to break if they land too low on it). `y` is the galley
/// position of `frag`; descent follows the boxes the page assembler can
/// split, table cells and flex items included.
pub fn first_rows(
    frag: &Fragment<'_>,
    y: f32,
    nested: bool,
    sets: (&HashSet<NodeId>, &HashSet<NodeId>),
    out: &mut Vec<FirstRow>,
) {
    let (tall, whole) = sets;
    let breakable = !frag.brk.monolithic
        && matches!(
            frag.kind,
            FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row
        );
    // `whole` only holds containers that may break (see `Rows::may_break`),
    // so being monolithic as one row does not stop them.
    let is_whole = frag.node.is_some_and(|node| whole.contains(&node));
    if !breakable && !is_whole {
        return;
    }
    let nested = nested || frag.brk.parallel || matches!(frag.kind, FragKind::Row);
    if let Some(node) = frag
        .node
        .filter(|node| (breakable && tall.contains(node)) || is_whole)
        && matches!(frag.kind, FragKind::Box)
        && applies(&frag.style)
    {
        // The container's in-flow children are anonymous rows and spanners,
        // which are element boxes.
        let mut segment = 0u32;
        let mut in_segment = false;
        for child in in_flow(frag) {
            if child.node.is_some() {
                segment += 1;
                in_segment = false;
            } else if !in_segment {
                in_segment = true;
                out.push(FirstRow {
                    key: (node, segment),
                    y: y + child.y,
                    nested,
                });
            }
        }
        return;
    }
    for child in in_flow(frag) {
        first_rows(child, y + child.y, nested, sets, out);
    }
}

/// The style of a column rule box and the rule's width.
fn rule(style: &Style) -> Option<(Rc<Style>, f32)> {
    let width = style.column_rule_width;
    if style.column_rule_style.is_none() || width <= 0.0 {
        return None;
    }
    // A rule is painted as the left border of an anonymous box as wide as
    // the rule, which gives it every border style for free.
    let mut rule = Style::anonymous(style, Display::Block);
    rule.border_width[LEFT] = width;
    rule.border_style[LEFT] = style.column_rule_style;
    rule.border_color[LEFT] = Some(style.column_rule_color.unwrap_or(style.color));
    Some((Rc::new(rule), width))
}

/// The column rows of one container, stacked with its spanners.
struct Rows<'c, 'a, 'p> {
    ctx: &'c Ctx<'a, 'p>,
    geometry: Geometry,
    column_style: Rc<Style>,
    rule: Option<(Rc<Style>, f32)>,
    /// `column-fill: auto` in a container of definite height: columns are
    /// filled one after the other instead of being balanced.
    sequential: bool,
    /// Content height the container cannot exceed.
    limit: Option<f32>,
    /// A container whose columns fit on a page may still break across
    /// pages: it is not `break-inside: avoid`, not a float, not inline-level,
    /// not positioned out of flow and not transformed.
    may_break: bool,
    /// The container's element, by which page feedback is keyed.
    node: Option<NodeId>,
    /// Number of spanners met so far.
    segment: u32,
    /// Content width of the container.
    width: f32,
    children: Vec<Fragment<'a>>,
    y: f32,
    /// Rows of columns produced so far.
    row_count: usize,
    /// Columns beyond the used count, overflowing in the inline direction.
    extra_columns: usize,
    unsplittable: bool,
}

impl<'a> Rows<'_, 'a, '_> {
    /// Lays out a run of block-level children as one row of columns.
    fn flow(&mut self, boxes: &'a [BoxNode]) {
        if boxes.is_empty() {
            return;
        }
        // The row is a block formatting context of its own: margins do not
        // collapse through its edges.
        let rtl = self.column_style.direction == Direction::Rtl;
        let flow =
            self.ctx
                .layout_block_children(boxes, self.geometry.width, None, false, false, rtl);
        let flow = self.fit_nested(boxes, rtl, flow);
        self.columns(flow.children, flow.height);
    }

    /// Lays `boxes` out again until the multi-column containers among them
    /// break where this container's columns do.
    ///
    /// A container nested in a column is fragmented by the columns around
    /// it as an unnested one is by pages: its first row of columns fills the
    /// room left in the column where it starts, and each further row fills
    /// one of the following columns ([`PageFlow::following`]). Which room
    /// that is depends on how this container's columns are cut, which
    /// depends on the nested rows, so the two are iterated: the first plan
    /// assumes an even share of the content per column, and each layout
    /// raises the column height to what the content needs, until the nested
    /// containers' rooms stop changing.
    fn fit_nested(
        &mut self,
        boxes: &'a [BoxNode],
        rtl: bool,
        first: BlockFlow<'a>,
    ) -> BlockFlow<'a> {
        let mut nested = HashSet::new();
        for child in &first.children {
            collect_multicol(child, &mut nested);
        }
        if nested.is_empty() {
            return first;
        }
        // Planning consults the page feedback, which records decisions; the
        // last plan, made by `columns`, is the one that counts. Containers
        // nested here are cut by columns, never by pages.
        let page_flow = &self.ctx.page_flow;
        let saved = (
            page_flow.tall.borrow().clone(),
            page_flow.fitting.borrow().clone(),
        );
        let count = self.geometry.count.max(1);
        let mut flow = first;
        let mut previous: Option<NestedRoom> = None;
        let mut pushed = HashSet::new();
        let mut trial = 0.0f32;
        for pass in 0..NESTED_PASSES {
            let galley = self.galley(std::mem::take(&mut flow.children), flow.height);
            trial = if pass == 0 {
                galley.extent / count as f32
            } else {
                trial.max(self.column_height(&galley, None))
            };
            let plan = self.plan(&galley, self.column_height(&galley, Some(trial)));
            let room = nested_room(&galley, &plan, &nested, previous.as_ref(), &mut pushed);
            flow.children = galley.children;
            if previous.as_ref() == Some(&room) || room.space.is_empty() {
                break;
            }
            let sub = Ctx {
                fonts: self.ctx.fonts,
                generation: self.ctx.generation,
                values: self.ctx.values.clone(),
                error: RefCell::new(None),
                page_flow: PageFlow {
                    page_height: Cell::new(Some(room.page)),
                    space: Some(room.space.clone()),
                    following: Some(room.following.clone()),
                    ..PageFlow::default()
                },
            };
            flow = sub.layout_block_children(boxes, self.geometry.width, None, false, false, rtl);
            if let Some(error) = sub.error.borrow_mut().take() {
                self.ctx.fail(error);
            }
            previous = Some(room);
        }
        let (mut tall, mut fitting) = saved;
        tall.retain(|node| !nested.contains(node));
        fitting.retain(|(node, _), _| !nested.contains(node));
        *page_flow.tall.borrow_mut() = tall;
        *page_flow.fitting.borrow_mut() = fitting;
        flow
    }

    /// The column-wide galley of a run of block-level content.
    fn galley(&self, content: Vec<Fragment<'a>>, content_height: f32) -> Fragment<'a> {
        let mut galley = Fragment::new(
            FragKind::Box,
            self.column_style.clone(),
            self.geometry.width,
            content_height,
        );
        galley.children = content;
        adopt_column_breaks(&mut galley);
        galley.update_extents();
        galley
    }

    /// The height of the columns of a run, before pages cut it; `trial`
    /// stands for the balanced height.
    fn column_height(&self, galley: &Fragment<'_>, trial: Option<f32>) -> f32 {
        let count = self.geometry.count;
        let balanced = || trial.unwrap_or_else(|| balance(galley, 0.0, count));
        match self.limit.map(|limit| (limit - self.y).max(0.0)) {
            Some(available) if self.sequential => available,
            Some(available) => balanced().min(available),
            None => balanced(),
        }
    }

    /// Cuts a column galley into rows of columns, as tall as `column_height`
    /// or as pages allow.
    fn plan(&self, galley: &Fragment<'_>, column_height: f32) -> Vec<PlannedRow> {
        let count = self.geometry.count;
        let Some((first, page)) = self.page_rows(galley, column_height) else {
            let cuts = column_cuts(galley, 0.0, column_height, MAX_COLUMNS);
            return vec![PlannedRow {
                from: 0.0,
                height: column_height,
                overflows: cuts.overflows,
                capped: cuts.next.is_some(),
                starts: cuts.starts,
                next: None,
                cap: None,
            }];
        };
        let following = self
            .ctx
            .page_flow
            .following
            .as_ref()
            .zip(self.node)
            .and_then(|(following, node)| following.get(&(node, self.segment)));
        let mut rows = Vec::new();
        let mut from = 0.0f32;
        let mut height = first;
        loop {
            let cuts = column_cuts(galley, from, height, count);
            match cuts.next {
                Some(next) if rows.len() < MAX_ROWS => {
                    rows.push(PlannedRow {
                        from,
                        height,
                        overflows: cuts.overflows,
                        capped: false,
                        starts: cuts.starts,
                        next: Some(next),
                        cap: Some(height),
                    });
                    from = next;
                    height = following
                        .and_then(|heights| heights.get(rows.len() - 1))
                        .copied()
                        .unwrap_or(page);
                }
                _ => {
                    // What is left fits in one row: balance it.
                    let balanced = balance(galley, from, count).min(height);
                    let cuts = column_cuts(galley, from, balanced, MAX_COLUMNS);
                    rows.push(PlannedRow {
                        from,
                        height: balanced,
                        overflows: cuts.overflows,
                        capped: false,
                        starts: cuts.starts,
                        next: None,
                        cap: Some(height),
                    });
                    return rows;
                }
            }
        }
    }

    /// Cuts a column-wide galley into rows of columns and stacks the rows.
    fn columns(&mut self, content: Vec<Fragment<'a>>, content_height: f32) {
        let galley = self.galley(content, content_height);
        let plans = self.plan(&galley, self.column_height(&galley, None));
        for planned in &plans {
            self.unsplittable |= planned.overflows;
            if planned.capped {
                diag::warn(format!(
                    "a multi-column row was limited to {MAX_COLUMNS} columns; the rest overflows the last one"
                ));
            }
        }

        let mut rest = Some(galley);
        let mut origin = 0.0f32;
        for PlannedRow {
            starts, next, cap, ..
        } in plans
        {
            let mut pieces = Vec::with_capacity(starts.len() + 1);
            for start in starts.into_iter().chain(next) {
                let Some(whole) = rest.take() else { break };
                let (piece, below) = split(whole, start - origin);
                pieces.push(piece);
                rest = Some(below);
                origin = start;
            }
            if next.is_none()
                && let Some(last) = rest.take()
            {
                pieces.push(last);
            }
            self.row(pieces, next.is_none(), cap);
        }
    }

    /// Decides whether a run of columns breaks across pages. Returns the
    /// height of its first row and of the following ones.
    fn page_rows(&self, galley: &Fragment<'_>, balanced: f32) -> Option<(f32, f32)> {
        let flow = &self.ctx.page_flow;
        let page = flow.page_height.get()?;
        let node = self.node?;
        // A container with a height of its own overflows sideways instead.
        if self.limit.is_some() {
            return None;
        }
        if balanced <= page + EPSILON {
            return self.fitting_rows(galley, balanced, node, page);
        }
        // Content that would need more rows than the cap (a box with a
        // `font-size` of 1e9pt, say) would build them all, each cut copying
        // the rest of the content, only to overflow the last: seconds for a
        // single page. It overflows one row instead.
        let rows = galley.h / (page * self.geometry.count.max(1) as f32);
        if rows > MAX_ROWS as f32 {
            diag::warn(format!(
                "a multi-column container would need about {rows:.0} pages; it is laid out \
                 as one row of columns that overflows"
            ));
            return None;
        }
        flow.tall.borrow_mut().insert(node);

        let count = self.geometry.count;
        let probe = |height: f32| column_cuts(galley, 0.0, height, count);
        // Until pagination has placed the container, a short first row keeps
        // it on the page where it starts. The shortest row that breaks
        // without bending the rules is preferred.
        let short = || {
            let candidates = [16.0, 8.0, 4.0, 2.0].map(|divisor| page / divisor);
            let clean = |height: &f32| {
                let cuts = probe(*height);
                !cuts.overflows && !cuts.relaxed
            };
            candidates
                .into_iter()
                .find(clean)
                .or_else(|| candidates.into_iter().find(|h| !probe(*h).overflows))
                .unwrap_or(page / 2.0)
        };
        let (first, later) = match &flow.space {
            None => (short(), page),
            Some(spaces) => {
                let room = spaces.get(&(node, self.segment))?;
                let later = room.later.map_or(page, |later| later.min(page));
                let space = room.first.min(later);
                let cuts = probe(space);
                // Room too small for the first lines: with a short row
                // instead, pagination moves the container to the next page.
                let fits =
                    space > EPSILON && !cuts.overflows && (!cuts.relaxed || space >= page / 2.0);
                (if fits { space } else { short() }, later)
            }
        };
        Some((first, later))
    }

    /// Decides whether a run of columns that fits on a page breaks across
    /// pages because it lands too low on its page. Returns the height of
    /// its first row and of the following ones, as [`Rows::page_rows`].
    fn fitting_rows(
        &self,
        galley: &Fragment<'_>,
        balanced: f32,
        node: NodeId,
        page: f32,
    ) -> Option<(f32, f32)> {
        if !self.may_break {
            return None;
        }
        let flow = &self.ctx.page_flow;
        let key = (node, self.segment);
        let record = |room: Option<f32>| {
            flow.fitting.borrow_mut().insert(
                key,
                Fitting {
                    height: balanced,
                    room,
                },
            );
        };
        // Before pagination, laid out whole; pagination tells whether it fits.
        let Some(spaces) = &flow.space else {
            record(None);
            return None;
        };
        // No entry: the run sits where the page assembler cannot split it.
        let room = spaces.get(&key)?;
        let later = room.later.map_or(page, |later| later.min(page));
        let space = room.first.min(later);
        if balanced <= space + EPSILON {
            record(Some(space));
            return None;
        }
        // Room too small for its first lines: the run moves whole to the
        // next page, as it did before pagination.
        let cuts = column_cuts(galley, 0.0, space, self.geometry.count);
        if space <= EPSILON || cuts.overflows || cuts.relaxed {
            record(Some(space));
            return None;
        }
        flow.tall.borrow_mut().insert(node);
        Some((space, later))
    }

    /// Places the columns of one row side by side, with the rules between
    /// them, in a box of their own. `cap` is the height of the page area the
    /// row was cut for.
    fn row(&mut self, mut pieces: Vec<Fragment<'a>>, ends_flow: bool, cap: Option<f32>) {
        let Geometry { count, width, gap } = self.geometry;
        if pieces.is_empty() {
            return;
        }
        self.extra_columns = self.extra_columns.max(pieces.len().saturating_sub(count));

        // Margins next to a column break are truncated: a column is as tall
        // as its content, except the one that ends the flow.
        let last = pieces.len() - 1;
        let mut row_height = 0.0f32;
        for (index, piece) in pieces.iter_mut().enumerate() {
            piece.update_extents();
            let mut used = content_bottom(piece);
            if ends_flow && index == last {
                // The margin below the last box counts, as far as the page goes.
                used = used.max(piece.h.min(cap.unwrap_or(f32::INFINITY)));
            }
            row_height = row_height.max(used);
        }
        if self.sequential {
            row_height = self
                .limit
                .map_or(row_height, |limit| (limit - self.y).max(0.0));
        }

        let mut row = Fragment::new(
            FragKind::Box,
            self.column_style.clone(),
            self.width,
            row_height,
        );
        row.y = self.y;
        row.brk.monolithic = true;
        let pitch = width + gap;
        if let Some((rule_style, rule_width)) = &self.rule {
            // A rule separates two columns that both have content.
            for index in 1..pieces.len() {
                if !(has_content(&pieces[index - 1]) && has_content(&pieces[index])) {
                    continue;
                }
                let mut rule =
                    Fragment::new(FragKind::Box, rule_style.clone(), *rule_width, row_height);
                rule.x = index as f32 * pitch - gap / 2.0 - rule_width / 2.0;
                rule.brk.monolithic = true;
                row.children.push(rule);
            }
        }
        for (index, mut piece) in pieces.into_iter().enumerate() {
            piece.x = index as f32 * pitch;
            piece.y = 0.0;
            piece.h = row_height;
            piece.brk = BreakInfo {
                monolithic: true,
                ..BreakInfo::default()
            };
            row.children.push(piece);
        }
        self.children.push(row);
        self.y += row_height;
        self.row_count += 1;
    }

    /// Lays out a `column-span: all` child across the whole container.
    fn spanner(&mut self, child: &'a BoxNode, width: f32, height: Option<f32>) {
        let laid = self.ctx.layout_box(
            child,
            Constraint {
                cb_width: width,
                cb_height: height,
                width: if matches!(child.kind, BoxKind::Table(_)) {
                    WidthMode::FitContent
                } else {
                    WidthMode::Fill
                },
                height: None,
            },
        );
        let mut frag = laid.frag;
        frag.x = laid.edges.margin[LEFT];
        // A spanner is a formatting context of its own between two rows:
        // its margins collapse with nothing.
        if laid.through {
            frag.y = self.y;
            self.y += laid.top.value().max(0.0);
        } else {
            frag.y = self.y + laid.top.value();
            self.y = (frag.y + frag.h + laid.bottom.value()).max(self.y);
        }
        self.ctx.apply_relative(&mut frag, width, height);
        self.children.push(frag);
    }
}

/// One row of columns as [`Rows::plan`] cuts it.
struct PlannedRow {
    /// Galley position of its first column.
    from: f32,
    /// Height its columns were cut at.
    height: f32,
    /// Galley positions of its columns after the first.
    starts: Vec<f32>,
    /// Where the next row starts, when there is one.
    next: Option<f32>,
    /// Height of the page area the row was cut for.
    cap: Option<f32>,
    /// Content taller than a column could not be split.
    overflows: bool,
    /// The row was limited to [`MAX_COLUMNS`] columns.
    capped: bool,
}

/// What the runs of columns nested in a container's columns are given, as
/// [`PageFlow`] gives runs on pages.
#[derive(PartialEq)]
struct NestedRoom {
    /// Room left in the column where each run starts.
    space: HashMap<RowKey, RowSpace>,
    /// Heights of the columns each run continues in.
    following: HashMap<RowKey, Vec<f32>>,
    /// The tallest column: rows past the planned columns are this tall.
    page: f32,
}

/// The room each run of columns nested in `galley` has in the columns of
/// `plan`. Runs in side-by-side boxes (table cells, flex items) get none and
/// stay whole.
///
/// A run that starts a column may only be there because, laid out whole or
/// for a taller room, it did not fit in the column before: it is offered the
/// room left in that column. If it still starts a column after being offered
/// that room (its first lines do not fit, or a forced break precedes it), it
/// joins `pushed` and keeps the column it starts.
fn nested_room(
    galley: &Fragment<'_>,
    plan: &[PlannedRow],
    nested: &HashSet<NodeId>,
    previous: Option<&NestedRoom>,
    pushed: &mut HashSet<RowKey>,
) -> NestedRoom {
    let columns: Vec<(f32, f32)> = plan
        .iter()
        .flat_map(|row| {
            std::iter::once(row.from)
                .chain(row.starts.iter().copied())
                .map(move |start| (start, row.height))
        })
        .collect();
    let mut runs = Vec::new();
    first_rows(galley, 0.0, false, (&HashSet::new(), nested), &mut runs);
    let mut room = NestedRoom {
        space: HashMap::new(),
        following: HashMap::new(),
        page: columns
            .iter()
            .map(|&(_, height)| height)
            .fold(0.0, f32::max),
    };
    for run in runs.iter().filter(|run| !run.nested) {
        let mut index = columns
            .iter()
            .rposition(|&(start, _)| start <= run.y + EPSILON)
            .unwrap_or(0);
        let Some(&(start, _)) = columns.get(index) else {
            continue;
        };
        if index > 0 && (start - run.y).abs() <= EPSILON && !pushed.contains(&run.key) {
            let (before, height) = columns[index - 1];
            let left = before + height - run.y;
            let offered = previous
                .and_then(|previous| previous.space.get(&run.key))
                .is_some_and(|space| (space.first - left).abs() <= EPSILON);
            if offered {
                pushed.insert(run.key);
            } else if left > EPSILON {
                index -= 1;
            }
        }
        let (start, height) = columns[index];
        room.space.insert(
            run.key,
            RowSpace {
                first: (start + height - run.y).max(0.0),
                later: None,
            },
        );
        let following = columns[index + 1..]
            .iter()
            .map(|&(_, height)| height)
            .collect();
        room.following.insert(run.key, following);
    }
    room
}

/// Adds the elements of the multi-column containers in `frag`, nested ones
/// included, to `out`.
fn collect_multicol(frag: &Fragment<'_>, out: &mut HashSet<NodeId>) {
    if let Some(node) = frag.node
        && matches!(frag.kind, FragKind::Box)
        && applies(&frag.style)
    {
        out.insert(node);
    }
    for child in &frag.children {
        collect_multicol(child, out);
    }
}

fn in_flow<'f, 'a>(frag: &'f Fragment<'a>) -> impl Iterator<Item = &'f Fragment<'a>> {
    frag.children.iter().filter(|c| {
        !c.brk.out_of_flow
            && !matches!(
                c.kind,
                FragKind::Placeholder(_) | FragKind::RunningAnchor(_) | FragKind::Empty
            )
    })
}

fn has_content(piece: &Fragment<'_>) -> bool {
    in_flow(piece).any(|c| c.extent > EPSILON)
}

/// Bottom of the lowest in-flow content of a column.
fn content_bottom(piece: &Fragment<'_>) -> f32 {
    in_flow(piece)
        .filter(|c| c.extent > EPSILON)
        .map(|c| c.y + c.extent)
        .fold(0.0f32, f32::max)
}

/// Makes column-specific break values effective inside a column galley:
/// outside a multi-column container `break-before: column` and
/// `break-inside: avoid-column` do nothing, which is how the page galley
/// sees them.
fn adopt_column_breaks(frag: &mut Fragment<'_>) {
    let adopt = |value: &mut Break| match *value {
        Break::Column => *value = Break::Page,
        Break::AvoidColumn => *value = Break::Avoid,
        _ => {}
    };
    for child in &mut frag.children {
        adopt(&mut child.brk.before);
        adopt(&mut child.brk.after);
        if child.style.break_inside == Break::AvoidColumn
            && matches!(
                child.kind,
                FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row
            )
        {
            child.brk.avoid_inside = true;
        }
        // Nested multi-column containers consumed their own column breaks.
        if !child.brk.monolithic {
            adopt_column_breaks(child);
        }
    }
}

/// The smallest column height at which the galley, from `from` on, fits in
/// `count` columns.
fn balance(galley: &Fragment<'_>, from: f32, count: usize) -> f32 {
    let single = (galley.extent - from).max(1.0);
    // Forced breaks can require more columns than the used count whatever
    // the height: balance over as many columns as one tall column yields.
    let forced = column_cuts(galley, from, single, MAX_COLUMNS).starts.len() + 1;
    let target = count.max(forced).min(MAX_COLUMNS);
    if target <= 1 {
        return single;
    }
    // No height below an even share can work; widows, orphans and
    // unbreakable boxes usually ask for a little more.
    let search = |by_the_rules: bool| {
        let fits = |height: f32| {
            let cuts = column_cuts(galley, from, height, target);
            cuts.next.is_none() && !cuts.overflows && !(by_the_rules && cuts.relaxed)
        };
        let mut low = single / target as f32;
        if fits(low) {
            return low;
        }
        let mut high = single;
        // Break positions are discrete, so the cuts stop changing long
        // before the bisection is this precise.
        for _ in 0..32 {
            if high - low <= 2.0 * EPSILON {
                break;
            }
            let middle = (low + high) / 2.0;
            if fits(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    };
    // A height that only works by ignoring orphans, widows or `avoid` is too
    // short: one tall column never needs to, so a short paragraph stays in
    // one piece rather than being balanced.
    let height = search(true);
    // Several boxes that no rule lets apart (empty boxes with a height, which
    // pagination keeps with what precedes them) are balanced all the same,
    // as pages would end up separating them.
    let boxes = in_flow(galley)
        .filter(|c| c.extent > EPSILON && c.y >= from - EPSILON)
        .take_while(|c| !matches!(c.kind, FragKind::Line { .. }))
        .take(2)
        .count();
    if height >= single - 2.0 * EPSILON && boxes > 1 {
        return search(false);
    }
    height
}

fn splittable(frag: &Fragment<'_>) -> bool {
    // Side-by-side boxes (flex rows) are never cut by a column break:
    // `column_cuts` keeps them whole, as it does table rows.
    !frag.brk.monolithic
        && !frag.brk.parallel
        && !frag.brk.out_of_flow
        && matches!(
            frag.kind,
            FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup
        )
}

/// The same style with the border and radii of one horizontal edge removed.
fn open_edge(style: &Rc<Style>, edge: usize) -> Rc<Style> {
    let corners = if edge == TOP { [0, 1] } else { [2, 3] };
    let square = (Len::ZERO, Len::ZERO);
    if style.border_style[edge].is_none()
        && corners.iter().all(|&c| style.border_radius[c] == square)
    {
        return style.clone();
    }
    let mut open = (**style).clone();
    open.border_style[edge] = BorderStyle::None;
    for corner in corners {
        open.border_radius[corner] = square;
    }
    Rc::new(open)
}

/// Splits a box at `cut`, measured from its top: returns the part above and
/// the part below, whose descendants are positioned from the cut.
///
/// Content is distributed as the page assembler distributes it over two
/// pages: a box that cannot be split goes where its top is, a box crossing
/// the cut is split in turn. The lower part keeps the box's element, so
/// that both parts are link areas of it, while the first part stays the
/// element's position for anchors and bookmarks.
fn split<'a>(mut frag: Fragment<'a>, cut: f32) -> (Fragment<'a>, Fragment<'a>) {
    let children = std::mem::take(&mut frag.children);
    let header = match frag.kind {
        FragKind::Table { header, .. } => header,
        _ => None,
    };
    let rest_kind = match frag.kind {
        // The header group stays in the first part and is not repeated;
        // neither is the footer group, which stays where the flow puts it.
        FragKind::Table { .. } => FragKind::Table {
            header: None,
            footer: None,
        },
        FragKind::RowGroup => FragKind::RowGroup,
        _ => FragKind::Box,
    };
    let mut rest = Fragment::new(
        rest_kind,
        open_edge(&frag.style, TOP),
        frag.w,
        (frag.h - cut).max(0.0),
    );
    rest.x = frag.x;
    rest.node = frag.node;
    rest.brk = BreakInfo {
        before: Break::Auto,
        ..frag.brk
    };
    frag.style = open_edge(&frag.style, BOTTOM);
    frag.brk.after = Break::Auto;
    frag.h = frag.h.min(cut);

    let mut kept_header = None;
    for (index, mut child) in children.into_iter().enumerate() {
        if child.y >= cut - EPSILON {
            child.y -= cut;
            rest.children.push(child);
        } else if splittable(&child) && child.y + child.h > cut + EPSILON {
            let inner_cut = cut - child.y;
            let (above, mut below) = split(child, inner_cut);
            below.y = 0.0;
            frag.children.push(above);
            rest.children.push(below);
        } else {
            if header == Some(index) {
                kept_header = Some(frag.children.len());
            }
            frag.children.push(child);
        }
    }
    if let FragKind::Table { header, footer } = &mut frag.kind {
        *header = kept_header;
        *footer = None;
    }
    (frag, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(count: Option<u32>, width: Option<f32>, gap: f32, available: f32) -> (usize, f32) {
        let style = Style {
            column_count: count,
            column_width: width,
            column_gap_normal: false,
            gap: (0.0, gap),
            ..Style::default()
        };
        let geometry = geometry(&style, available);
        (geometry.count, geometry.width)
    }

    #[test]
    fn used_count_and_width() {
        // column-count alone divides the space left by the gaps.
        assert_eq!(columns(Some(3), None, 10.0, 320.0), (3, 100.0));
        // column-width alone is a minimum: as many columns as fit, widened.
        assert_eq!(columns(None, Some(100.0), 10.0, 320.0), (3, 100.0));
        assert_eq!(columns(None, Some(100.0), 10.0, 300.0), (2, 145.0));
        // A column wider than the container still yields one column.
        assert_eq!(columns(None, Some(500.0), 10.0, 300.0), (1, 300.0));
        // With both, column-count is a maximum.
        assert_eq!(columns(Some(2), Some(100.0), 10.0, 500.0), (2, 245.0));
        assert_eq!(columns(Some(5), Some(100.0), 10.0, 320.0), (3, 100.0));
    }

    #[test]
    fn normal_gap_is_one_em() {
        let style = Style {
            column_count: Some(2),
            font_size: 12.0,
            ..Style::default()
        };
        let geometry = geometry(&style, 212.0);
        assert_eq!((geometry.gap, geometry.width), (12.0, 100.0));
    }

    fn boxed(y: f32, h: f32, children: Vec<Fragment<'static>>) -> Fragment<'static> {
        let mut frag = Fragment::new(FragKind::Box, Rc::new(Style::default()), 100.0, h);
        frag.y = y;
        frag.children = children;
        frag
    }

    fn line(y: f32) -> Fragment<'static> {
        let mut line = Fragment::new(
            FragKind::Line { baseline: 8.0 },
            Rc::new(Style::default()),
            100.0,
            10.0,
        );
        line.y = y;
        line.brk.monolithic = true;
        line
    }

    /// A galley of `count` 10pt lines, as a paragraph laid out in a column.
    fn paragraph(count: usize) -> Fragment<'static> {
        let mut galley = boxed(
            0.0,
            count as f32 * 10.0,
            (0..count).map(|i| line(i as f32 * 10.0)).collect(),
        );
        galley.update_extents();
        galley
    }

    #[test]
    fn cuts_follow_the_pagination_rules() {
        let galley = paragraph(10);
        let cuts = column_cuts(&galley, 0.0, 50.0, MAX_COLUMNS);
        assert_eq!(cuts.starts, [50.0]);
        assert!(!cuts.overflows && !cuts.relaxed && cuts.next.is_none());
        // Stopping at two columns reports where a third would start.
        let cuts = column_cuts(&galley, 0.0, 30.0, 2);
        assert_eq!(
            (cuts.starts.as_slice(), cuts.next),
            ([30.0].as_slice(), Some(60.0))
        );
        // Cutting can resume from there.
        let cuts = column_cuts(&galley, 60.0, 30.0, 2);
        assert_eq!(
            (cuts.starts.as_slice(), cuts.next),
            ([80.0].as_slice(), None)
        );
        // One line per column breaks the default orphans and widows of 2.
        let cuts = column_cuts(&galley, 0.0, 15.0, MAX_COLUMNS);
        assert!(cuts.relaxed && !cuts.overflows);
        // No line fits in 5pt.
        assert!(column_cuts(&galley, 0.0, 5.0, MAX_COLUMNS).overflows);
    }

    #[test]
    fn balancing_finds_the_shortest_columns() {
        let galley = paragraph(10);
        let close = |actual: f32, expected: f32| (actual - expected).abs() <= 2.0 * EPSILON;
        // Ten lines in three columns: four lines tall (4 + 4 + 2).
        assert!(close(balance(&galley, 0.0, 3), 40.0));
        assert!(close(balance(&galley, 0.0, 2), 50.0));
        assert!(close(balance(&galley, 0.0, 1), 100.0));
        // The four lines left after the sixth, in two columns.
        assert!(close(balance(&galley, 60.0, 2), 20.0));
        // Three lines cannot leave two on each side of a break: they stay together.
        assert!(close(balance(&paragraph(3), 0.0, 2), 30.0));
    }

    #[test]
    fn split_moves_content_below_the_cut_to_the_top() {
        // A 5pt-padded box with four lines, inside a galley, cut after two lines.
        let inner = boxed(
            20.0,
            50.0,
            (0..4).map(|i| line(5.0 + i as f32 * 10.0)).collect(),
        );
        let galley = boxed(0.0, 70.0, vec![boxed(0.0, 20.0, vec![line(0.0)]), inner]);
        let (above, below) = split(galley, 45.0);

        assert_eq!(above.h, 45.0);
        assert_eq!(above.children.len(), 2);
        let first = &above.children[1];
        assert_eq!((first.y, first.h, first.children.len()), (20.0, 25.0, 2));

        assert_eq!(below.h, 25.0);
        let second = &below.children[0];
        assert_eq!((second.y, second.h, second.children.len()), (0.0, 25.0, 2));
        assert_eq!(second.children[0].y, 0.0);
        assert_eq!(second.children[1].y, 10.0);
    }

    #[test]
    fn split_opens_the_borders_at_the_cut() {
        let style = Style {
            border_style: [BorderStyle::Solid; 4],
            border_radius: [(Len::Abs(4.0), Len::Abs(4.0)); 4],
            ..Style::default()
        };
        let mut bordered = boxed(0.0, 40.0, vec![line(0.0), line(20.0)]);
        bordered.style = Rc::new(style);
        let (above, below) = split(boxed(0.0, 40.0, vec![bordered]), 20.0);
        let (top, bottom) = (&above.children[0].style, &below.children[0].style);
        assert!(top.border(TOP) > 0.0 && top.border(BOTTOM) == 0.0);
        assert!(bottom.border(TOP) == 0.0 && bottom.border(BOTTOM) > 0.0);
        assert_eq!(top.border_radius[2], (Len::ZERO, Len::ZERO));
        assert_eq!(bottom.border_radius[0], (Len::ZERO, Len::ZERO));
        assert_eq!(bottom.border_radius[2], (Len::Abs(4.0), Len::Abs(4.0)));
    }
}
