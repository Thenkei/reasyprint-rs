//! Layout: box tree in, fragment tree out.
//!
//! Each formatting context lays its content out on an unbounded vertical
//! axis (a "galley"); pagination then cuts the galley into pages. Fragment
//! positions are relative to the parent fragment's border box, so subtrees
//! can be moved without touching their descendants.

pub mod flex;
pub mod grid;
pub mod inline;
pub mod multicol;
pub mod table;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::boxes::{BoxKind, BoxNode, TextPart};
use crate::dom::NodeId;
use crate::error::Error;
use crate::resources::ImageData;
use crate::style::*;
use crate::text::font::{FontFace, FontSet};

pub const EPSILON: f32 = 0.01;

/// A positioned glyph; advances and offsets are in points.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub id: u16,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    /// Byte range of the glyph's cluster in [`TextRun::text`].
    pub text_start: u32,
    pub text_end: u32,
}

pub struct TextRun {
    pub font: Arc<FontFace>,
    pub size: f32,
    pub color: Color,
    pub glyphs: Vec<Glyph>,
    pub text: String,
    /// Distance from the fragment's top to the baseline.
    pub baseline: f32,
    pub underline: bool,
    pub line_through: bool,
}

pub enum FragKind<'a> {
    /// A box painting its own background and borders.
    Box,
    /// A line box; `baseline` is measured from its top.
    Line {
        baseline: f32,
    },
    Text(Box<TextRun>),
    /// One line's worth of an inline box (decorations and link area). The
    /// flags tell whether the fragment carries the left and the right edge
    /// of the box: where it starts and ends, in left-to-right text.
    InlineBox {
        starts: bool,
        ends: bool,
    },
    /// Replaced content, positioned at the content box of its parent.
    Image(Rc<ImageData>),
    /// A table; `header` and `footer` are the child indices of the header
    /// and footer groups to repeat on every page the table occupies.
    Table {
        header: Option<usize>,
        footer: Option<usize>,
    },
    RowGroup,
    Row,
    /// Static position of an absolutely positioned box awaiting its containing block.
    Placeholder(&'a BoxNode),
    /// Where a running element was removed from the flow.
    RunningAnchor(usize),
    /// A consumed placeholder.
    Empty,
}

#[derive(Clone, Copy, Debug)]
pub struct BreakInfo {
    pub before: Break,
    pub after: Break,
    pub avoid_inside: bool,
    /// Never split across pages (lines, inline-level and replaced boxes).
    pub monolithic: bool,
    /// The in-flow children are laid out side by side, on one or several
    /// lines, each one a fragmentation flow of its own: a break inside this
    /// box cuts every child it crosses where that child allows (the items
    /// of a flex row; table rows behave the same without the flag).
    pub parallel: bool,
    /// Usually fits on a page whole (a table row, a flex container). When
    /// it does, its subtree is placed as one unit rather than fragment by
    /// fragment.
    pub cohesive: bool,
    /// How far `vertical-align` moved the children of a table cell down.
    /// Taken back when the cell is split across pages, where each of its
    /// fragments aligns to the top.
    pub align_shift: f32,
    /// Positioned out of flow: placed on the page of its containing block.
    pub out_of_flow: bool,
}

impl Default for BreakInfo {
    fn default() -> BreakInfo {
        BreakInfo {
            before: Break::Auto,
            after: Break::Auto,
            avoid_inside: false,
            monolithic: false,
            parallel: false,
            cohesive: false,
            align_shift: 0.0,
            out_of_flow: false,
        }
    }
}

pub struct Fragment<'a> {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub kind: FragKind<'a>,
    pub style: Rc<Style>,
    pub children: Vec<Fragment<'a>>,
    pub node: Option<NodeId>,
    pub brk: BreakInfo,
    /// Used top margin, needed to place forced breaks.
    pub margin_top: f32,
    /// Height including in-flow descendants that overflow the box, as
    /// negative margins allow. Pagination must keep all of it on the page.
    pub extent: f32,
}

impl<'a> Fragment<'a> {
    pub fn new(kind: FragKind<'a>, style: Rc<Style>, w: f32, h: f32) -> Fragment<'a> {
        Fragment {
            x: 0.0,
            y: 0.0,
            w,
            h,
            kind,
            style,
            children: Vec::new(),
            node: None,
            brk: BreakInfo::default(),
            margin_top: 0.0,
            extent: h,
        }
    }

    /// Computes [`Fragment::extent`] for this fragment and its descendants.
    /// Called once a galley is complete, since sizes change during layout.
    pub fn update_extents(&mut self) -> f32 {
        // A transformed box is painted as one unit: it cannot be cut by a
        // page break. Marked here rather than where each kind of box is laid
        // out, so that every layout mode gets it.
        if crate::effects::is_transformed(self) {
            self.brk.monolithic = true;
        }
        let mut extent = self.h;
        // Content clipped away vertically does not need room on a page.
        let clipped = crate::effects::clips_vertically(self);
        let opaque = self.brk.monolithic || self.brk.out_of_flow || clipped;
        for child in &mut self.children {
            let child_extent = child.update_extents();
            if !opaque && !child.brk.out_of_flow {
                extent = extent.max(child.y + child_extent);
            }
        }
        self.extent = extent;
        extent
    }

    /// Baseline of the first line, measured from this fragment's top.
    pub fn first_baseline(&self) -> Option<f32> {
        match &self.kind {
            FragKind::Line { baseline } => Some(*baseline),
            FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row => self
                .children
                .iter()
                .filter(|c| !c.brk.out_of_flow)
                .find_map(|c| c.first_baseline().map(|b| c.y + b)),
            _ => None,
        }
    }

    /// Baseline of the last line, measured from this fragment's top.
    pub fn last_baseline(&self) -> Option<f32> {
        match &self.kind {
            FragKind::Line { baseline } => Some(*baseline),
            FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row => self
                .children
                .iter()
                .rev()
                .filter(|c| !c.brk.out_of_flow)
                .find_map(|c| c.last_baseline().map(|b| c.y + b)),
            _ => None,
        }
    }
}

/// A collapsible vertical margin: the largest positive and most negative parts.
#[derive(Clone, Copy, Debug, Default)]
pub struct Margin {
    pub positive: f32,
    pub negative: f32,
}

impl Margin {
    pub fn of(value: f32) -> Margin {
        if value >= 0.0 {
            Margin {
                positive: value,
                negative: 0.0,
            }
        } else {
            Margin {
                positive: 0.0,
                negative: value,
            }
        }
    }

    pub fn merge(self, other: Margin) -> Margin {
        Margin {
            positive: self.positive.max(other.positive),
            negative: self.negative.min(other.negative),
        }
    }

    pub fn value(self) -> f32 {
        self.positive + self.negative
    }
}

/// Resolved box edges for one layout pass.
#[derive(Clone, Copy, Debug)]
pub struct Edges {
    pub padding: [f32; 4],
    pub border: [f32; 4],
    /// Margins with `auto` resolved to zero.
    pub margin: [f32; 4],
    pub margin_auto: [bool; 4],
}

impl Edges {
    pub fn of(style: &Style, cb_width: f32) -> Edges {
        let mut edges = Edges {
            padding: [0.0; 4],
            border: [0.0; 4],
            margin: [0.0; 4],
            margin_auto: [false; 4],
        };
        for e in 0..4 {
            edges.padding[e] = style.padding[e].or_zero(cb_width).max(0.0);
            edges.border[e] = style.border(e);
            edges.margin_auto[e] = style.margin[e].is_auto();
            edges.margin[e] = style.margin[e].or_zero(cb_width);
        }
        edges
    }

    /// Horizontal padding plus border.
    pub fn inset_x(&self) -> f32 {
        self.padding[LEFT] + self.padding[RIGHT] + self.border[LEFT] + self.border[RIGHT]
    }

    /// Vertical padding plus border.
    pub fn inset_y(&self) -> f32 {
        self.padding[TOP] + self.padding[BOTTOM] + self.border[TOP] + self.border[BOTTOM]
    }

    pub fn margin_x(&self) -> f32 {
        self.margin[LEFT] + self.margin[RIGHT]
    }

    pub fn margin_y(&self) -> f32 {
        self.margin[TOP] + self.margin[BOTTOM]
    }

    pub fn content_left(&self) -> f32 {
        self.border[LEFT] + self.padding[LEFT]
    }

    pub fn content_top(&self) -> f32 {
        self.border[TOP] + self.padding[TOP]
    }
}

/// How the width of a box is determined.
#[derive(Clone, Copy, Debug)]
pub enum WidthMode {
    /// CSS default for the box type: fill the containing block.
    Fill,
    /// Shrink-to-fit within the given available width.
    FitContent,
    /// An imposed border-box width (flex items, table cells, positioned boxes).
    Exact(f32),
}

/// The constraints a box is laid out under.
#[derive(Clone, Copy, Debug)]
pub struct Constraint {
    /// Containing block content width.
    pub cb_width: f32,
    /// Containing block content height, when definite.
    pub cb_height: Option<f32>,
    pub width: WidthMode,
    /// An imposed border-box height.
    pub height: Option<f32>,
}

/// The result of laying out a box.
pub struct Laid<'a> {
    /// Border-box fragment at the origin.
    pub frag: Fragment<'a>,
    pub edges: Edges,
    /// Top and bottom margins after collapsing with children.
    pub top: Margin,
    pub bottom: Margin,
    /// The box is empty and its top and bottom margins collapse together.
    pub through: bool,
    /// How much floats among the box's lines added to its height. Floats do
    /// not grow a block that is not a block formatting context root (CSS 2.1
    /// §9.5, §10.6.3): a block flow that can keep the next box clear of
    /// them takes this back off; other callers keep the float contained.
    pub float_excess: f32,
}

/// Page-dependent values available while resolving generated text.
#[derive(Clone, Default)]
pub struct PageValues<'p> {
    pub page: Option<i32>,
    pub pages: Option<i32>,
    /// Page counter value by anchor id.
    pub targets: Option<&'p HashMap<String, i32>>,
}

pub struct Ctx<'a, 'p> {
    pub fonts: &'a FontSet<'a>,
    /// Bumped whenever page-dependent text must be re-shaped.
    pub generation: u32,
    pub values: PageValues<'p>,
    /// First unrecoverable error met during layout, reported after the pass.
    pub error: RefCell<Option<Error>>,
    /// Page geometry for multi-column containers that break across pages.
    pub page_flow: multicol::PageFlow,
}

impl<'a> Ctx<'a, '_> {
    /// Records an unrecoverable error; layout carries on so that it stays infallible.
    pub fn fail(&self, error: Error) {
        self.error.borrow_mut().get_or_insert(error);
    }

    /// Resolves text parts against the current page values. Unknown values
    /// are rendered as zero so that a first pass reserves plausible space.
    pub fn resolve_text(&self, parts: &[TextPart]) -> String {
        if let [TextPart::Lit(text)] = parts {
            return text.clone();
        }
        let mut out = String::new();
        for part in parts {
            match part {
                TextPart::Lit(text) => out.push_str(text),
                TextPart::Page(style) => {
                    out.push_str(&format_counter(self.values.page.unwrap_or(0), *style))
                }
                TextPart::Pages(style) => {
                    out.push_str(&format_counter(self.values.pages.unwrap_or(0), *style))
                }
                TextPart::TargetPage(id, style) => {
                    let value = self
                        .values
                        .targets
                        .and_then(|t| t.get(id))
                        .copied()
                        .unwrap_or(0);
                    out.push_str(&format_counter(value, *style));
                }
            }
        }
        out
    }

    /// Lays out any box under the given constraints.
    pub fn layout_box(&self, b: &'a BoxNode, c: Constraint) -> Laid<'a> {
        match &b.kind {
            BoxKind::Replaced(image) => self.layout_replaced(b, image, c),
            BoxKind::Table(_) => table::layout(self, b, c),
            BoxKind::Block | BoxKind::Flex | BoxKind::Grid | BoxKind::Cell { .. } => {
                self.layout_container(b, &b.style, c)
            }
            // Inline-level and table-internal boxes never reach here directly.
            _ => {
                let frag = Fragment::new(FragKind::Empty, b.style.clone(), 0.0, 0.0);
                Laid {
                    frag,
                    edges: Edges::of(&b.style, c.cb_width),
                    top: Margin::default(),
                    bottom: Margin::default(),
                    through: true,
                    float_excess: 0.0,
                }
            }
        }
    }

    /// Content-box width from the `width` property, honoring `box-sizing`.
    fn specified_width(&self, style: &Style, edges: &Edges, cb_width: f32) -> Option<f32> {
        let value = style.width.resolve(cb_width)?;
        Some(match style.box_sizing {
            BoxSizing::BorderBox => (value - edges.inset_x()).max(0.0),
            BoxSizing::ContentBox => value.max(0.0),
        })
    }

    fn specified_height(
        &self,
        style: &Style,
        edges: &Edges,
        cb_height: Option<f32>,
    ) -> Option<f32> {
        let value = style.height.resolve_opt(cb_height)?;
        Some(match style.box_sizing {
            BoxSizing::BorderBox => (value - edges.inset_y()).max(0.0),
            BoxSizing::ContentBox => value.max(0.0),
        })
    }

    /// Clamps a content-box width by min-width and max-width.
    pub fn clamp_width(&self, style: &Style, edges: &Edges, cb_width: f32, width: f32) -> f32 {
        let adjust = |v: f32| match style.box_sizing {
            BoxSizing::BorderBox => (v - edges.inset_x()).max(0.0),
            BoxSizing::ContentBox => v,
        };
        let max = style
            .max_width
            .resolve(cb_width)
            .map(adjust)
            .unwrap_or(f32::INFINITY);
        let min = style.min_width.resolve(cb_width).map(adjust).unwrap_or(0.0);
        width.min(max).max(min).max(0.0)
    }

    pub fn clamp_height(
        &self,
        style: &Style,
        edges: &Edges,
        cb_height: Option<f32>,
        height: f32,
    ) -> f32 {
        let adjust = |v: f32| match style.box_sizing {
            BoxSizing::BorderBox => (v - edges.inset_y()).max(0.0),
            BoxSizing::ContentBox => v,
        };
        let max = style
            .max_height
            .resolve_opt(cb_height)
            .map(adjust)
            .unwrap_or(f32::INFINITY);
        let min = style
            .min_height
            .resolve_opt(cb_height)
            .map(adjust)
            .unwrap_or(0.0);
        height.min(max).max(min).max(0.0)
    }

    /// Lays out a block container or flex container. `style` is the box's
    /// own style, except for table cells, whose borders the collapsing
    /// border model may have resolved differently.
    fn layout_container(&self, b: &'a BoxNode, style: &Rc<Style>, c: Constraint) -> Laid<'a> {
        let mut edges = Edges::of(style, c.cb_width);
        let is_flex = matches!(b.kind, BoxKind::Flex);
        let is_grid = matches!(b.kind, BoxKind::Grid);
        let is_multicol = !is_flex && !is_grid && multicol::applies(style);

        // ---- width ----
        let specified = self.specified_width(style, &edges, c.cb_width);
        let mut content_w = match c.width {
            WidthMode::Exact(border_box) => (border_box - edges.inset_x()).max(0.0),
            WidthMode::Fill => match specified {
                Some(w) => self.clamp_width(style, &edges, c.cb_width, w),
                None => {
                    let fill = c.cb_width - edges.margin_x() - edges.inset_x();
                    self.clamp_width(style, &edges, c.cb_width, fill.max(0.0))
                }
            },
            WidthMode::FitContent => match specified {
                Some(w) => self.clamp_width(style, &edges, c.cb_width, w),
                None => {
                    let available = (c.cb_width - edges.margin_x() - edges.inset_x()).max(0.0);
                    let (min, max) = self.intrinsic_content(b);
                    self.clamp_width(style, &edges, c.cb_width, max.min(available.max(min)))
                }
            },
        };
        if content_w.is_nan() {
            content_w = 0.0;
        }

        // Horizontal auto margins of in-flow blocks absorb the free space.
        if matches!(c.width, WidthMode::Fill | WidthMode::FitContent) {
            let free = c.cb_width - content_w - edges.inset_x() - edges.margin_x();
            if free > 0.0 {
                match (edges.margin_auto[LEFT], edges.margin_auto[RIGHT]) {
                    (true, true) => {
                        edges.margin[LEFT] = free / 2.0;
                        edges.margin[RIGHT] = free / 2.0;
                    }
                    (true, false) => edges.margin[LEFT] = free,
                    (false, true) => edges.margin[RIGHT] = free,
                    (false, false) => {}
                }
            }
        }

        // ---- height ----
        let imposed_h = c.height.map(|h| (h - edges.inset_y()).max(0.0));
        let definite_h = imposed_h.or_else(|| {
            self.specified_height(style, &edges, c.cb_height)
                .map(|h| self.clamp_height(style, &edges, c.cb_height, h))
        });

        // ---- content ----
        let bfc_root = is_flex
            || is_grid
            || is_multicol
            || matches!(b.kind, BoxKind::Cell { .. })
            || b.is_inline_level()
            || b.is_out_of_flow()
            || b.is_float()
            || style.overflow != Overflow::Visible
            || !matches!(c.width, WidthMode::Fill);
        let mut top = Margin::of(edges.margin[TOP]);
        let mut bottom = Margin::of(edges.margin[BOTTOM]);
        let mut through = false;
        let mut children: Vec<Fragment<'a>>;
        let content_h;
        // Height of the lines alone, when floats among them reach lower.
        let mut lines_h = None;
        // A flex container made of several lines can break between them.
        let mut flex_lines = false;
        // A column container wrapped into several columns breaks them side
        // by side.
        let mut flex_columns = false;
        // So can a multi-column container laid out as one row per page.
        let mut multicol_rows = false;

        if is_flex {
            let out = flex::layout(self, b, content_w, definite_h);
            children = out.children;
            content_h = out.height;
            flex_lines = out.breakable;
            flex_columns = out.columns;
        } else if is_grid {
            let out = grid::layout(self, b, content_w, definite_h);
            children = out.children;
            content_h = out.height;
        } else if is_multicol {
            // `max-height` caps the columns; without one it resolves to infinity.
            let max_h = self.clamp_height(style, &edges, c.cb_height, f32::INFINITY);
            let max_h = max_h.is_finite().then_some(max_h);
            let out = multicol::layout(self, b, content_w, definite_h, max_h);
            children = out.children;
            content_h = out.height;
            multicol_rows = out.breakable;
        } else if b.has_inline_children() {
            let out = inline::layout(self, b, content_w, definite_h);
            content_h = out.height;
            if !bfc_root && out.lines_height < out.height {
                lines_h = Some(out.lines_height);
            }
            children = out.lines;
            if children.is_empty() && content_h == 0.0 {
                through = !bfc_root && self.collapses_through(style, &edges, definite_h);
                if through {
                    top = top.merge(bottom);
                    bottom = Margin::default();
                }
            }
        } else {
            let collapse_top = !bfc_root && edges.border[TOP] == 0.0 && edges.padding[TOP] == 0.0;
            let collapse_bottom = !bfc_root
                && edges.border[BOTTOM] == 0.0
                && edges.padding[BOTTOM] == 0.0
                && definite_h.is_none()
                && style.min_height.resolve_opt(c.cb_height).unwrap_or(0.0) == 0.0;
            let flow = self.layout_block_children(
                &b.children,
                content_w,
                definite_h,
                collapse_top,
                collapse_bottom,
                style.direction == Direction::Rtl,
            );
            children = flow.children;
            content_h = flow.height;
            if let Some(m) = flow.top {
                top = top.merge(m);
            }
            if let Some(m) = flow.bottom {
                bottom = bottom.merge(m);
            }
            if flow.empty && !bfc_root && self.collapses_through(style, &edges, definite_h) {
                through = true;
                top = top.merge(bottom);
                bottom = Margin::default();
            }
        }

        let used_h = match definite_h {
            Some(h) => h,
            None => self.clamp_height(style, &edges, c.cb_height, content_h),
        };
        let float_excess = match (definite_h, lines_h) {
            (None, Some(lines_h)) => {
                (used_h - self.clamp_height(style, &edges, c.cb_height, lines_h)).max(0.0)
            }
            _ => 0.0,
        };

        let mut frag = Fragment::new(
            FragKind::Box,
            style.clone(),
            content_w + edges.inset_x(),
            used_h + edges.inset_y(),
        );
        frag.node = b.node;
        frag.margin_top = edges.margin[TOP];
        frag.brk = BreakInfo {
            before: style.break_before,
            after: style.break_after,
            avoid_inside: style.break_inside == Break::Avoid,
            monolithic: (is_multicol && !multicol_rows)
                || b.is_inline_level()
                || b.is_out_of_flow()
                || b.is_float(),
            // A column container fragments like a block; the items of a row
            // break side by side, and so do the columns of a wrapped column
            // container. A row container of several lines holds one
            // anonymous box per line, which carries the flag instead.
            parallel: is_flex
                && (flex_columns || (!flex_lines && style.flex_direction == FlexDirection::Row)),
            cohesive: is_flex,
            ..BreakInfo::default()
        };

        // Children were positioned relative to the content box.
        let (dx, dy) = (edges.content_left(), edges.content_top());
        for child in &mut children {
            child.x += dx;
            child.y += dy;
        }
        frag.children = children;

        // Outside list marker: right-aligned against the padding edge of the
        // principal box, where WeasyPrint puts it.
        if let Some(marker) = &b.marker {
            let laid = self.layout_box(
                marker,
                Constraint {
                    cb_width: content_w,
                    cb_height: None,
                    width: WidthMode::FitContent,
                    height: None,
                },
            );
            let mut m = laid.frag;
            m.x = if style.direction == Direction::Rtl {
                // Mirrored: the marker starts at the right padding edge.
                frag.w - edges.border[RIGHT]
            } else {
                edges.border[LEFT] - m.w
            };
            m.y = dy;
            m.brk.out_of_flow = true;
            m.brk.monolithic = true;
            frag.children.push(m);
        }

        if style.is_positioned() {
            self.resolve_positioned(&mut frag, &edges);
        }

        Laid {
            frag,
            edges,
            top,
            bottom,
            through,
            float_excess,
        }
    }

    fn collapses_through(&self, style: &Style, edges: &Edges, definite_h: Option<f32>) -> bool {
        edges.inset_y() == 0.0
            && definite_h.unwrap_or(0.0) == 0.0
            && style.min_height.resolve(0.0).unwrap_or(0.0) == 0.0
    }

    /// Lays out block-level children in normal flow, collapsing margins.
    /// `rtl` is the direction of their containing block.
    pub fn layout_block_children(
        &self,
        boxes: &'a [BoxNode],
        content_w: f32,
        content_h: Option<f32>,
        collapse_top: bool,
        collapse_bottom: bool,
        rtl: bool,
    ) -> BlockFlow<'a> {
        self.layout_block_children_at(
            boxes,
            content_w,
            None,
            content_h,
            collapse_top,
            collapse_bottom,
            rtl,
        )
    }

    /// [`Self::layout_block_children`], with the containing block width of
    /// each child given apart (`widths[i]` for `boxes[i]`): the top-level
    /// boxes of a section are laid out at the width of the page they start
    /// on. `content_w` stays the width of the flow itself.
    #[allow(clippy::too_many_arguments)]
    pub fn layout_block_children_at(
        &self,
        boxes: &'a [BoxNode],
        content_w: f32,
        widths: Option<&[f32]>,
        content_h: Option<f32>,
        collapse_top: bool,
        collapse_bottom: bool,
        rtl: bool,
    ) -> BlockFlow<'a> {
        let mut children = Vec::with_capacity(boxes.len());
        let mut y = 0.0f32;
        let mut pending = Margin::default();
        // Until the first box with content, margins may collapse with the parent's top.
        let mut at_top = true;
        let mut top_margin: Option<Margin> = None;
        // Lowest edge reached by floats that a box above did not grow to
        // contain. Floats do not grow the block whose lines hold them (CSS
        // 2.1 §10.6.3); the boxes after it should flow beside them, which
        // is approximated by keeping the next box below them, and the flow
        // itself contains them.
        let mut float_floor = 0.0f32;

        for (index, child) in boxes.iter().enumerate() {
            let content_w = widths
                .and_then(|widths| widths.get(index).copied())
                .unwrap_or(content_w);
            if child.is_out_of_flow() {
                let mut placeholder =
                    Fragment::new(FragKind::Placeholder(child), child.style.clone(), 0.0, 0.0);
                placeholder.y = y + if at_top && collapse_top {
                    0.0
                } else {
                    pending.value()
                };
                placeholder.brk.out_of_flow = true;
                children.push(placeholder);
                continue;
            }
            if let BoxKind::RunningAnchor(index) = child.kind {
                let mut anchor = Fragment::new(
                    FragKind::RunningAnchor(index),
                    child.style.clone(),
                    0.0,
                    0.0,
                );
                anchor.y = y;
                anchor.node = child.node;
                anchor.brk.out_of_flow = true;
                children.push(anchor);
                continue;
            }
            let laid = self.layout_box(
                child,
                Constraint {
                    cb_width: content_w,
                    cb_height: content_h,
                    width: if matches!(child.kind, BoxKind::Table(_)) || child.is_float() {
                        WidthMode::FitContent
                    } else {
                        WidthMode::Fill
                    },
                    height: None,
                },
            );
            let mut frag = laid.frag;
            // The floats' bottom, relative to the box, before it is shrunk
            // back to its lines.
            let float_bottom = (laid.float_excess > 0.0)
                .then(|| frag.h - laid.edges.padding[BOTTOM] - laid.edges.border[BOTTOM]);
            frag.h -= laid.float_excess;
            // An over-constrained block ignores the margin on the end side of
            // its containing block (CSS 2.1 §10.3.3): in a right-to-left
            // container it is placed from the right edge.
            frag.x = if rtl && !child.is_float() {
                content_w - laid.edges.margin[RIGHT] - frag.w
            } else {
                laid.edges.margin[LEFT]
            };
            if laid.through {
                // An empty box: its margins join the pending margin.
                pending = pending.merge(laid.top);
                frag.y = y + if at_top && collapse_top {
                    0.0
                } else {
                    pending.value()
                };
            } else {
                if at_top && collapse_top {
                    top_margin = Some(pending.merge(laid.top));
                    frag.y = y;
                } else {
                    frag.y = y + pending.merge(laid.top).value();
                }
                frag.y = frag.y.max(float_floor);
                if let Some(bottom) = float_bottom {
                    float_floor = float_floor.max(frag.y + bottom);
                }
                y = frag.y + frag.h;
                pending = laid.bottom;
                at_top = false;
            }
            self.apply_relative(&mut frag, content_w, content_h);
            children.push(frag);
        }

        let empty = at_top;
        let mut bottom_margin = None;
        let height;
        if empty {
            // Only collapsed-through children: their margins pass through this box.
            if collapse_top {
                top_margin = Some(pending);
                height = 0.0;
            } else if collapse_bottom {
                bottom_margin = Some(pending);
                height = 0.0;
            } else {
                height = pending.value().max(0.0);
            }
        } else if collapse_bottom {
            bottom_margin = Some(pending);
            height = y.max(float_floor);
        } else {
            height = (y + pending.value()).max(float_floor).max(0.0);
        }
        BlockFlow {
            children,
            height,
            top: top_margin,
            bottom: bottom_margin,
            empty,
        }
    }

    /// Applies `position: relative` offsets.
    pub fn apply_relative(&self, frag: &mut Fragment<'a>, cb_width: f32, cb_height: Option<f32>) {
        let style = frag.style.clone();
        if style.position != Position::Relative {
            return;
        }
        if let Some(left) = style.inset[LEFT].resolve(cb_width) {
            frag.x += left;
        } else if let Some(right) = style.inset[RIGHT].resolve(cb_width) {
            frag.x -= right;
        }
        if let Some(top) = style.inset[TOP].resolve_opt(cb_height) {
            frag.y += top;
        } else if let Some(bottom) = style.inset[BOTTOM].resolve_opt(cb_height) {
            frag.y -= bottom;
        }
    }

    /// Lays out the absolutely positioned descendants whose containing block is `frag`.
    pub fn resolve_positioned(&self, frag: &mut Fragment<'a>, edges: &Edges) {
        let mut found = Vec::new();
        collect_placeholders(frag, 0.0, 0.0, true, &mut found);
        if found.is_empty() {
            return;
        }
        // The containing block is the padding box.
        let (px, py) = (edges.border[LEFT], edges.border[TOP]);
        let cb_w = frag.w - edges.border[LEFT] - edges.border[RIGHT];
        let cb_h = frag.h - edges.border[TOP] - edges.border[BOTTOM];
        self.place_positioned(frag, found, px, py, cb_w, cb_h);
    }

    /// Resolves the positioned descendants of a flow root against the initial
    /// containing block: the content area of the first page.
    pub fn resolve_positioned_in_page(&self, frag: &mut Fragment<'a>, cb_w: f32, cb_h: f32) {
        let mut found = Vec::new();
        collect_placeholders(frag, 0.0, 0.0, true, &mut found);
        self.place_positioned(frag, found, 0.0, 0.0, cb_w, cb_h);
    }

    fn place_positioned(
        &self,
        frag: &mut Fragment<'a>,
        found: Vec<(&'a BoxNode, f32, f32)>,
        px: f32,
        py: f32,
        cb_w: f32,
        cb_h: f32,
    ) {
        for (node, sx, sy) in found {
            let mut laid = self.layout_absolute(node, cb_w, cb_h, sx - px, sy - py);
            laid.x += px;
            laid.y += py;
            frag.children.push(laid);
        }
    }

    /// Lays out one absolutely positioned box against a containing block of
    /// the given size. `(static_x, static_y)` is its static position; the
    /// result is positioned relative to the containing block's origin.
    pub fn layout_absolute(
        &self,
        b: &'a BoxNode,
        cb_w: f32,
        cb_h: f32,
        static_x: f32,
        static_y: f32,
    ) -> Fragment<'a> {
        let style = &b.style;
        let edges = Edges::of(style, cb_w);
        let left = style.inset[LEFT].resolve(cb_w);
        let right = style.inset[RIGHT].resolve(cb_w);
        let top = style.inset[TOP].resolve(cb_h);
        let bottom = style.inset[BOTTOM].resolve(cb_h);

        let width = match (left, right, style.width.is_auto()) {
            (Some(l), Some(r), true) if !matches!(b.kind, BoxKind::Replaced(_)) => {
                WidthMode::Exact((cb_w - l - r - edges.margin_x()).max(0.0))
            }
            _ => WidthMode::FitContent,
        };
        let height = match (top, bottom, style.height.is_auto()) {
            (Some(t), Some(bt), true) if !matches!(b.kind, BoxKind::Replaced(_)) => {
                Some((cb_h - t - bt - edges.margin_y()).max(0.0))
            }
            _ => None,
        };
        // Shrink-to-fit happens within the space the insets leave.
        let available = cb_w - left.unwrap_or(0.0) - right.unwrap_or(0.0);
        let laid = self.layout_box(
            b,
            Constraint {
                cb_width: if matches!(width, WidthMode::FitContent) && style.width.is_auto() {
                    available.max(0.0)
                } else {
                    cb_w
                },
                cb_height: Some(cb_h),
                width,
                height,
            },
        );
        let mut frag = laid.frag;
        let e = laid.edges;

        frag.x = match (left, right) {
            (Some(l), Some(r)) => {
                let free = cb_w - l - r - frag.w - e.margin_x();
                match (edges.margin_auto[LEFT], edges.margin_auto[RIGHT]) {
                    (true, true) => l + (free / 2.0).max(0.0),
                    (true, false) => l + free.max(0.0),
                    _ => l + e.margin[LEFT],
                }
            }
            (Some(l), None) => l + e.margin[LEFT],
            (None, Some(r)) => cb_w - r - e.margin[RIGHT] - frag.w,
            (None, None) => static_x + e.margin[LEFT],
        };
        frag.y = match (top, bottom) {
            (Some(t), Some(bt)) => {
                let free = cb_h - t - bt - frag.h - e.margin_y();
                match (edges.margin_auto[TOP], edges.margin_auto[BOTTOM]) {
                    (true, true) => t + (free / 2.0).max(0.0),
                    (true, false) => t + free.max(0.0),
                    _ => t + e.margin[TOP],
                }
            }
            (Some(t), None) => t + e.margin[TOP],
            (None, Some(bt)) => cb_h - bt - e.margin[BOTTOM] - frag.h,
            (None, None) => static_y + e.margin[TOP],
        };
        frag.brk.out_of_flow = true;
        frag.brk.monolithic = true;
        // A positioned box is a containing block for its own descendants;
        // `layout_container` resolved those already. Replaced boxes have none.
        frag
    }

    /// Lays out a replaced element (image or SVG).
    fn layout_replaced(&self, b: &'a BoxNode, image: &Rc<ImageData>, c: Constraint) -> Laid<'a> {
        let style = &b.style;
        let mut edges = Edges::of(style, c.cb_width);
        let (iw, ih) = image.size();
        let ratio = if ih > 0.0 { iw / ih } else { 1.0 };

        let spec_w = match c.width {
            WidthMode::Exact(w) => Some((w - edges.inset_x()).max(0.0)),
            _ => self.specified_width(style, &edges, c.cb_width),
        };
        let spec_h = c
            .height
            .map(|h| (h - edges.inset_y()).max(0.0))
            .or_else(|| self.specified_height(style, &edges, c.cb_height));
        let (mut w, mut h) = match (spec_w, spec_h) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w / ratio),
            (None, Some(h)) => (h * ratio, h),
            (None, None) => (iw, ih),
        };
        let clamped_w = self.clamp_width(style, &edges, c.cb_width, w);
        if clamped_w != w {
            w = clamped_w;
            if spec_h.is_none() {
                h = w / ratio;
            }
        }
        let clamped_h = self.clamp_height(style, &edges, c.cb_height, h);
        if clamped_h != h {
            h = clamped_h;
            if spec_w.is_none() && clamped_w == w {
                w = h * ratio;
            }
        }

        if !b.is_inline_level() && matches!(c.width, WidthMode::Fill | WidthMode::FitContent) {
            let free = c.cb_width - w - edges.inset_x() - edges.margin_x();
            if free > 0.0 {
                match (edges.margin_auto[LEFT], edges.margin_auto[RIGHT]) {
                    (true, true) => {
                        edges.margin[LEFT] = free / 2.0;
                        edges.margin[RIGHT] = free / 2.0;
                    }
                    (true, false) => edges.margin[LEFT] = free,
                    (false, true) => edges.margin[RIGHT] = free,
                    (false, false) => {}
                }
            }
        }

        let mut frag = Fragment::new(
            FragKind::Box,
            style.clone(),
            w + edges.inset_x(),
            h + edges.inset_y(),
        );
        frag.node = b.node;
        frag.margin_top = edges.margin[TOP];
        frag.brk = BreakInfo {
            before: style.break_before,
            after: style.break_after,
            avoid_inside: true,
            monolithic: true,
            ..BreakInfo::default()
        };
        let mut content = Fragment::new(FragKind::Image(image.clone()), style.clone(), w, h);
        content.x = edges.content_left();
        content.y = edges.content_top();
        content.brk.monolithic = true;
        frag.children.push(content);
        Laid {
            frag,
            edges,
            top: Margin::of(edges.margin[TOP]),
            bottom: Margin::of(edges.margin[BOTTOM]),
            through: false,
            float_excess: 0.0,
        }
    }

    // ---- intrinsic sizes ----

    /// Min-content and max-content widths of the content box.
    pub fn intrinsic_content(&self, b: &'a BoxNode) -> (f32, f32) {
        match &b.kind {
            BoxKind::Replaced(image) => {
                let (iw, ih) = image.size();
                let edges = Edges::of(&b.style, 0.0);
                let w = match (
                    self.specified_width(&b.style, &edges, 0.0),
                    self.specified_height(&b.style, &edges, None),
                ) {
                    (Some(w), _) => w,
                    (None, Some(h)) if ih > 0.0 => h * iw / ih,
                    _ => iw,
                };
                (w, w)
            }
            BoxKind::Table(_) => table::intrinsic(self, b),
            BoxKind::Flex => flex::intrinsic(self, b),
            BoxKind::Grid => grid::intrinsic(self, b),
            BoxKind::Block | BoxKind::Cell { .. } if multicol::applies(&b.style) => {
                multicol::intrinsic(self, b)
            }
            _ if b.has_inline_children() => inline::intrinsic(self, b),
            _ => {
                let mut min = 0.0f32;
                let mut max = 0.0f32;
                for child in b.children.iter().filter(|c| !c.is_out_of_flow()) {
                    let (cmin, cmax) = self.intrinsic_outer(child);
                    min = min.max(cmin);
                    max = max.max(cmax);
                }
                (min, max)
            }
        }
    }

    /// Min-content and max-content contributions of a box, margins included.
    pub fn intrinsic_outer(&self, b: &'a BoxNode) -> (f32, f32) {
        let style = &b.style;
        // Percentages cannot be resolved during intrinsic sizing: treat as auto.
        let edges = Edges::of(style, 0.0);
        let extra = edges.inset_x() + edges.margin_x();
        let (mut min, mut max) = match style.width {
            Len::Abs(_) => {
                let w = self.specified_width(style, &edges, 0.0).unwrap_or(0.0);
                (w, w)
            }
            _ => self.intrinsic_content(b),
        };
        let adjust = |v: f32| match style.box_sizing {
            BoxSizing::BorderBox => (v - edges.inset_x()).max(0.0),
            BoxSizing::ContentBox => v,
        };
        if let Len::Abs(v) = style.min_width {
            min = min.max(adjust(v));
            max = max.max(adjust(v));
        }
        if let Len::Abs(v) = style.max_width {
            min = min.min(adjust(v));
            max = max.min(adjust(v));
        }
        (min + extra, max + extra)
    }
}

pub struct BlockFlow<'a> {
    pub children: Vec<Fragment<'a>>,
    pub height: f32,
    /// Margin collapsed into the parent's top margin, when that happens.
    pub top: Option<Margin>,
    pub bottom: Option<Margin>,
    /// No child produced any content.
    pub empty: bool,
}

impl<'a> BlockFlow<'a> {
    /// A flow made of one already positioned box of the given outer height.
    pub fn single(frag: Fragment<'a>, height: f32) -> BlockFlow<'a> {
        BlockFlow {
            children: vec![frag],
            height,
            top: None,
            bottom: None,
            empty: false,
        }
    }
}

/// Finds unresolved placeholders under `frag`, with their offsets from its
/// border-box origin. Descent stops at nested containing blocks.
fn collect_placeholders<'a>(
    frag: &mut Fragment<'a>,
    x: f32,
    y: f32,
    is_root: bool,
    out: &mut Vec<(&'a BoxNode, f32, f32)>,
) {
    if !is_root
        && frag.style.is_positioned()
        && matches!(frag.kind, FragKind::Box | FragKind::Table { .. })
    {
        return;
    }
    for child in &mut frag.children {
        let (cx, cy) = (x + child.x, y + child.y);
        if let FragKind::Placeholder(node) = child.kind {
            // Fixed boxes were extracted when the box tree was built.
            if node.style.position == Position::Absolute {
                out.push((node, cx, cy));
                child.kind = FragKind::Empty;
            }
        } else {
            collect_placeholders(child, cx, cy, false, out);
        }
    }
}
