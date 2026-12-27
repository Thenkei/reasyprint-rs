//! Page assembly: distributing galley fragments over page windows, and
//! building the page-level boxes (margin boxes, running and fixed elements).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::boxes::{BoxKind, BoxNode, TextPart};
use crate::css::cascade::PageStyle;
use crate::css::sheet::MarginBox;
use crate::diag;
use crate::dom::NodeId;
use crate::effects::{self, Matrix};
use crate::layout::{Constraint, Ctx, EPSILON, Edges, FragKind, Fragment, WidthMode};
use crate::paginate::{
    Carry, RepeatedFooter, RepeatedHeader, Split, Window, footer_at, frag_id, header_at,
};
use crate::paint::Slice;
use crate::style::*;

/// What an entry of a page's paint list asks for.
///
/// A page is a flat list in paint order, so the effects that apply to a box
/// together with its descendants (`transform`, `opacity`, `overflow`) are
/// expressed as brackets around their entries. Brackets nest and are
/// balanced on every page; the painter resolves their geometry from the
/// entry's fragment, position and slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Paint the fragment itself (not its descendants).
    Paint,
    /// Open the group of the fragment's `transform` and `opacity`, which
    /// holds its own painting and its descendants'.
    Enter,
    /// Open the clip that the fragment's `overflow` applies to its
    /// descendants, after its own painting.
    Clip,
    /// Close the innermost open `Enter` or `Clip`.
    Leave,
}

/// A fragment (or one slice of it) placed on a page, in page coordinates.
pub struct Placed<'f, 'a> {
    pub frag: &'f Fragment<'a>,
    pub x: f32,
    pub y: f32,
    pub slice: Slice,
    pub mark: Mark,
}

/// Appends a whole subtree to a page's paint list, with the brackets of its effects.
fn place_subtree<'f, 'a>(out: &mut Vec<Placed<'f, 'a>>, frag: &'f Fragment<'a>, x: f32, y: f32) {
    if matches!(
        frag.kind,
        FragKind::Placeholder(_) | FragKind::Empty | FragKind::RunningAnchor(_)
    ) {
        return;
    }
    let slice = Slice::whole(frag.h);
    let entry = |mark| Placed {
        frag,
        x,
        y,
        slice,
        mark,
    };
    let (group, clip) = (effects::has_group(frag), effects::has_clip(frag));
    if group {
        out.push(entry(Mark::Enter));
    }
    out.push(entry(Mark::Paint));
    if clip {
        out.push(entry(Mark::Clip));
    }
    for child in &frag.children {
        place_subtree(out, child, x + child.x, y + child.y);
    }
    if clip {
        out.push(entry(Mark::Leave));
    }
    if group {
        out.push(entry(Mark::Leave));
    }
}

/// The paint groups open around the fragment being placed.
#[derive(Default)]
pub struct Groups {
    /// First and last slot of each enclosing box that clips vertically.
    /// What such a box holds beyond its own pages is clipped away entirely.
    clips: Vec<(usize, usize)>,
    /// Product of the enclosing transforms, from layout position to where
    /// the content is painted on the page.
    transforms: Vec<Matrix>,
}

/// A link area on a page.
pub struct LinkArea {
    pub page: usize,
    pub rect: (f32, f32, f32, f32),
    pub node: NodeId,
}

pub struct Bookmark {
    pub level: u8,
    pub node: NodeId,
    pub page: usize,
    pub y: f32,
}

/// What assembling the flow content learned about the document.
#[derive(Default)]
pub struct Collected {
    /// First position of each element: page index and page coordinates.
    pub positions: HashMap<NodeId, (usize, f32, f32)>,
    /// `string-set` assignments in document order, per page.
    pub strings: Vec<Vec<(String, String)>>,
    /// Running elements anchored on each page.
    pub running: Vec<Vec<usize>>,
    pub links: Vec<LinkArea>,
    pub bookmarks: Vec<Bookmark>,
    bookmarked: HashSet<NodeId>,
}

impl Collected {
    pub fn new(page_count: usize) -> Collected {
        Collected {
            strings: vec![Vec::new(); page_count],
            running: vec![Vec::new(); page_count],
            ..Collected::default()
        }
    }
}

/// One page of one section, as the assembler needs it.
pub struct PageSlot<'x> {
    /// Global page index.
    pub index: usize,
    pub window: Window,
    /// Page coordinates of the content area's top-left corner.
    pub origin: (f32, f32),
    /// Side-by-side boxes split by the break the page starts at.
    pub split: &'x Split,
    /// A table footer repeated at the bottom of the page: the identity of
    /// its table and the height it takes.
    pub footer: Option<(usize, f32)>,
}

/// How galley positions map to one page for the content of a box carried
/// over a split of side-by-side boxes (see [`crate::paginate`]): the content
/// resumes at `start` rather than at the page's window, `shift` below the
/// top of the page, and a split nested in the box pushes what lies at or
/// below `shift_from` down by `bump`.
#[derive(Clone, Copy)]
struct Local {
    slot: usize,
    start: f32,
    shift: f32,
    shift_from: f32,
    bump: f32,
}

pub struct Assembler<'x, 'f, 'a> {
    slots: &'x [PageSlot<'x>],
    placed: &'x mut Vec<Vec<Placed<'f, 'a>>>,
    collected: &'x mut Collected,
    strings: &'x HashMap<NodeId, Vec<(String, String)>>,
    link_nodes: &'x HashSet<NodeId>,
    /// Also place undecorated element boxes, so the layout trace sees them.
    trace: bool,
    /// Every page maps positions by its window alone: nothing is carried
    /// over a split and no footer is repeated. The common case, kept on the
    /// arithmetic it always had.
    plain: bool,
    /// Carried boxes by identity, with the slot each record applies to.
    carried: HashMap<usize, Vec<(usize, Carry)>>,
    /// Cells whose content is shown above its galley position, by identity.
    lifts: HashMap<usize, f32>,
    /// Mapping contexts of the carried boxes being assigned, innermost last.
    locals: Vec<Local>,
    /// Depth of nesting inside tables whose footer is repeated.
    footer_depth: u32,
    /// The paint groups open around the fragment being placed.
    groups: Groups,
}

impl<'x, 'f, 'a> Assembler<'x, 'f, 'a> {
    pub fn new(
        slots: &'x [PageSlot<'x>],
        placed: &'x mut Vec<Vec<Placed<'f, 'a>>>,
        collected: &'x mut Collected,
        strings: &'x HashMap<NodeId, Vec<(String, String)>>,
        link_nodes: &'x HashSet<NodeId>,
        trace: bool,
    ) -> Assembler<'x, 'f, 'a> {
        let mut carried: HashMap<usize, Vec<(usize, Carry)>> = HashMap::new();
        let mut lifts: HashMap<usize, f32> = HashMap::new();
        let mut plain = true;
        for (slot, page) in slots.iter().enumerate() {
            plain &= page.split.is_empty() && page.window.shift == 0.0 && page.footer.is_none();
            for carry in &page.split.carries {
                carried.entry(carry.cell).or_default().push((slot, *carry));
            }
            lifts.extend(page.split.lifts.iter().copied());
        }
        Assembler {
            slots,
            placed,
            collected,
            strings,
            link_nodes,
            trace,
            plain,
            carried,
            lifts,
            locals: Vec::new(),
            footer_depth: 0,
            groups: Groups::default(),
        }
    }

    /// The mapping in force on a page: that of the innermost carried box
    /// being assigned, else the page's own.
    fn context(&self, slot: usize) -> Local {
        if let Some(local) = self.locals.iter().rev().find(|l| l.slot == slot) {
            return *local;
        }
        let window = &self.slots[slot].window;
        Local {
            slot,
            start: window.start,
            shift: 0.0,
            shift_from: window.shift_from,
            bump: window.shift,
        }
    }

    /// Index (within the section) of the page that shows the position `y`.
    fn slot_of(&self, y: f32) -> usize {
        let position = self
            .slots
            .partition_point(|slot| slot.window.start <= y + EPSILON);
        let mut slot = position.saturating_sub(1);
        if !self.locals.is_empty() {
            // A carried box resumes above the page's window.
            while slot + 1 < self.slots.len() && self.context(slot + 1).start <= y + EPSILON {
                slot += 1;
            }
            while slot > 0 && self.context(slot).start > y + EPSILON {
                slot -= 1;
            }
        }
        slot
    }

    fn page_y(&self, slot: usize, y: f32) -> f32 {
        let s = &self.slots[slot];
        if self.plain {
            return s.origin.1 + s.window.inset + (y - s.window.start);
        }
        let context = self.context(slot);
        let bump = if y >= context.shift_from - EPSILON {
            context.bump
        } else {
            0.0
        };
        s.origin.1 + s.window.inset + context.shift + (y - context.start) + bump
    }

    fn note(&mut self, frag: &'f Fragment<'a>, page: usize, x: f32, y: f32) {
        let Some(node) = frag.node else { return };
        if !matches!(
            frag.kind,
            FragKind::Box
                | FragKind::Table { .. }
                | FragKind::InlineBox { .. }
                | FragKind::RowGroup
                | FragKind::Row
        ) {
            return;
        }
        // Links and anchors follow the box to where it is painted: the
        // bounding box of the transformed border box.
        let (x, y, w, h) = match self.groups.transforms.last() {
            Some(matrix) => effects::map_rect(matrix, (x, y, frag.w, frag.h)),
            None => (x, y, frag.w, frag.h),
        };
        if self.link_nodes.contains(&node) && frag.w > 0.0 && frag.h > 0.0 {
            self.collected.links.push(LinkArea {
                page,
                rect: (x, y, w, h),
                node,
            });
        }
        if self.collected.positions.contains_key(&node) {
            return;
        }
        self.collected.positions.insert(node, (page, x, y));
        if let Some(assignments) = self.strings.get(&node) {
            self.collected.strings[page].extend(assignments.iter().cloned());
        }
        if let (Some(level), true) = (
            frag.style.bookmark_level,
            matches!(frag.kind, FragKind::Box),
        ) && self.collected.bookmarked.insert(node)
        {
            self.collected.bookmarks.push(Bookmark {
                level,
                node,
                page,
                y,
            });
        }
    }

    /// Places a whole subtree on one page at the given page coordinates.
    pub fn place_tree(&mut self, frag: &'f Fragment<'a>, x: f32, y: f32, slot: usize) {
        let page = self.slots[slot].index;
        match frag.kind {
            FragKind::Placeholder(_) | FragKind::Empty => return,
            FragKind::RunningAnchor(index) => {
                self.collected.running[page].push(index);
                return;
            }
            _ => {}
        }
        let slice = Slice::whole(frag.h);
        let (group, clip) = (effects::has_group(frag), effects::has_clip(frag));
        let transform = if effects::is_transformed(frag) {
            effects::transform_matrix(&frag.style, x, y, frag.w, frag.h)
        } else {
            None
        };
        if let Some(matrix) = transform {
            let matrix = match self.groups.transforms.last() {
                Some(outer) => effects::concat(outer, &matrix),
                None => matrix,
            };
            self.groups.transforms.push(matrix);
        }
        self.note(frag, page, x, y);
        if group {
            self.emit(slot, frag, x, y, slice, Mark::Enter);
        }
        self.emit(slot, frag, x, y, slice, Mark::Paint);
        if clip {
            self.emit(slot, frag, x, y, slice, Mark::Clip);
            if frag.style.clips().1 {
                self.groups.clips.push((slot, slot));
            }
        }
        for child in &frag.children {
            self.place_tree(child, x + child.x, y + child.y, slot);
        }
        if clip {
            if frag.style.clips().1 {
                self.groups.clips.pop();
            }
            self.emit(slot, frag, x, y, slice, Mark::Leave);
        }
        if group {
            self.emit(slot, frag, x, y, slice, Mark::Leave);
        }
        if transform.is_some() {
            self.groups.transforms.pop();
        }
    }

    /// Adds an entry to the paint list of a slot's page, unless an enclosing
    /// box clips vertically and has no part on that page.
    fn emit(
        &mut self,
        slot: usize,
        frag: &'f Fragment<'a>,
        x: f32,
        y: f32,
        slice: Slice,
        mark: Mark,
    ) {
        let clips = &self.groups.clips;
        if clips
            .iter()
            .any(|&(first, last)| slot < first || slot > last)
        {
            return;
        }
        let page = self.slots[slot].index;
        self.placed[page].push(Placed {
            frag,
            x,
            y,
            slice,
            mark,
        });
    }

    /// Distributes a galley fragment at galley position `(gx, gy)`.
    pub fn assign(&mut self, frag: &'f Fragment<'a>, gx: f32, gy: f32) {
        if self.plain {
            return self.assign_box(frag, gx, gy, &[]);
        }
        let Some(carries) = self.carried.get(&frag_id(frag)).cloned() else {
            return self.assign_box(frag, gx, gy, &[]);
        };
        // A box that cannot be sliced moves to the next page whole: the
        // mapping applies to the box itself, not to its content only.
        let depth = self.locals.len();
        for (slot, carry) in carries.iter().filter(|(_, c)| c.whole) {
            self.push_local(*slot, carry);
        }
        self.assign_box(frag, gx, gy, &carries);
        self.locals.truncate(depth);
    }

    /// Whether a fragment at `gy`, on the page `slot`, lies on that page
    /// with all its descendants, at the positions the galley gives them.
    fn on_one_page(&self, frag: &Fragment<'a>, gy: f32, slot: usize) -> bool {
        let end = gy + frag.h.max(frag.extent);
        if self.slot_of((end - 2.0 * EPSILON).max(gy)) != slot {
            return false;
        }
        if self.plain {
            return true;
        }
        // Carried content must not push part of it down.
        let context = self.context(slot);
        context.bump == 0.0
            || context.shift_from > end + EPSILON
            || context.shift_from <= gy + EPSILON
    }

    fn push_local(&mut self, slot: usize, carry: &Carry) {
        // The content resumes where the page starts for what encloses the
        // box, under the header a table nested in it repeats.
        let shift = self.context(slot).shift + carry.header;
        self.locals.push(Local {
            slot,
            start: carry.start,
            shift,
            shift_from: carry.shift_from,
            bump: carry.shift,
        });
    }

    /// Distributes a fragment; `carries` are the splits its content resumes
    /// from, by slot.
    fn assign_box(&mut self, frag: &'f Fragment<'a>, gx: f32, gy: f32, carries: &[(usize, Carry)]) {
        let breakable = !frag.brk.monolithic
            && matches!(
                frag.kind,
                FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row
            );
        if !breakable {
            let slot = self.slot_of(gy);
            let x = self.slots[slot].origin.0 + gx;
            let y = self.page_y(slot, gy);
            self.place_tree(frag, x, y, slot);
            return;
        }

        let first = self.slot_of(gy);
        if frag.brk.cohesive && self.on_one_page(frag, gy, first) {
            let x = self.slots[first].origin.0 + gx;
            let y = self.page_y(first, gy);
            self.place_tree(frag, x, y, first);
            return;
        }
        let last = self
            .slot_of((gy + frag.h - 2.0 * EPSILON).max(gy))
            .max(first);
        let decorated = (frag.style.has_decoration() && frag.style.visible)
            || (self.trace && frag.node.is_some());
        // A box split across pages opens its groups on each of them.
        let (group, clip) = (effects::has_group(frag), effects::has_clip(frag));
        let clips_vertically = clip && frag.style.clips().1;
        for slot in first..=last {
            let window = self.slots[slot].window;
            // The box's own edges follow the mapping of what encloses it.
            let (start, end) = if self.locals.is_empty() {
                (window.start, window.end)
            } else {
                let end = if slot < last {
                    self.context(slot + 1).start
                } else {
                    window.end
                };
                (self.context(slot).start, end)
            };
            let top = if slot == first { gy } else { gy.max(start) };
            let bottom = if slot == last {
                gy + frag.h
            } else {
                (gy + frag.h).min(end)
            };
            let x = self.slots[slot].origin.0 + gx;
            let y = self.page_y(slot, top);
            if slot == first {
                let page = self.slots[slot].index;
                self.note(frag, page, x, y);
            }
            if !(decorated || group || clip) {
                continue;
            }
            let mut height = (bottom - top).max(0.0);
            if !self.plain {
                // Carried content may have pushed the bottom edge down.
                height = (self.page_y(slot, bottom) - y).max(0.0);
                if slot == last
                    && let Some((_, carry)) = carries.iter().find(|(s, _)| *s == slot)
                {
                    height += carry.grow;
                }
                // The table and what contains it extend over the footer
                // repeated under the rows of this page.
                if slot < last
                    && self.footer_depth == 0
                    && let Some((_, reserved)) = self.slots[slot].footer
                {
                    height += reserved;
                }
            }
            let slice = Slice {
                offset: top - gy,
                height,
                first: slot == first,
                last: slot == last,
            };
            if group {
                self.emit(slot, frag, x, y, slice, Mark::Enter);
            }
            if decorated {
                self.emit(slot, frag, x, y, slice, Mark::Paint);
            }
            if clip {
                self.emit(slot, frag, x, y, slice, Mark::Clip);
            }
        }
        if clips_vertically {
            self.groups.clips.push((first, last));
        }

        // The content of a carried box follows a mapping of its own.
        let depth = self.locals.len();
        for (slot, carry) in carries.iter().filter(|(_, c)| !c.whole) {
            self.push_local(*slot, carry);
        }
        let id = frag_id(frag);
        // A table nested in the box repeats its header above the content
        // the box resumes with, in the room the mapping leaves for it.
        let repeats = carries
            .iter()
            .any(|(_, c)| !c.whole && (c.header > 0.0 || c.footer > 0.0));
        let content_top = gy - self.lifts.get(&id).copied().unwrap_or(0.0);
        if repeats {
            for (slot, carry) in carries.iter().filter(|(_, c)| !c.whole && c.header > 0.0) {
                if let Some(header) = header_at(frag, gx, content_top, carry.start) {
                    let x = self.slots[*slot].origin.0 + header.x;
                    let y = self.page_y(*slot, carry.start) - carry.header;
                    let page = self.slots[*slot].index;
                    place_subtree(&mut self.placed[page], header.frag, x, y);
                }
            }
        }
        let footed = !self.plain
            && self.slots[first..=last]
                .iter()
                .any(|s| s.footer.is_some_and(|(table, _)| table == id));
        if footed {
            self.footer_depth += 1;
        }
        // The content of a split cell aligns to the top on every page.
        let lift = if self.lifts.is_empty() {
            0.0
        } else {
            self.lifts.get(&id).copied().unwrap_or(0.0)
        };
        for child in &frag.children {
            let (cx, mut cy) = (gx + child.x, gy + child.y);
            if lift > 0.0 {
                cy -= lift;
            }
            if child.brk.out_of_flow {
                // Out-of-flow boxes stay on a page their container occupies.
                let slot = self.slot_of(cy).clamp(first, last);
                let x = self.slots[slot].origin.0 + cx;
                let y = self.page_y(slot, cy);
                self.place_tree(child, x, y, slot);
            } else {
                self.assign(child, cx, cy);
            }
        }
        // Footers go after the content they end, under the break of the
        // previous page: there the box's content stops at the carry's start.
        if repeats {
            for (slot, carry) in carries.iter().filter(|(_, c)| !c.whole && c.footer > 0.0) {
                let Some(previous) = slot.checked_sub(1) else {
                    continue;
                };
                if let Some(footer) = footer_at(frag, gx, content_top, carry.start) {
                    let x = self.slots[previous].origin.0 + footer.x;
                    let y = self.page_y(previous, carry.start);
                    let page = self.slots[previous].index;
                    place_subtree(&mut self.placed[page], footer.frag, x, y);
                }
            }
        }
        if clips_vertically {
            self.groups.clips.pop();
        }
        if group || clip {
            let slice = Slice::whole(frag.h);
            for slot in first..=last {
                if clip {
                    self.emit(slot, frag, 0.0, 0.0, slice, Mark::Leave);
                }
                if group {
                    self.emit(slot, frag, 0.0, 0.0, slice, Mark::Leave);
                }
            }
        }
        if footed {
            self.footer_depth -= 1;
        }
        self.locals.truncate(depth);
    }

    /// Places a repeated table header at the top of a page.
    pub fn place_header(&mut self, header: &RepeatedHeader<'f, 'a>, slot: usize) {
        let (ox, oy) = self.slots[slot].origin;
        let page = self.slots[slot].index;
        // Bypass `note`: the header's elements already have a position.
        place_subtree(&mut self.placed[page], header.frag, ox + header.x, oy);
    }

    /// Places a repeated table footer under the last row of a page.
    pub fn place_footer(&mut self, footer: &RepeatedFooter<'f, 'a>, slot: usize) {
        let s = &self.slots[slot];
        let (ox, page) = (s.origin.0, s.index);
        let y = self.page_y(slot, s.window.end);
        place_subtree(&mut self.placed[page], footer.frag, ox + footer.x, y);
    }
}

// ---------------------------------------------------------------------------
// Margin boxes
// ---------------------------------------------------------------------------

/// The content a margin box displays on one page.
pub enum MarginContent {
    Text(Vec<TextPart>),
    /// Index of a running element.
    Running(usize),
}

pub struct MarginSpec {
    pub kind: MarginBox,
    /// A block box styled as the margin box, holding its text (if any).
    pub node: BoxNode,
    pub running: Option<usize>,
}

/// Resolves the `content` of a margin box for a page.
pub fn margin_content(
    style: &Style,
    strings: &HashMap<String, String>,
    running: &HashMap<String, usize>,
) -> Option<MarginContent> {
    let Content::Items(items) = &style.content else {
        return None;
    };
    let mut parts: Vec<TextPart> = Vec::new();
    for item in items.iter() {
        match item {
            ContentItem::Text(text) => parts.push(TextPart::Lit(text.clone())),
            ContentItem::Counter(name, counter_style) => match name.as_str() {
                "page" => parts.push(TextPart::Page(*counter_style)),
                "pages" => parts.push(TextPart::Pages(*counter_style)),
                other => diag::warn(format!(
                    "counter({other}) is not available in page margin boxes"
                )),
            },
            ContentItem::NamedString(name) => {
                parts.push(TextPart::Lit(
                    strings.get(name).cloned().unwrap_or_default(),
                ));
            }
            ContentItem::Element(name) => {
                // A running element replaces the whole content.
                return running
                    .get(name)
                    .map(|index| MarginContent::Running(*index));
            }
            ContentItem::TargetCounter(TargetRef::Url(url), counter, counter_style)
                if counter == "page" =>
            {
                if let Some(id) = url.strip_prefix('#') {
                    parts.push(TextPart::TargetPage(id.to_string(), *counter_style));
                }
            }
            _ => diag::warn("unsupported content item in a page margin box"),
        }
    }
    Some(MarginContent::Text(parts))
}

/// Builds the box for a margin box with the given content.
pub fn margin_spec(kind: MarginBox, style: &Rc<Style>, content: MarginContent) -> MarginSpec {
    let (children, running) = match content {
        MarginContent::Text(parts) => {
            let empty = parts
                .iter()
                .all(|p| matches!(p, TextPart::Lit(t) if t.is_empty()));
            let children = if empty {
                Vec::new()
            } else {
                vec![BoxNode::new(
                    style.clone(),
                    BoxKind::Text(parts),
                    Vec::new(),
                    None,
                )]
            };
            (children, None)
        }
        MarginContent::Running(index) => (Vec::new(), Some(index)),
    };
    MarginSpec {
        kind,
        node: BoxNode::new(style.clone(), BoxKind::Block, children, None),
        running,
    }
}

/// Distributes `available` between two boxes following the "flex-fit" rule
/// of CSS Paged Media: by max-content when everything fits, otherwise by
/// what remains above min-content.
fn flex_fit(a: (f32, f32), b: (f32, f32), available: f32) -> (f32, f32) {
    let (a_min, a_max) = a;
    let (b_min, b_max) = b;
    if a_max + b_max <= available {
        let total = a_max + b_max;
        if total <= 0.0 {
            return (available / 2.0, available / 2.0);
        }
        let extra = available - total;
        (a_max + extra * a_max / total, b_max + extra * b_max / total)
    } else if a_min + b_min <= available {
        let spread = (a_max - a_min) + (b_max - b_min);
        let extra = available - a_min - b_min;
        if spread <= 0.0 {
            return (a_min + extra / 2.0, b_min + extra / 2.0);
        }
        (
            a_min + extra * (a_max - a_min) / spread,
            b_min + extra * (b_max - b_min) / spread,
        )
    } else {
        let total = a_min + b_min;
        if total <= 0.0 {
            return (available / 2.0, available / 2.0);
        }
        (available * a_min / total, available * b_min / total)
    }
}

/// Outer sizes `(min, max)` along the variable axis; a specified width pins both.
fn outer_sizes<'a>(
    ctx: &Ctx<'a, '_>,
    spec: &'a MarginSpec,
    running: &'a [crate::boxes::RunningElement],
) -> (f32, f32) {
    let (mut min, mut max) = ctx.intrinsic_outer(&spec.node);
    if let (Some(index), true) = (spec.running, spec.node.style.width.is_auto()) {
        let (rmin, rmax) = ctx.intrinsic_outer(&running[index].root);
        min += rmin;
        max += rmax;
    }
    (min, max)
}

/// Resolves the widths of the start, center and end boxes of one page edge.
/// Returns `(offset, size)` for each generated box.
fn distribute(
    sizes: [Option<(f32, f32)>; 3],
    fixed: [bool; 3],
    available: f32,
) -> [Option<(f32, f32)>; 3] {
    let [start, center, end] = sizes;
    let mut out = [None, None, None];
    if let Some(center_size) = center {
        let side = |s: Option<(f32, f32)>| s.unwrap_or((0.0, 0.0));
        let (a, c) = (side(start), side(end));
        let center_w = if fixed[1] {
            center_size.1
        } else {
            let sides = (2.0 * a.0.max(c.0), 2.0 * a.1.max(c.1));
            flex_fit(center_size, sides, available).0.min(available)
        };
        let side_w = ((available - center_w) / 2.0).max(0.0);
        out[1] = Some(((available - center_w) / 2.0, center_w));
        if let Some(s) = start {
            let w = if fixed[0] { s.1 } else { side_w };
            out[0] = Some((0.0, w));
        }
        if let Some(e) = end {
            let w = if fixed[2] { e.1 } else { side_w };
            out[2] = Some((available - w, w));
        }
        return out;
    }
    match (start, end) {
        (Some(s), Some(e)) => {
            let (sw, ew) = match (fixed[0], fixed[2]) {
                (true, true) => (s.1, e.1),
                (true, false) => (s.1, (available - s.1).max(0.0)),
                (false, true) => ((available - e.1).max(0.0), e.1),
                (false, false) => flex_fit(s, e, available),
            };
            out[0] = Some((0.0, sw));
            out[2] = Some((available - ew, ew));
        }
        (Some(s), None) => out[0] = Some((0.0, if fixed[0] { s.1 } else { available })),
        (None, Some(e)) => {
            let w = if fixed[2] { e.1 } else { available };
            out[2] = Some((available - w, w));
        }
        (None, None) => {}
    }
    out
}

/// Lays out one margin box inside its outer rectangle; the result is
/// positioned relative to that rectangle's origin.
fn layout_margin_box<'a>(
    ctx: &Ctx<'a, '_>,
    spec: &'a MarginSpec,
    running: &'a [crate::boxes::RunningElement],
    outer_w: f32,
    outer_h: f32,
) -> Fragment<'a> {
    let style = &spec.node.style;
    let edges = Edges::of(style, outer_w);
    let border_w = (outer_w - edges.margin_x()).max(0.0);
    let border_h = (outer_h - edges.margin_y()).max(0.0);
    let laid = ctx.layout_box(
        &spec.node,
        Constraint {
            cb_width: outer_w,
            cb_height: Some(outer_h),
            width: WidthMode::Exact(border_w),
            height: Some(border_h),
        },
    );
    let mut frag = laid.frag;
    if let Some(index) = spec.running {
        let content_w = (border_w - edges.inset_x()).max(0.0);
        let inner = ctx.layout_box(
            &running[index].root,
            Constraint {
                cb_width: content_w,
                cb_height: None,
                width: WidthMode::Fill,
                height: None,
            },
        );
        let mut child = inner.frag;
        child.x = edges.content_left() + inner.edges.margin[LEFT];
        child.y = edges.content_top() + inner.edges.margin[TOP];
        frag.children.push(child);
    }
    // Vertical alignment of the content within the box.
    let content_top = edges.content_top();
    let content_bottom = frag
        .children
        .iter()
        .filter(|c| !c.brk.out_of_flow)
        .map(|c| c.y + c.h)
        .fold(content_top, f32::max);
    let free = (border_h - edges.inset_y()) - (content_bottom - content_top);
    let shift = match style.vertical_align {
        VAlign::Middle => free / 2.0,
        VAlign::Bottom => free,
        _ => 0.0,
    };
    if shift != 0.0 {
        for child in &mut frag.children {
            child.y += shift;
        }
    }
    frag.x = edges.margin[LEFT];
    frag.y = edges.margin[TOP];
    frag
}

/// Lays out all margin boxes of a page. Fragments are in page coordinates.
pub fn layout_margin_boxes<'a>(
    ctx: &Ctx<'a, '_>,
    page: &PageStyle,
    specs: &'a [MarginSpec],
    running: &'a [crate::boxes::RunningElement],
) -> Vec<Fragment<'a>> {
    let [mt, mr, mb, ml] = page.margin;
    let (pw, ph) = (page.width, page.height);
    let find = |kind: MarginBox| specs.iter().find(|s| s.kind == kind);
    let mut out = Vec::new();

    // Horizontal edges: three boxes share the content width.
    for (kinds, y, height) in [
        (
            [
                MarginBox::TopLeft,
                MarginBox::TopCenter,
                MarginBox::TopRight,
            ],
            0.0,
            mt,
        ),
        (
            [
                MarginBox::BottomLeft,
                MarginBox::BottomCenter,
                MarginBox::BottomRight,
            ],
            ph - mb,
            mb,
        ),
    ] {
        let boxes = kinds.map(find);
        if boxes.iter().all(Option::is_none) {
            continue;
        }
        let available = pw - ml - mr;
        let sizes = boxes.map(|b| b.map(|spec| outer_sizes(ctx, spec, running)));
        let fixed = boxes.map(|b| b.is_some_and(|spec| !spec.node.style.width.is_auto()));
        let placed = distribute(sizes, fixed, available);
        for (spec, slot) in boxes.iter().zip(placed) {
            let (Some(spec), Some((offset, width))) = (spec, slot) else {
                continue;
            };
            let mut frag = layout_margin_box(ctx, spec, running, width, height);
            frag.x += ml + offset;
            frag.y += y;
            out.push(frag);
        }
    }

    // Vertical edges: three boxes share the content height equally.
    for (kinds, x, width) in [
        (
            [
                MarginBox::LeftTop,
                MarginBox::LeftMiddle,
                MarginBox::LeftBottom,
            ],
            0.0,
            ml,
        ),
        (
            [
                MarginBox::RightTop,
                MarginBox::RightMiddle,
                MarginBox::RightBottom,
            ],
            pw - mr,
            mr,
        ),
    ] {
        let available = ph - mt - mb;
        for (index, kind) in kinds.into_iter().enumerate() {
            let Some(spec) = find(kind) else { continue };
            let height = available / 3.0;
            let mut frag = layout_margin_box(ctx, spec, running, width, height);
            frag.x += x;
            frag.y += mt + height * index as f32;
            out.push(frag);
        }
    }

    // Corners.
    for (kind, x, y, width, height) in [
        (MarginBox::TopLeftCorner, 0.0, 0.0, ml, mt),
        (MarginBox::TopRightCorner, pw - mr, 0.0, mr, mt),
        (MarginBox::BottomRightCorner, pw - mr, ph - mb, mr, mb),
        (MarginBox::BottomLeftCorner, 0.0, ph - mb, ml, mb),
    ] {
        let Some(spec) = find(kind) else { continue };
        let mut frag = layout_margin_box(ctx, spec, running, width, height);
        frag.x += x;
        frag.y += y;
        out.push(frag);
    }
    out
}

/// Whether any text under `node` depends on page values.
pub fn has_dynamic_text(node: &BoxNode) -> bool {
    let own = match &node.kind {
        BoxKind::Text(parts) => parts.iter().any(|p| !matches!(p, TextPart::Lit(_))),
        _ => false,
    };
    own || node.children.iter().any(has_dynamic_text)
        || node.marker.as_deref().is_some_and(has_dynamic_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flex_fit_distribution() {
        // Everything fits: extra space is shared in proportion to max-content.
        assert_eq!(flex_fit((10.0, 20.0), (10.0, 60.0), 160.0), (40.0, 120.0));
        // Between min and max: growth is proportional to (max - min).
        assert_eq!(flex_fit((10.0, 110.0), (10.0, 110.0), 120.0), (60.0, 60.0));
        // Below min-content: proportional to min-content.
        assert_eq!(flex_fit((30.0, 100.0), (10.0, 100.0), 20.0), (15.0, 5.0));
    }

    #[test]
    fn distributes_page_edge_boxes() {
        // Left and right only: both get their share, right box ends at the edge.
        let out = distribute(
            [Some((10.0, 50.0)), None, Some((10.0, 150.0))],
            [false; 3],
            400.0,
        );
        assert_eq!(out[0], Some((0.0, 100.0)));
        assert_eq!(out[2], Some((100.0, 300.0)));
        // A center box is centered; sides take what is left of each half.
        let out = distribute(
            [Some((10.0, 40.0)), Some((20.0, 100.0)), Some((10.0, 60.0))],
            [false; 3],
            440.0,
        );
        let (offset, width) = out[1].unwrap();
        assert!((offset + width / 2.0 - 220.0).abs() < 1e-3);
        assert_eq!(out[0].unwrap().0, 0.0);
        let (end_offset, end_width) = out[2].unwrap();
        assert!((end_offset + end_width - 440.0).abs() < 1e-3);
        // A fixed-width right box keeps its size.
        let out = distribute(
            [None, None, Some((31.0, 31.0))],
            [false, false, true],
            500.0,
        );
        assert_eq!(out[2], Some((469.0, 31.0)));
    }
}
