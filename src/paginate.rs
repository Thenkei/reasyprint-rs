//! Pagination: cutting a galley into pages.
//!
//! Layout produces one unbounded column per page-name section. A page is a
//! window `[start, end)` over that column, so breaking never moves content:
//! it only chooses where the next window starts. Break positions honor forced
//! breaks, `break-inside`/`break-before`/`break-after: avoid`, orphans and
//! widows, and fall back to progressively weaker rules rather than failing.
//!
//! # Side-by-side content
//!
//! One horizontal cut suits a column of blocks, not boxes laid out next to
//! each other: the cells of a table row or the items of a flex line break
//! between *their own* lines, which rarely align (CSS Fragmentation 3 §4:
//! such boxes are parallel fragmentation flows). Fragments whose in-flow
//! children are parallel flows carry [`BreakInfo::parallel`]; table rows are
//! recognized by their kind. Breaking inside them works as follows, still
//! without running layout again:
//!
//! * Every box the cut crosses gets its own resume position, at or above the
//!   page cut: the last break its content allows ([`Carry::start`]). What
//!   lies between that position and the cut does not fit on the page and is
//!   *carried*: the next page shows the box's content from its resume
//!   position, at the top of the page. A box that cannot be sliced (an
//!   image, an inline-block) is carried whole.
//! * The page cut is the lowest of those positions, so that the page is as
//!   full as its fullest column, like the row fragments WeasyPrint builds.
//! * Carried content pushes what follows it down. A box with room left under
//!   its content absorbs the push; otherwise the row grows on the next page,
//!   by [`Cut::growth`], from the bottom of the split boxes on
//!   ([`Cut::until`]). The page that starts at the cut records it
//!   ([`Window::shift_from`], [`Window::shift`]) and has that much less room.
//! * Splits nest (a table in a cell of a split row): each carried box is a
//!   mapping context of its own, and records the growth of a split inside it.
//! * A table nested in a carried box repeats its own header and footer: the
//!   header at the top of the box's content on the next page, which pushes
//!   that content down ([`Carry::header`]), the footer under the box's
//!   break, which the break leaves room for ([`Carry::footer`]).
//!
//! The growth that slack absorbs is only exact when the split boxes end on
//! the next page. When they run past it, the page uses the unabsorbed bound
//! ([`Cut::growth_max`]) instead, which no column can exceed, so that the
//! one limit of the next cut holds for every column.
//!
//! [`crate::pages::Assembler`] applies these records when it distributes
//! fragments over pages; nothing here mutates the galley.
//!
//! Repeated table headers and footers are not part of the flow either: the
//! page reserves their height ([`Window::inset`] at the top, a shorter limit
//! at the bottom) and the assembler draws the group again.
//!
//! [`BreakInfo::parallel`]: crate::layout::BreakInfo::parallel

use std::collections::HashMap;

use crate::diag;
use crate::layout::{EPSILON, FragKind, Fragment};
use crate::style::{BOTTOM, Break};

/// The smallest page area that is paginated, in points. Below it the page
/// margins leave no usable room.
const MIN_PAGE_HEIGHT: f32 = 1.0;

/// One page's window over a galley.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub start: f32,
    pub end: f32,
    /// The page ends at a forced break rather than where its room ran out.
    pub forced_end: bool,
    /// Vertical space reserved at the top for a repeated table header.
    pub inset: f32,
    /// Content carried over a split of side-by-side boxes pushes whatever
    /// lies at or below this galley position down by `shift` on this page.
    pub shift_from: f32,
    pub shift: f32,
}

/// A header group to repeat at the top of a page, with its absolute position.
pub struct RepeatedHeader<'f, 'a> {
    pub frag: &'f Fragment<'a>,
    pub x: f32,
    pub height: f32,
}

/// A footer group to repeat at the bottom of a page its table continues past.
pub struct RepeatedFooter<'f, 'a> {
    pub frag: &'f Fragment<'a>,
    pub x: f32,
    /// Height reserved on the page, spacing included.
    pub height: f32,
    /// Identity of the table (see [`frag_id`]).
    pub table: usize,
}

/// Identity of a fragment within one layout pass: its address. Fragments do
/// not move once a galley is complete.
pub fn frag_id(frag: &Fragment<'_>) -> usize {
    std::ptr::from_ref(frag) as usize
}

/// How one of several side-by-side boxes resumes on the page that starts at
/// a break inside their row (see the module documentation).
#[derive(Clone, Copy, Debug)]
pub struct Carry {
    /// Identity of the box (see [`frag_id`]).
    pub cell: usize,
    /// Galley position the box's content resumes from, at the top of the page.
    pub start: f32,
    /// A split nested in the box pushes what lies at or below this galley
    /// position down by `shift`.
    pub shift_from: f32,
    pub shift: f32,
    /// Extra height of the box itself when it ends above the rest of its row
    /// and its carried content needs room.
    pub grow: f32,
    /// The box cannot be sliced: all of it moves to the page.
    pub whole: bool,
    /// Height of the header a table nested in the box repeats above the
    /// content it resumes with ([`header_at`] the box at `start` finds it).
    pub header: f32,
    /// Height of the footer a table nested in the box repeats under the
    /// content it ends with on the previous page ([`footer_at`] the box at
    /// `start`).
    pub footer: f32,
}

/// What a break inside side-by-side boxes does to them.
#[derive(Default)]
pub struct Split {
    /// The boxes the break crosses.
    pub carries: Vec<Carry>,
    /// Boxes whose content loses its vertical alignment, by identity (see
    /// [`frag_id`]), with the offset it was aligned by. The fragments of a
    /// split table cell align to the top: its content moves up by that
    /// offset on every page.
    pub lifts: Vec<(usize, f32)>,
}

impl Split {
    fn mark(&self) -> (usize, usize) {
        (self.carries.len(), self.lifts.len())
    }

    /// Forgets what was recorded after `mark`: that break was not taken.
    fn rewind(&mut self, mark: (usize, usize)) {
        self.carries.truncate(mark.0);
        self.lifts.truncate(mark.1);
    }

    pub fn is_empty(&self) -> bool {
        self.carries.is_empty() && self.lifts.is_empty()
    }
}

/// One page of a galley.
pub struct Page<'f, 'a> {
    pub window: Window,
    pub header: Option<RepeatedHeader<'f, 'a>>,
    pub footer: Option<RepeatedFooter<'f, 'a>>,
    /// Side-by-side boxes split by the break this page starts at.
    pub split: Split,
}

/// Finds the page that shows a position of a galley, for a walk down its
/// fragments: the content of a box carried over a split resumes above the
/// window of its page.
pub struct PageFinder<'p, 'f, 'a> {
    pages: Vec<&'p Page<'f, 'a>>,
    /// Carried boxes by identity: `(page, resume position, whole)`.
    carried: HashMap<usize, Vec<(usize, f32, bool)>>,
    /// Resume positions of the carried boxes being walked, innermost last.
    starts: Vec<(usize, f32)>,
    lifts: HashMap<usize, f32>,
}

impl<'p, 'f, 'a> PageFinder<'p, 'f, 'a> {
    pub fn new(pages: impl Iterator<Item = &'p Page<'f, 'a>>) -> PageFinder<'p, 'f, 'a> {
        let pages: Vec<&Page<'f, 'a>> = pages.collect();
        let mut carried: HashMap<usize, Vec<(usize, f32, bool)>> = HashMap::new();
        for (index, page) in pages.iter().enumerate() {
            for carry in &page.split.carries {
                let entry = (index, carry.start, carry.whole);
                carried.entry(carry.cell).or_default().push(entry);
            }
        }
        let lifts = pages.iter().flat_map(|p| p.split.lifts.iter().copied());
        PageFinder {
            lifts: lifts.collect(),
            pages,
            carried,
            starts: Vec::new(),
        }
    }

    fn push(&mut self, frag: &Fragment<'_>, whole: bool) {
        if self.carried.is_empty() {
            return;
        }
        if let Some(carries) = self.carried.get(&frag_id(frag)) {
            let starts = carries.iter().filter(|c| c.2 == whole);
            self.starts.extend(starts.map(|c| (c.0, c.1)));
        }
    }

    /// Starts the walk of a fragment; the returned scope ends it.
    pub fn enter(&mut self, frag: &Fragment<'_>) -> usize {
        let scope = self.starts.len();
        // A box carried whole is itself on the next page.
        self.push(frag, true);
        scope
    }

    /// Moves on to the children of the fragment being walked. Returns how
    /// far above their galley position its children are shown.
    pub fn descend(&mut self, frag: &Fragment<'_>) -> f32 {
        self.push(frag, false);
        if self.lifts.is_empty() {
            return 0.0;
        }
        self.lifts.get(&frag_id(frag)).copied().unwrap_or(0.0)
    }

    pub fn leave(&mut self, scope: usize) {
        self.starts.truncate(scope);
    }

    fn start(&self, page: usize) -> f32 {
        let carried = self.starts.iter().rev().find(|s| s.0 == page);
        carried.map_or(self.pages[page].window.start, |s| s.1)
    }

    /// Index of the page showing the galley position `y`.
    pub fn page_of(&self, y: f32) -> usize {
        let position = self
            .pages
            .partition_point(|p| p.window.start <= y + EPSILON);
        let mut page = position.saturating_sub(1);
        if !self.starts.is_empty() {
            while page + 1 < self.pages.len() && self.start(page + 1) <= y + EPSILON {
                page += 1;
            }
            while page > 0 && self.start(page) > y + EPSILON {
                page -= 1;
            }
        }
        page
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

fn has_lines(frag: &Fragment<'_>) -> bool {
    in_flow(frag)
        .next()
        .is_some_and(|c| matches!(c.kind, FragKind::Line { .. }))
}

/// Side-by-side children are not a sequence of blocks: rules that walk the
/// block flow stop here.
fn is_parallel(frag: &Fragment<'_>) -> bool {
    frag.brk.parallel || matches!(frag.kind, FragKind::Row)
}

/// A forced break: where to cut, and how far the content before it extends.
/// The cut may sit inside collapsed margins below the content, which never
/// count against the page.
#[derive(Clone, Copy, Debug)]
struct Forced {
    cut: f32,
    content_end: f32,
}

/// Sorts forced breaks by position and combines the ones with no content
/// between them, such as a `break-after` followed by the next box's
/// `break-before`, or a break after a last child followed by one before its
/// parent's next sibling: they are one break (css-break-3 §3.1), not a blank
/// page. The later cut is kept, so that the margins after the break, which
/// a forced break preserves, are measured from it.
fn sort_and_combine(forced: &mut Vec<Forced>) {
    forced.sort_by(|a, b| a.cut.total_cmp(&b.cut));
    let mut combined: Vec<Forced> = Vec::with_capacity(forced.len());
    for f in forced.drain(..) {
        match combined.last_mut() {
            Some(last) if f.content_end <= last.content_end + EPSILON => *last = f,
            _ => combined.push(f),
        }
    }
    *forced = combined;
}

/// Collects forced breaks under `frag` (whose top is at `top`).
/// `content_end` tracks the bottom of the last box that takes up space.
fn forced_breaks(frag: &Fragment<'_>, top: f32, content_end: &mut f32, out: &mut Vec<Forced>) {
    // A forced break inside one of several side-by-side boxes cannot cut
    // the others: it is not honored.
    if frag.brk.monolithic || is_parallel(frag) || has_lines(frag) {
        *content_end = content_end.max(top + frag.extent);
        return;
    }
    let (outside_end, outside_breaks) = (*content_end, out.len());
    let mut previous_bottom: Option<f32> = None;
    for child in in_flow(frag) {
        let child_top = top + child.y;
        if child.brk.before == Break::Page {
            // Margins after a forced break are kept: cut above the margin,
            // but never above the previous box.
            let gap = previous_bottom.map_or(0.0, |end| (child_top - end).max(0.0));
            out.push(Forced {
                cut: child_top - gap.min(child.margin_top.max(0.0)),
                content_end: *content_end,
            });
        }
        forced_breaks(child, child_top, content_end, out);
        if child.extent > EPSILON {
            *content_end = content_end.max(child_top + child.extent);
        }
        if child.brk.after == Break::Page {
            out.push(Forced {
                cut: child_top + child.h,
                content_end: *content_end,
            });
        }
        previous_bottom = Some(child_top + child.h);
    }
    // What a box clips away below its bottom edge (`overflow`) takes no
    // room on a page and cannot force a break.
    if crate::effects::clips_vertically(frag) {
        let bottom = top + frag.extent;
        *content_end = content_end.min(outside_end.max(bottom));
        let mut kept = outside_breaks;
        for index in outside_breaks..out.len() {
            if out[index].cut <= bottom + EPSILON {
                out[kept] = out[index];
                kept += 1;
            }
        }
        out.truncate(kept);
    }
}

#[derive(Clone, Copy)]
struct Rules {
    /// Honor `avoid` values and orphans/widows.
    strict: bool,
    /// Never break inside side-by-side boxes (table rows, flex rows): a
    /// column break cuts the galley at one position for all of them.
    whole_rows: bool,
}

/// A break position, with what a split of side-by-side boxes at that
/// position costs the next page.
#[derive(Clone, Copy, Debug)]
struct Cut {
    y: f32,
    /// Height the next page needs on top of what the galley holds, from
    /// `until` on, once the room left in the split boxes is used.
    growth: f32,
    /// Upper bound of how far below its galley position any content of the
    /// split boxes lands on the next page.
    growth_max: f32,
    /// Galley position of the bottom of the split boxes.
    until: f32,
}

impl Cut {
    /// A break between boxes: nothing is carried.
    fn plain(y: f32) -> Cut {
        Cut {
            y,
            growth: 0.0,
            growth_max: 0.0,
            until: y,
        }
    }
}

fn first_descendant_avoids_before(frag: &Fragment<'_>) -> bool {
    let mut current = frag;
    loop {
        if current.brk.before == Break::Avoid {
            return true;
        }
        if current.brk.monolithic || is_parallel(current) || has_lines(current) {
            return false;
        }
        match in_flow(current).next() {
            Some(child) => current = child,
            None => return false,
        }
    }
}

fn last_descendant_avoids_after(frag: &Fragment<'_>) -> bool {
    let mut current = frag;
    loop {
        if current.brk.after == Break::Avoid {
            return true;
        }
        if current.brk.monolithic || is_parallel(current) || has_lines(current) {
            return false;
        }
        match in_flow(current).last() {
            Some(child) => current = child,
            None => return false,
        }
    }
}

/// An empty box with a height reserves space: authors use it to demand room
/// after a heading. Breaking right before it would strand what precedes.
fn is_strut(frag: &Fragment<'_>) -> bool {
    matches!(frag.kind, FragKind::Box) && frag.h > EPSILON && in_flow(frag).next().is_none()
}

fn breakable(frag: &Fragment<'_>, rules: Rules) -> bool {
    let avoided = rules.strict && frag.brk.avoid_inside;
    let whole = rules.whole_rows && is_parallel(frag);
    !frag.brk.monolithic && !avoided && !whole
}

/// Finds the last allowed break position in `(start, limit]` inside `frag`.
/// Boxes split side by side on the way are recorded in `split`, which is
/// left as it was when no break is found.
fn best_break(
    frag: &Fragment<'_>,
    top: f32,
    start: f32,
    limit: f32,
    rules: Rules,
    split: &mut Split,
) -> Option<Cut> {
    if matches!(frag.kind, FragKind::Table { .. }) {
        return table_break(frag, top, start, limit, rules, split);
    }
    if frag.brk.parallel {
        if rules.whole_rows {
            return None;
        }
        return parallel_break(frag, top, start, limit, rules, split);
    }
    if has_lines(frag) {
        return line_break(frag, top, start, limit, rules).map(Cut::plain);
    }
    // Boxes without height cannot overflow: they sit in margins, which are
    // truncated at a break.
    let kids: Vec<(f32, &Fragment<'_>)> = in_flow(frag)
        .filter(|c| c.extent > EPSILON)
        .map(|c| (top + c.y, c))
        .collect();
    let overflow = kids
        .iter()
        .position(|(t, c)| t + c.extent > limit + EPSILON)?;

    let (child_top, child) = kids[overflow];
    if child_top < limit - EPSILON
        && breakable(child, rules)
        && let Some(cut) = best_break(child, child_top, start, limit, rules, split)
    {
        return Some(cut);
    }
    for j in (1..=overflow).rev() {
        let (prev_top, prev) = kids[j - 1];
        let (cur_top, cur) = kids[j];
        let allowed = !rules.strict
            || !(last_descendant_avoids_after(prev)
                || first_descendant_avoids_before(cur)
                || is_strut(cur));
        // Everything before the break must fit; the gap up to `cur` is margin.
        if allowed && cur_top > start + EPSILON && prev_top + prev.extent <= limit + EPSILON {
            return Some(Cut::plain(cur_top));
        }
        // Otherwise look for a break inside the previous sibling.
        if breakable(prev, rules) {
            let inner_limit = limit.min(prev_top + prev.extent - EPSILON);
            if let Some(cut) = best_break(prev, prev_top, start, inner_limit, rules, split) {
                return Some(cut);
            }
        }
    }
    None
}

fn line_break(frag: &Fragment<'_>, top: f32, start: f32, limit: f32, rules: Rules) -> Option<f32> {
    let lines: Vec<f32> = in_flow(frag)
        .filter(|c| matches!(c.kind, FragKind::Line { .. }))
        .map(|c| top + c.y)
        .collect();
    let bottoms: Vec<f32> = in_flow(frag)
        .filter(|c| matches!(c.kind, FragKind::Line { .. }))
        .map(|c| top + c.y + c.h)
        .collect();
    let count = lines.len();
    let overflow = bottoms
        .iter()
        .position(|b| *b > limit + EPSILON)
        .unwrap_or(count);
    let (orphans, widows) = if rules.strict {
        (frag.style.orphans as usize, frag.style.widows as usize)
    } else {
        (1, 1)
    };
    (1..=overflow.min(count.saturating_sub(1)))
        .rev()
        .find(|&j| j >= orphans && count - j >= widows && lines[j] > start + EPSILON)
        .map(|j| lines[j])
}

/// Where the in-flow content of a box starts and ends in the galley.
fn content_span(frag: &Fragment<'_>, top: f32) -> Option<(f32, f32)> {
    if frag.brk.monolithic {
        return Some((top, top + frag.extent));
    }
    let mut span: Option<(f32, f32)> = None;
    for child in in_flow(frag).filter(|c| c.extent > EPSILON) {
        let child_top = top + child.y;
        let child_end = child_top + child.extent;
        span = Some(match span {
            None => (child_top, child_end),
            Some((first, last)) => (first.min(child_top), last.max(child_end)),
        });
    }
    span
}

/// Bottom border and padding of a box. Percentages resolve against the
/// width of the containing block, which for a cell is its own width; for
/// other boxes this is an approximation that only affects how much of the
/// room under the content counts as free.
fn bottom_inset(frag: &Fragment<'_>) -> f32 {
    frag.style.border(BOTTOM) + frag.style.padding[BOTTOM].or_zero(frag.w)
}

/// One side-by-side box that a break crosses.
struct Piece<'f, 'a> {
    top: f32,
    frag: &'f Fragment<'a>,
    /// Where its content resumes on the next page.
    start: f32,
    content_end: f32,
    /// The split nested in the box, if any.
    nested: Cut,
    whole: bool,
    /// Heights of the header and footer a table nested in the box repeats
    /// around the break (see [`Carry`]).
    header: f32,
    footer: f32,
}

/// Breaks side-by-side boxes (`(top, box)` pairs) at or before `limit`.
///
/// Without a `floor`, the cut is the lowest position reached by a box:
/// the break of one that had to be cut, the end of one that fits. With a
/// `floor`, the cut is imposed there (a boundary between rows or lines) and
/// only boxes spanning it are cut.
fn band(
    cells: &[(f32, &Fragment<'_>)],
    start: f32,
    limit: f32,
    floor: Option<f32>,
    rules: Rules,
    split: &mut Split,
) -> Option<Cut> {
    let mark = split.mark();
    let mut pieces: Vec<Piece<'_, '_>> = Vec::new();
    let mut y = floor.unwrap_or(f32::NEG_INFINITY);
    // A split must leave something of a cut box before the break; a
    // boundary between rows always does.
    let mut keeps = floor.is_some();
    for &(top, cell) in cells {
        if top >= limit - EPSILON {
            // Starts after the break: all of it is on the next page.
            continue;
        }
        // `break-inside: avoid` protects the box itself, not only its
        // content: one whose content ends before the break is not sliced
        // there like a block. (One whose content crosses the break is
        // carried to the next page below, and so is a monolithic box.)
        let unsliceable = rules.strict
            && cell.brk.avoid_inside
            && !cell.brk.monolithic
            && top + cell.h > limit + EPSILON;
        // Each fragment of a split cell aligns its content to the top: the
        // offset of `vertical-align` is taken back, here and on the pages.
        let lift = cell.brk.align_shift;
        if lift > 0.0 {
            split.lifts.push((frag_id(cell), lift));
        }
        let Some((content_top, content_end)) = content_span(cell, top - lift) else {
            if unsliceable {
                split.rewind(mark);
                return None;
            }
            continue;
        };
        if content_end <= limit + EPSILON {
            if unsliceable {
                split.rewind(mark);
                return None;
            }
            if floor.is_none() {
                y = y.max(content_end);
            }
            continue;
        }
        if content_top >= limit - EPSILON {
            // All of its content already starts on the next page.
            continue;
        }
        let mut piece = Piece {
            top,
            frag: cell,
            start: content_top,
            content_end,
            nested: Cut::plain(content_top),
            whole: cell.brk.monolithic,
            header: 0.0,
            footer: 0.0,
        };
        let inner = if breakable(cell, rules) {
            nested_break(cell, top - lift, start, limit, rules, split)
        } else {
            None
        };
        if let Some((cut, footer)) = inner {
            keeps |= cut.y > content_top + EPSILON;
            piece.start = cut.y;
            piece.nested = cut;
            piece.footer = footer;
            // A table the box resumes inside repeats its header there,
            // unless the header alone fills a page.
            piece.header = header_at(cell, 0.0, top - lift, cut.y).map_or(0.0, |h| h.height);
            if piece.header >= limit - start - EPSILON {
                piece.header = 0.0;
            }
        } else if content_top <= start + EPSILON {
            // The box started on an earlier page and cannot break here.
            if rules.strict {
                split.rewind(mark);
                return None;
            }
            // Last resort: it is sliced where the page ends.
            y = y.max(limit);
            continue;
        }
        // Otherwise all of its content moves to the next page.
        pieces.push(piece);
    }
    if pieces.is_empty() {
        // Boxes spanning a row boundary whose content ends before it are
        // sliced like any block.
        if floor.is_none() {
            split.rewind(mark);
        }
        return floor.map(Cut::plain);
    }
    if rules.strict && !keeps {
        split.rewind(mark);
        return None;
    }
    for piece in &pieces {
        // A footer repeated under the box's break takes room on this page.
        y = y.max(piece.start + piece.footer);
    }
    if y <= start + EPSILON {
        split.rewind(mark);
        return None;
    }

    let until = pieces
        .iter()
        .map(|p| p.top + p.frag.h)
        .fold(f32::NEG_INFINITY, f32::max);
    let mut growth = 0.0f32;
    let mut growth_max = 0.0f32;
    for piece in &pieces {
        let bottom = piece.top + piece.frag.h;
        // How far the box's content lands below its galley position, under
        // the header it repeats.
        let carried = y - piece.start + piece.header;
        let slack = if piece.whole {
            0.0
        } else {
            (bottom - bottom_inset(piece.frag) - piece.content_end).max(0.0)
        };
        let box_growth = (carried + piece.nested.growth - slack).max(0.0);
        growth = growth.max(bottom + box_growth - until);
        growth_max = growth_max.max(carried + piece.nested.growth_max);
        split.carries.push(Carry {
            cell: frag_id(piece.frag),
            start: piece.start,
            shift_from: piece.nested.until,
            shift: piece.nested.growth,
            grow: if bottom >= until - EPSILON {
                0.0
            } else {
                box_growth
            },
            whole: piece.whole,
            header: piece.header,
            footer: piece.footer,
        });
    }
    Some(Cut {
        y,
        growth,
        growth_max: growth_max.max(growth),
        until,
    })
}

/// Breaks one of several side-by-side boxes. When the break falls inside a
/// table nested in the box, before that table's footer, the footer is
/// repeated under the break: the break is chosen again with room for it.
/// Returns the break and the height of that footer.
fn nested_break(
    cell: &Fragment<'_>,
    top: f32,
    start: f32,
    limit: f32,
    rules: Rules,
    split: &mut Split,
) -> Option<(Cut, f32)> {
    let mark = split.mark();
    let mut cut = best_break(cell, top, start, limit, rules, split)?;
    let mut reserve = 0.0f32;
    // A footer moves the break, which may change the footer: settle in a
    // few rounds, as for the page itself.
    for _ in 0..3 {
        let wanted = footer_at(cell, 0.0, top, cut.y)
            .map_or(0.0, |f| f.height)
            .min(limit - start);
        if wanted <= reserve + EPSILON || wanted >= limit - start - EPSILON {
            break;
        }
        reserve = wanted;
        split.rewind(mark);
        match best_break(cell, top, start, limit - reserve, rules, split) {
            Some(again) => cut = again,
            None => {
                split.rewind(mark);
                return None;
            }
        }
    }
    let footer = footer_at(cell, 0.0, top, cut.y).map_or(0.0, |f| f.height);
    // Without room for it, the footer is not repeated.
    let footer = if footer <= reserve + EPSILON {
        footer
    } else {
        0.0
    };
    Some((cut, footer))
}

/// Breaks a box whose in-flow children are side by side, possibly on
/// several lines (a flex container, a grid).
fn parallel_break(
    frag: &Fragment<'_>,
    top: f32,
    start: f32,
    limit: f32,
    rules: Rules,
    split: &mut Split,
) -> Option<Cut> {
    let cells: Vec<(f32, &Fragment<'_>)> = in_flow(frag).map(|c| (top + c.y, c)).collect();
    if let Some(cut) = band(&cells, start, limit, None, rules, split) {
        return Some(cut);
    }
    // Between two lines: at the top of a box that others end before. Like
    // between blocks, the cut may lie past the limit when all that precedes
    // it fits: the gap is spacing, which a break truncates.
    let first_top = cells.iter().map(|(t, _)| *t).fold(f32::INFINITY, f32::min);
    let mut tops: Vec<f32> = cells
        .iter()
        .map(|(t, _)| *t)
        .filter(|t| *t > first_top + EPSILON && *t > start + EPSILON)
        .collect();
    tops.sort_by(|a, b| b.total_cmp(a));
    tops.dedup_by(|a, b| (*a - *b).abs() <= EPSILON);
    for y in tops {
        let mut spanning: Vec<(f32, &Fragment<'_>)> = Vec::new();
        let mut fits = true;
        for &(cell_top, cell) in &cells {
            if cell_top >= y - EPSILON {
                continue;
            }
            let bottom = cell_top + cell.extent;
            fits &= bottom <= limit + EPSILON;
            if bottom > y + EPSILON {
                spanning.push((cell_top, cell));
            }
        }
        if fits {
            return Some(Cut::plain(y));
        }
        if y <= limit + EPSILON
            && let Some(cut) = band(&spanning, start, y, Some(y), rules, split)
        {
            return Some(cut);
        }
    }
    None
}

/// A row of a table, with its position in the galley.
struct TableRow<'f, 'a> {
    top: f32,
    frag: &'f Fragment<'a>,
    /// Belongs to the repeated header.
    header: bool,
    /// Belongs to the repeated footer.
    footer: bool,
}

/// Cells of `rows` that reach below `y` (cells spanning several rows).
fn spanning_cells<'f, 'a>(rows: &[TableRow<'f, 'a>], y: f32) -> Vec<(f32, &'f Fragment<'a>)> {
    let mut cells = Vec::new();
    for row in rows {
        if row.top + row.frag.extent <= y + EPSILON {
            continue;
        }
        for cell in in_flow(row.frag) {
            let top = row.top + cell.y;
            if top + cell.h > y + EPSILON {
                cells.push((top, cell));
            }
        }
    }
    cells
}

fn table_break(
    frag: &Fragment<'_>,
    top: f32,
    start: f32,
    limit: f32,
    rules: Rules,
    split: &mut Split,
) -> Option<Cut> {
    let FragKind::Table { header, footer } = frag.kind else {
        return None;
    };
    let mut rows: Vec<TableRow<'_, '_>> = Vec::new();
    for (index, group) in frag.children.iter().enumerate() {
        if !matches!(group.kind, FragKind::RowGroup) {
            continue;
        }
        for row in &group.children {
            rows.push(TableRow {
                top: top + group.y + row.y,
                frag: row,
                header: header == Some(index),
                footer: footer == Some(index),
            });
        }
    }
    let overflow = rows
        .iter()
        .position(|r| r.top + r.frag.h > limit + EPSILON)?;

    // Inside the row that does not fit: its cells break side by side, with
    // the cells of earlier rows that span it. Repeated groups stay whole.
    let row = &rows[overflow];
    if !row.header && !row.footer && row.top < limit - EPSILON && breakable(row.frag, rules) {
        let mut cells = spanning_cells(&rows[..overflow], row.top);
        cells.extend(in_flow(row.frag).map(|c| (row.top + c.y, c)));
        if let Some(cut) = band(&cells, start, limit, None, rules, split) {
            return Some(cut);
        }
    }
    for j in (1..=overflow).rev() {
        let prev = &rows[j - 1];
        let cur = &rows[j];
        // A header alone at the bottom of a page helps nobody, and neither
        // does a footer alone at the top of the next one.
        if prev.header || cur.footer {
            continue;
        }
        let allowed = !rules.strict
            || !(prev.frag.brk.after == Break::Avoid || cur.frag.brk.before == Break::Avoid);
        if allowed && cur.top > start + EPSILON && cur.top <= limit + EPSILON {
            let spanning = spanning_cells(&rows[..j], cur.top);
            if spanning.is_empty() {
                return Some(Cut::plain(cur.top));
            }
            if rules.whole_rows {
                continue;
            }
            if let Some(cut) = band(&spanning, start, cur.top, Some(cur.top), rules, split) {
                return Some(cut);
            }
        }
    }
    None
}

/// Finds the header group to repeat when a page starts at `cut` inside a table.
pub(crate) fn header_at<'f, 'a>(
    frag: &'f Fragment<'a>,
    x: f32,
    top: f32,
    cut: f32,
) -> Option<RepeatedHeader<'f, 'a>> {
    // Tables in side-by-side boxes resume at positions of their own.
    if frag.brk.monolithic || is_parallel(frag) {
        return None;
    }
    if let FragKind::Table {
        header: Some(index),
        ..
    } = frag.kind
    {
        let group = &frag.children[index];
        let header_bottom = top + group.y + group.h;
        if cut > header_bottom + EPSILON && cut < top + frag.h - EPSILON {
            // Keep the gap that separates the header from the first row.
            let next_top = frag
                .children
                .get(index + 1)
                .map_or(header_bottom, |next| top + next.y);
            return Some(RepeatedHeader {
                frag: group,
                x: x + group.x,
                height: group.h + (next_top - header_bottom).max(0.0),
            });
        }
        return None;
    }
    for child in in_flow(frag) {
        let child_top = top + child.y;
        if child_top < cut - EPSILON
            && cut < child_top + child.h - EPSILON
            && let Some(found) = header_at(child, x + child.x, child_top, cut)
        {
            return Some(found);
        }
    }
    None
}

/// Finds the footer group to repeat when a page ends at `cut` inside a
/// table, before the footer itself.
pub(crate) fn footer_at<'f, 'a>(
    frag: &'f Fragment<'a>,
    x: f32,
    top: f32,
    cut: f32,
) -> Option<RepeatedFooter<'f, 'a>> {
    if frag.brk.monolithic || is_parallel(frag) {
        return None;
    }
    if let FragKind::Table { header, footer } = frag.kind {
        let group = &frag.children[footer?];
        let footer_top = top + group.y;
        // Only below some body content: a footer under a lone header, or
        // above the table, would be noise.
        let body_top = header
            .map(|index| &frag.children[index])
            .map_or(top, |h| top + h.y + h.h);
        if cut > body_top + EPSILON && cut < footer_top - EPSILON {
            let previous_bottom = frag.children[..footer?]
                .iter()
                .rev()
                .find(|g| matches!(g.kind, FragKind::RowGroup) && !g.children.is_empty())
                .map_or(footer_top, |g| top + g.y + g.h);
            return Some(RepeatedFooter {
                frag: group,
                x: x + group.x,
                height: group.h + (footer_top - previous_bottom).max(0.0),
                table: frag_id(frag),
            });
        }
        return None;
    }
    for child in in_flow(frag) {
        let child_top = top + child.y;
        if child_top < cut - EPSILON
            && cut < child_top + child.h - EPSILON
            && let Some(found) = footer_at(child, x + child.x, child_top, cut)
        {
            return Some(found);
        }
    }
    None
}

/// The galley as the paginator needs it for every page.
struct Galley<'f, 'a> {
    root: &'f Fragment<'a>,
    end: f32,
    /// Bottom of the last box that takes up space: the galley may end with
    /// margins and padding that hold no content, and content may overflow
    /// its end.
    content_end: f32,
    forced: Vec<Forced>,
}

/// The end of a page, with what its break carries to the next one.
struct PageEnd {
    cut: f32,
    /// The cut is a forced break.
    forced: bool,
    carried: Option<Cut>,
    split: Split,
    /// The growth applied to this page: `(shift_from, shift)`.
    shift: (f32, f32),
}

impl Galley<'_, '_> {
    /// Chooses where the page starting at `start` ends. `inset` and
    /// `reserve` are the heights taken by a repeated header and footer,
    /// `carried` is the split the page starts with.
    fn page_end(
        &self,
        start: f32,
        page_height: f32,
        inset: f32,
        reserve: f32,
        carried: Option<Cut>,
    ) -> PageEnd {
        let room = page_height - inset - reserve;
        // The room left in split boxes only absorbs carried content for
        // sure when those boxes end on this page.
        let mut absorbed = carried.is_none_or(|c| c.until - start + c.growth <= room + EPSILON);
        loop {
            let shift = match carried {
                Some(c) if absorbed => (c.until, c.growth),
                Some(c) => (f32::INFINITY, c.growth_max),
                None => (f32::INFINITY, 0.0),
            };
            // Kept in this order: the common case must round as it always did.
            let mut limit = start + page_height - inset;
            if reserve > 0.0 || shift.1 > 0.0 {
                // Always leave room for some progress.
                limit = (limit - reserve - shift.1).max(start + 1.0);
            }

            let mut split = Split::default();
            // A forced break applies when the content before it fits on this page.
            let next_forced = self
                .forced
                .iter()
                .find(|f| {
                    f.cut > start + EPSILON
                        && f.content_end <= limit + EPSILON
                        && f.cut < self.content_end - EPSILON
                })
                .filter(|f| {
                    // Only if no content overflows the page before reaching it.
                    f.cut <= limit + EPSILON || f.content_end <= limit + EPSILON
                })
                .map(|f| f.cut);
            let cut = if let Some(forced) = next_forced {
                Cut::plain(forced)
            } else if self.content_end <= limit + EPSILON {
                Cut::plain(self.end.max(self.content_end))
            } else {
                let strict = Rules {
                    strict: true,
                    whole_rows: false,
                };
                let loose = Rules {
                    strict: false,
                    whole_rows: false,
                };
                best_break(self.root, 0.0, start, limit, strict, &mut split)
                    .or_else(|| best_break(self.root, 0.0, start, limit, loose, &mut split))
                    .unwrap_or_else(|| {
                        diag::warn(
                            "content taller than a page could not be split and overflows the page",
                        );
                        Cut::plain(limit)
                    })
            };
            if let Some(c) = carried
                && absorbed
                && cut.y < c.until - EPSILON
                && c.growth_max > c.growth + EPSILON
            {
                // The split boxes do not end on this page after all.
                absorbed = false;
                continue;
            }
            let shift = if shift.0.is_infinite() && shift.1 > 0.0 {
                // The split boxes run past the page: everything that ends
                // with it does so lower.
                (cut.y, shift.1)
            } else {
                shift
            };
            let carries = cut.growth_max > 0.0 || !split.is_empty();
            return PageEnd {
                cut: cut.y,
                forced: next_forced.is_some(),
                carried: carries.then_some(cut),
                split,
                shift,
            };
        }
    }
}

/// Cuts a galley into pages. `capacity(index)` is the content height of the
/// page at that position within the galley.
#[cfg(test)]
pub fn paginate<'f, 'a>(
    root: &'f Fragment<'a>,
    capacity: impl FnMut(usize) -> f32,
) -> Vec<Page<'f, 'a>> {
    paginate_limited(root, capacity, None).0
}

/// [`paginate`], stopping once `limit` pages are cut while content is left:
/// the second value then says that the galley needs more than `limit` pages.
pub fn paginate_limited<'f, 'a>(
    root: &'f Fragment<'a>,
    mut capacity: impl FnMut(usize) -> f32,
    limit: Option<usize>,
) -> (Vec<Page<'f, 'a>>, bool) {
    let mut galley = Galley {
        root,
        end: root.h,
        content_end: 0.0,
        forced: Vec::new(),
    };
    forced_breaks(root, 0.0, &mut galley.content_end, &mut galley.forced);
    sort_and_combine(&mut galley.forced);
    let end = galley.end.max(galley.content_end);

    let mut pages: Vec<Page<'f, 'a>> = Vec::new();
    let mut start = 0.0f32;
    let mut carried: Option<Cut> = None;
    let mut split = Split::default();
    loop {
        let header = if start > EPSILON {
            header_at(root, 0.0, 0.0, start)
        } else {
            None
        };
        let available = capacity(pages.len());
        let page_height = if available >= MIN_PAGE_HEIGHT {
            available
        } else {
            // Page margins that leave no room (`margin: 1e9em`, or larger
            // than a small page) would cut the content a point at a time
            // into tens of thousands of pages. The rest of the content goes
            // on this page instead, where it overflows like any content
            // taller than its box.
            diag::warn(format!(
                "the page area is {available:.1}pt tall: the page margins leave no room \
                 for content, which is not paginated further"
            ));
            (end - start).max(MIN_PAGE_HEIGHT)
        };
        let mut inset = header.as_ref().map_or(0.0, |h| h.height);
        if inset >= page_height {
            // A header taller than the page cannot be repeated.
            inset = 0.0;
        }
        let header = if inset > 0.0 { header } else { None };
        let room = page_height - inset;

        // A footer to repeat takes room at the bottom, which moves the cut,
        // which may change the footer: settle in a few rounds.
        let mut reserve = 0.0f32;
        let mut page_end = galley.page_end(start, page_height, inset, reserve, carried);
        let mut footer = None;
        for _ in 0..3 {
            footer = if page_end.cut < end - EPSILON {
                footer_at(root, 0.0, 0.0, page_end.cut).filter(|f| f.height < room - EPSILON)
            } else {
                None
            };
            let wanted = footer.as_ref().map_or(0.0, |f| f.height);
            if wanted <= reserve + EPSILON {
                break;
            }
            reserve = wanted;
            page_end = galley.page_end(start, page_height, inset, reserve, carried);
            footer = None;
        }

        let cut = page_end.cut;
        pages.push(Page {
            window: Window {
                start,
                end: cut.max(start),
                forced_end: page_end.forced,
                inset,
                shift_from: page_end.shift.0,
                shift: page_end.shift.1,
            },
            header,
            footer,
            split: std::mem::replace(&mut split, page_end.split),
        });
        if cut >= end - EPSILON {
            break;
        }
        carried = page_end.carried;
        start = cut;
        if limit.is_some_and(|limit| pages.len() >= limit) {
            return (pages, true);
        }
        if pages.len() > 100_000 {
            diag::warn("pagination stopped after 100000 pages");
            break;
        }
    }
    (pages, false)
}

/// Where a galley is cut into the columns of a multi-column container.
pub(crate) struct ColumnCuts {
    /// Start of every column after the first, in galley coordinates.
    pub starts: Vec<f32>,
    /// Some content could not be split and overflows the bottom of its column.
    pub overflows: bool,
    /// Some break had to ignore `avoid` values or orphans and widows.
    pub relaxed: bool,
    /// Where the next column would start, when cutting stopped at
    /// `max_columns` with content left over.
    pub next: Option<f32>,
}

/// Cuts the part of a galley that starts at `from` into columns of one
/// height, with the break rules of [`paginate`]. Columns differ from pages
/// in three ways: no table header is repeated, content that cannot be split
/// is reported instead of warned about (balancing probes heights that are
/// too short on purpose), and cutting stops after `max_columns` columns.
/// The last allowed column break in `(start, limit]`. Side-by-side boxes
/// stay whole, so the break is a plain position and carries nothing.
fn column_break(root: &Fragment<'_>, start: f32, limit: f32, strict: bool) -> Option<f32> {
    let rules = Rules {
        strict,
        whole_rows: true,
    };
    let mut split = Split::default();
    let cut = best_break(root, 0.0, start, limit, rules, &mut split)?;
    debug_assert!(split.is_empty(), "column breaks never split rows");
    Some(cut.y)
}

pub(crate) fn column_cuts(
    root: &Fragment<'_>,
    from: f32,
    height: f32,
    max_columns: usize,
) -> ColumnCuts {
    let end = root.h;
    let mut forced = Vec::new();
    let mut content_end = 0.0f32;
    forced_breaks(root, 0.0, &mut content_end, &mut forced);
    sort_and_combine(&mut forced);

    let height = height.max(1.0);
    let mut cuts = ColumnCuts {
        starts: Vec::new(),
        overflows: false,
        relaxed: false,
        next: None,
    };
    let mut start = from;
    loop {
        let limit = start + height;
        let next_forced = forced
            .iter()
            .find(|f| {
                f.cut > start + EPSILON
                    && f.content_end <= limit + EPSILON
                    && f.cut < content_end - EPSILON
            })
            .map(|f| f.cut);
        let cut = if let Some(forced) = next_forced {
            forced
        } else if content_end <= limit + EPSILON {
            break;
        } else if let Some(cut) = column_break(root, start, limit, true) {
            cut
        } else {
            cuts.relaxed = true;
            column_break(root, start, limit, false).unwrap_or_else(|| {
                cuts.overflows = true;
                limit
            })
        };
        if cut >= end.max(content_end) - EPSILON {
            break;
        }
        if cuts.starts.len() + 1 >= max_columns {
            cuts.next = Some(cut);
            break;
        }
        cuts.starts.push(cut);
        start = cut;
    }
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::BreakInfo;
    use crate::style::Style;
    use std::rc::Rc;

    /// A box at `y`. Without explicit children it holds one line of text,
    /// as any real leaf box with content does.
    fn block(y: f32, h: f32, children: Vec<Fragment<'static>>) -> Fragment<'static> {
        let children = if children.is_empty() {
            vec![line(0.0, h)]
        } else {
            children
        };
        container(y, h, children)
    }

    /// An empty box with a height: a strut.
    fn strut(y: f32, h: f32) -> Fragment<'static> {
        container(y, h, Vec::new())
    }

    fn container(y: f32, h: f32, children: Vec<Fragment<'static>>) -> Fragment<'static> {
        let mut frag = Fragment::new(FragKind::Box, Rc::new(Style::default()), 100.0, h);
        frag.y = y;
        frag.children = children;
        frag
    }

    fn line(y: f32, h: f32) -> Fragment<'static> {
        let mut line = Fragment::new(
            FragKind::Line { baseline: h * 0.8 },
            Rc::new(Style::default()),
            100.0,
            h,
        );
        line.y = y;
        line.brk.monolithic = true;
        line
    }

    fn lines(y: f32, count: usize, line_height: f32) -> Fragment<'static> {
        let children = (0..count)
            .map(|i| line(i as f32 * line_height, line_height))
            .collect();
        container(y, count as f32 * line_height, children)
    }

    fn starts(root: &Fragment<'static>, page: f32) -> Vec<f32> {
        paginate(root, |_| page)
            .iter()
            .map(|page| page.window.start)
            .collect()
    }

    /// Pagination of a root whose extents are computed like layout does.
    fn starts_of(mut root: Fragment<'static>, page: f32) -> Vec<f32> {
        root.update_extents();
        starts(&root, page)
    }

    #[test]
    fn breaks_between_blocks() {
        let root = block(
            0.0,
            300.0,
            vec![
                block(0.0, 80.0, vec![]),
                block(80.0, 80.0, vec![]),
                block(160.0, 140.0, vec![]),
            ],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 160.0]);
    }

    #[test]
    fn respects_orphans_and_widows() {
        // Ten 10pt lines from y=150 on a 200pt page: five fit, widows=2 allows that.
        let root = block(
            0.0,
            250.0,
            vec![block(0.0, 150.0, vec![]), lines(150.0, 10, 10.0)],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 200.0]);
        // Only one line fits: orphans=2 pushes the whole paragraph down.
        let root = block(
            0.0,
            290.0,
            vec![block(0.0, 190.0, vec![]), lines(190.0, 10, 10.0)],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 190.0]);
        // Nine of ten lines fit: widows=2 moves one more line to the next page.
        let root = block(
            0.0,
            210.0,
            vec![block(0.0, 110.0, vec![]), lines(110.0, 10, 10.0)],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 190.0]);
    }

    #[test]
    fn avoid_after_keeps_heading_with_next_block() {
        let mut heading = block(150.0, 20.0, vec![]);
        heading.brk.after = Break::Avoid;
        let root = block(
            0.0,
            300.0,
            vec![
                block(0.0, 150.0, vec![]),
                heading,
                block(170.0, 130.0, vec![]),
            ],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 150.0]);
    }

    #[test]
    fn avoid_inside_moves_the_whole_block() {
        let mut card = block(
            120.0,
            120.0,
            vec![block(0.0, 60.0, vec![]), block(60.0, 60.0, vec![])],
        );
        card.brk.avoid_inside = true;
        let root = block(0.0, 240.0, vec![block(0.0, 120.0, vec![]), card]);
        assert_eq!(starts(&root, 200.0), vec![0.0, 120.0]);
    }

    #[test]
    fn forced_breaks_and_strut() {
        let mut chapter = block(100.0, 50.0, vec![]);
        chapter.brk.before = Break::Page;
        let root = block(0.0, 150.0, vec![block(0.0, 100.0, vec![]), chapter]);
        assert_eq!(starts(&root, 200.0), vec![0.0, 100.0]);

        // A heading whose box holds an empty 80pt strut needs 80pt of room;
        // a negative margin lets the following block overlap the strut.
        let heading = block(150.0, 100.0, vec![lines(0.0, 1, 20.0), strut(20.0, 80.0)]);
        let root = block(
            0.0,
            400.0,
            vec![
                block(0.0, 150.0, vec![]),
                heading,
                block(170.0, 230.0, vec![]),
            ],
        );
        assert_eq!(starts(&root, 200.0)[1], 150.0);
        // With enough room left the heading stays where it is.
        let heading = block(50.0, 100.0, vec![lines(0.0, 1, 20.0), strut(20.0, 80.0)]);
        let body = block(
            70.0,
            330.0,
            vec![block(0.0, 100.0, vec![]), block(100.0, 230.0, vec![])],
        );
        let root = block(0.0, 400.0, vec![block(0.0, 50.0, vec![]), heading, body]);
        assert_eq!(starts(&root, 200.0)[1], 170.0);
    }

    #[test]
    fn margins_do_not_overflow_a_page() {
        // An empty box with `break-after: page` sitting in a margin below the
        // page bottom must not push the box before it to the next page.
        let mut breaker = strut(205.0, 0.0);
        breaker.brk.after = Break::Page;
        let root = block(
            0.0,
            300.0,
            vec![
                block(0.0, 195.0, vec![]),
                breaker,
                block(205.0, 95.0, vec![]),
            ],
        );
        assert_eq!(starts(&root, 200.0), vec![0.0, 205.0]);
        // Trailing space after the last box does not create an empty page.
        let root = block(0.0, 230.0, vec![block(0.0, 195.0, vec![])]);
        assert_eq!(starts(&root, 200.0), vec![0.0]);
    }

    #[test]
    fn overflowing_strut_reserves_space() {
        // A section starting with a 150pt guard pulled back by a negative
        // margin: its box is short, but the guard must fit on the page.
        let mut guard = strut(0.0, 150.0);
        guard.brk.avoid_inside = true;
        guard.brk.after = Break::Avoid;
        let section = container(100.0, 40.0, vec![guard, block(0.0, 40.0, vec![])]);
        let root = container(0.0, 140.0, vec![block(0.0, 100.0, vec![]), section]);
        assert_eq!(starts_of(root, 200.0), vec![0.0, 100.0]);
        // With a shorter guard everything stays on one page.
        let guard = strut(0.0, 90.0);
        let section = container(100.0, 40.0, vec![guard, block(0.0, 40.0, vec![])]);
        let root = container(0.0, 140.0, vec![block(0.0, 100.0, vec![]), section]);
        assert_eq!(starts_of(root, 200.0), vec![0.0]);
    }

    /// A box whose children are side by side.
    fn parallel(y: f32, h: f32, children: Vec<Fragment<'static>>) -> Fragment<'static> {
        let mut frag = container(y, h, children);
        frag.brk.parallel = true;
        frag
    }

    #[test]
    fn side_by_side_boxes_break_at_their_own_lines() {
        // Twenty 20pt lines next to ten 32pt lines, on 100pt pages: the
        // first column fills the page, the second resumes 4pt above the cut.
        let row = parallel(0.0, 400.0, vec![lines(0.0, 20, 20.0), lines(0.0, 10, 32.0)]);
        let root = container(0.0, 400.0, vec![row]);
        let pages = paginate(&root, |_| 100.0);
        let ends: Vec<f32> = pages.iter().map(|p| p.window.end).collect();
        assert_eq!(ends, vec![100.0, 192.0, 280.0, 340.0, 400.0]);
        // Where each column resumes on the pages after the first.
        let resumes = |column: usize| -> Vec<f32> {
            pages[1..]
                .iter()
                .filter_map(|p| p.split.carries.get(column).map(|c| c.start))
                .collect()
        };
        assert_eq!(resumes(0), vec![100.0, 180.0, 280.0, 340.0]);
        assert_eq!(resumes(1), vec![96.0, 192.0, 256.0]);
        // The row runs past the second page, which therefore plans for the
        // 4pt carried into it and ends 8pt early.
        assert_eq!(pages[1].window.shift, 4.0);
        // No column ever gets more than a page can hold.
        for column in 0..2 {
            let mut start = 0.0;
            for (page, resume) in pages.iter().zip(resumes(column)) {
                assert!(page.window.end - start <= 100.0, "column {column}");
                start = resume;
            }
        }
    }

    #[test]
    fn carried_content_makes_the_row_grow_when_it_has_no_room() {
        // Two columns of the same height on different grids: the 4pt the
        // second carries over have nowhere to go but under the row.
        let two_columns = || parallel(0.0, 160.0, vec![lines(0.0, 8, 20.0), lines(0.0, 5, 32.0)]);
        let row = two_columns();
        let root = container(0.0, 196.0, vec![row, block(160.0, 36.0, vec![])]);
        let pages = paginate(&root, |_| 100.0);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].window.end, 100.0);
        let window = pages[1].window;
        assert_eq!((window.shift_from, window.shift), (160.0, 4.0));
        // The second page is full: 60pt of row, the 4pt and a 36pt block.
        // A taller block no longer fits, although the galley has only
        // 100pt left after the cut.
        let root = container(0.0, 200.0, vec![two_columns(), block(160.0, 40.0, vec![])]);
        let pages = paginate(&root, |_| 100.0);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[2].window.start, 160.0);
    }

    #[test]
    fn a_multi_line_container_breaks_between_its_lines() {
        // Two lines of two boxes with a 10pt gap; the second line does not
        // fit and none of its boxes can be split.
        let boxes = vec![
            block(0.0, 100.0, vec![]),
            block(0.0, 80.0, vec![]),
            block(110.0, 100.0, vec![]),
            block(110.0, 60.0, vec![]),
        ];
        let root = container(0.0, 210.0, vec![parallel(0.0, 210.0, boxes)]);
        let pages = paginate(&root, |_| 200.0);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[1].window.start, 110.0);
        assert!(pages[1].split.is_empty(), "nothing is carried");
    }

    #[test]
    fn an_unbreakable_box_is_carried_whole() {
        let mut picture = strut(0.0, 150.0);
        picture.brk.monolithic = true;
        let row = parallel(100.0, 200.0, vec![lines(0.0, 10, 20.0), picture]);
        let root = container(0.0, 300.0, vec![block(0.0, 100.0, vec![]), row]);
        let pages = paginate(&root, |_| 200.0);
        assert_eq!(pages[0].window.end, 200.0);
        let carry = pages[1].split.carries[1];
        assert!(carry.whole);
        assert_eq!(carry.start, 100.0);
        // The picture ends 50pt above the row, and is shown 100pt lower.
        assert_eq!(pages[1].window.shift, 50.0);
    }

    #[test]
    fn oversized_content_still_progresses() {
        let mut tall = strut(0.0, 500.0);
        tall.brk = BreakInfo {
            monolithic: true,
            ..BreakInfo::default()
        };
        let root = block(0.0, 500.0, vec![tall]);
        let pages = starts(&root, 200.0);
        assert_eq!(pages, vec![0.0, 200.0, 400.0]);
    }
}
