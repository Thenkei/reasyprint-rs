//! Computed style values. All absolute lengths are in PDF points.

use std::collections::HashMap;
use std::rc::Rc;

use crate::css::syntax::Tok;

/// Points per CSS pixel.
pub const PX: f32 = 0.75;
pub const PT_PER_MM: f32 = 72.0 / 25.4;

/// Edge indices for `[top, right, bottom, left]` arrays.
pub const TOP: usize = 0;
pub const RIGHT: usize = 1;
pub const BOTTOM: usize = 2;
pub const LEFT: usize = 3;

pub use crate::effects::{OverflowAxis, Shadow, ShadowList, TransformFn, TransformList};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Len {
    /// `auto` (or `none` for max-width/max-height).
    #[default]
    Auto,
    Abs(f32),
    /// Percentage as a fraction: `50%` is `Pct(0.5)`.
    Pct(f32),
    /// A `calc()` sum of a length and a percentage, `abs + pct × base`,
    /// which only layout can resolve.
    Calc {
        abs: f32,
        pct: f32,
    },
    /// A `min()`, `max()` or `clamp()` comparing a percentage with a length,
    /// such as `min(100%, 120mm)`, which only layout can decide. The handle
    /// is valid during the render that computed it.
    Expr(crate::css::math::ExprId),
}

impl Len {
    pub const ZERO: Len = Len::Abs(0.0);

    pub fn is_auto(self) -> bool {
        matches!(self, Len::Auto)
    }

    /// Resolves against `base`; `None` for `auto`.
    pub fn resolve(self, base: f32) -> Option<f32> {
        match self {
            Len::Auto => None,
            Len::Abs(v) => Some(v),
            Len::Pct(p) => Some(p * base),
            Len::Calc { abs, pct } => Some(abs + pct * base),
            Len::Expr(id) => Some(crate::css::math::resolve(id, base)),
        }
    }

    /// Resolves against an optional base: percentages of an indefinite size are `auto`.
    pub fn resolve_opt(self, base: Option<f32>) -> Option<f32> {
        match self {
            Len::Auto => None,
            Len::Abs(v) => Some(v),
            Len::Pct(p) => base.map(|b| p * b),
            Len::Calc { abs, pct } => base.map(|b| abs + pct * b),
            Len::Expr(id) => base.map(|b| crate::css::math::resolve(id, b)),
        }
    }

    pub fn or_zero(self, base: f32) -> f32 {
        self.resolve(base).unwrap_or(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl Color {
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const TRANSPARENT: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0.0,
    };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 1.0 }
    }

    pub fn is_visible(self) -> bool {
        self.a > 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    ListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    TableCaption,
    Contents,
}

impl Display {
    pub fn is_inline_level(self) -> bool {
        matches!(
            self,
            Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    /// Like `none`, except in the collapsing border model, where it
    /// suppresses every border it conflicts with.
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
}

impl BorderStyle {
    /// `none` or `hidden`: no border is drawn and it takes no space.
    pub fn is_none(self) -> bool {
        matches!(self, BorderStyle::None | BorderStyle::Hidden)
    }
}

/// One side of a border with its color resolved: what the collapsing
/// border model compares and moves between boxes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderSide {
    pub style: BorderStyle,
    pub width: f32,
    pub color: Color,
}

impl BorderSide {
    /// Used width: zero for `none` and `hidden`.
    pub fn used_width(&self) -> f32 {
        if self.style.is_none() {
            0.0
        } else {
            self.width
        }
    }

    /// The same side, not drawn: another box draws this edge.
    pub fn undrawn(self) -> BorderSide {
        BorderSide {
            style: BorderStyle::None,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontStyle {
    Normal,
    Italic,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Length(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    /// The line-start edge of the block's `direction` (the initial value).
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
}

/// `hyphens` (CSS Text 3 §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hyphens {
    /// No hyphenation at all: soft hyphens are not break opportunities.
    None,
    /// Words break at soft hyphens (U+00AD) only.
    Manual,
    /// Words also break where the language's hyphenation patterns allow.
    Auto,
}

/// `direction` (CSS Writing Modes 3 §2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}

/// `unicode-bidi` (CSS Writing Modes 3 §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnicodeBidi {
    Normal,
    Embed,
    Isolate,
    BidiOverride,
    IsolateOverride,
    Plaintext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
}

impl WhiteSpace {
    pub fn collapses(self) -> bool {
        matches!(
            self,
            WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
        )
    }

    pub fn wraps(self) -> bool {
        !matches!(self, WhiteSpace::Nowrap | WhiteSpace::Pre)
    }

    pub fn preserves_newlines(self) -> bool {
        matches!(
            self,
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowWrap {
    Normal,
    /// `break-word`: breaks anywhere to avoid overflow, without affecting min-content.
    BreakWord,
    /// `anywhere`: as `break-word`, and min-content shrinks accordingly.
    Anywhere,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Length(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Auto,
    Avoid,
    /// Any forced page break (`page`, `always`, `left`, `right`, ...).
    Page,
    /// A forced column break; it has no effect outside a multi-column container.
    Column,
    /// `avoid-column`: only column breaks are avoided.
    AvoidColumn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// `auto` for align-self, `normal` otherwise.
    Auto,
    Stretch,
    Start,
    End,
    Center,
    Baseline,
    /// `left` and `right` of `justify-self` and `justify-items`: physical
    /// edges, the inline start or end depending on the direction.
    Left,
    Right,
}

/// What `start` and `end` of `justify-content` are relative to in a flex
/// container (CSS Box Alignment 3 §4): the flex container's main axis
/// (`flex-start`, `flex-end`, `normal`), the writing mode (`start`, `end`),
/// or the page (`left`, `right`, which behave as `start` on a column's
/// main axis).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JustifyAnchor {
    #[default]
    Flex,
    Inline,
    Physical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    /// `normal` or `stretch`: packs flex items at the start; in a grid it
    /// also lets `auto` tracks absorb the free space.
    Normal,
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// `flex-wrap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    /// Lines stack from the cross-end edge (the bottom of a row container).
    WrapReverse,
}

/// `align-content`: how the lines of a multi-line flex container (or the
/// tracks of a grid) are packed along the cross axis when space is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignContent {
    /// `normal`: behaves as `stretch` in flex and grid containers.
    Normal,
    Stretch,
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// `column-fill`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnFill {
    Balance,
    Auto,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TargetRef {
    Url(String),
    Attr(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentItem {
    Text(String),
    Counter(String, CounterStyle),
    Counters(String, String, CounterStyle),
    TargetCounter(TargetRef, String, CounterStyle),
    Attr(String),
    /// `string(name)`, valid in margin boxes.
    NamedString(String),
    /// `element(name)`, valid in margin boxes.
    Element(String),
    /// `content()` inside `string-set`.
    Contents,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Normal,
    None,
    Items(Rc<Vec<ContentItem>>),
}

/// One side of a track sizing function (CSS Grid §7.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackBreadth {
    /// `<length-percentage>`; never `auto`.
    Length(Len),
    /// `<flex>`: a share of the space the other tracks leave.
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

/// A track sizing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackSize {
    /// `minmax(min, max)`; a lone breadth is stored as its `minmax()`
    /// equivalent (`1fr` is `minmax(auto, 1fr)`).
    MinMax(TrackBreadth, TrackBreadth),
    /// `fit-content(<length-percentage>)`.
    FitContent(Len),
}

impl TrackSize {
    pub const AUTO: TrackSize = TrackSize::MinMax(TrackBreadth::Auto, TrackBreadth::Auto);
}

/// One component of a track list, in source order. `repeat(<n>, ...)` is
/// expanded when parsed; only automatic repetitions survive as a node.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackItem {
    /// A name for the grid line at this position.
    Line(String),
    Track(TrackSize),
    /// `repeat(auto-fill | auto-fit, ...)`; `fit` collapses empty repetitions.
    AutoRepeat {
        fit: bool,
        items: Vec<TrackItem>,
    },
}

/// A grid line reference from the placement properties (CSS Grid §8.3).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum GridLine {
    #[default]
    Auto,
    /// A line number, counted from the end when negative; never zero.
    Line(i32),
    /// A line name (or named area), with the optional occurrence to pick.
    Named(String, Option<i32>),
    Span(u32),
    /// `span <name> <n>`: up to the n-th line of that name.
    SpanNamed(String, u32),
}

/// A named area of `grid-template-areas`, as half-open track ranges.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedArea {
    pub name: String,
    pub rows: (usize, usize),
    pub columns: (usize, usize),
}

/// Every grid property of a box, container and item side alike. Boxes that
/// set none share `None` in [`Style::grid`], so the common case costs a
/// pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridStyle {
    pub template_columns: Vec<TrackItem>,
    pub template_rows: Vec<TrackItem>,
    pub areas: Vec<NamedArea>,
    /// Rows and columns that `grid-template-areas` spans.
    pub area_rows: usize,
    pub area_columns: usize,
    /// Empty stands for a single `auto` track.
    pub auto_columns: Vec<TrackSize>,
    pub auto_rows: Vec<TrackSize>,
    /// `grid-auto-flow: column`.
    pub flow_column: bool,
    /// `grid-auto-flow: dense`.
    pub dense: bool,
    pub row_start: GridLine,
    pub column_start: GridLine,
    pub row_end: GridLine,
    pub column_end: GridLine,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BgPosition {
    /// Alignment fraction: 0 is start, 1 is end.
    pub fraction: f32,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BgSize {
    Auto,
    Cover,
    Contain,
    Explicit(Len, Len),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
}

#[derive(Clone, Debug)]
pub struct Style {
    // ---- inherited ----
    pub color: Color,
    pub font_family: Rc<Vec<String>>,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub line_height: LineHeight,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub text_align: TextAlign,
    pub text_transform: TextTransform,
    pub text_indent: Len,
    pub white_space: WhiteSpace,
    pub overflow_wrap: OverflowWrap,
    pub hyphens: Hyphens,
    /// `hyphenate-character`; `None` is `auto`.
    pub hyphenate_character: Option<Rc<str>>,
    /// `hyphenate-limit-chars`: minimum characters in the word, before and
    /// after the break; zero is `auto`.
    pub hyphenate_limit_chars: [u8; 3],
    pub direction: Direction,
    /// `font-variant-numeric: tabular-nums`.
    pub tabular_nums: bool,
    pub list_style_type: CounterStyle,
    pub orphans: u32,
    pub widows: u32,
    pub border_collapse: bool,
    pub border_spacing: (f32, f32),
    pub visible: bool,
    /// Propagated to descendants like an inherited property, which matches the
    /// visual result of CSS decoration propagation for in-flow content.
    pub underline: bool,
    pub line_through: bool,
    pub page: Option<Rc<str>>,
    pub lang: Option<Rc<str>>,
    pub custom: Rc<HashMap<String, Vec<Tok>>>,

    // ---- not inherited ----
    pub display: Display,
    pub position: Position,
    /// `position: running(name)`.
    pub running: Option<Rc<str>>,
    pub float: Float,
    /// `[top, right, bottom, left]`.
    pub inset: [Len; 4],
    pub width: Len,
    pub height: Len,
    pub min_width: Len,
    pub min_height: Len,
    pub max_width: Len,
    pub max_height: Len,
    pub box_sizing: BoxSizing,
    /// `column-count`; `None` is `auto`.
    pub column_count: Option<u32>,
    /// `column-width` in points; `None` is `auto`.
    pub column_width: Option<f32>,
    /// `column-gap: normal`, which is 1em between columns but zero in flex
    /// and grid containers; `gap.1` holds the length otherwise.
    pub column_gap_normal: bool,
    pub column_rule_width: f32,
    pub column_rule_style: BorderStyle,
    /// `None` is `currentColor`.
    pub column_rule_color: Option<Color>,
    pub column_fill: ColumnFill,
    /// `column-span: all`.
    pub column_span_all: bool,
    pub margin: [Len; 4],
    pub padding: [Len; 4],
    pub border_width: [f32; 4],
    pub border_style: [BorderStyle; 4],
    /// `None` is `currentColor`.
    pub border_color: [Option<Color>; 4],
    /// Horizontal and vertical radii for top-left, top-right, bottom-right, bottom-left.
    pub border_radius: [(Len, Len); 4],
    pub background_color: Color,
    pub background_image: Option<Rc<str>>,
    pub background_position: (BgPosition, BgPosition),
    pub background_size: BgSize,
    pub background_repeat: bool,
    pub vertical_align: VAlign,
    pub unicode_bidi: UnicodeBidi,
    pub opacity: f32,
    /// Whether the box is a scroll container, which makes it a block
    /// formatting context root. Derived from `overflow_axes`.
    pub overflow: Overflow,
    /// Specified `[overflow-x, overflow-y]`; see [`Style::clips`].
    pub overflow_axes: [OverflowAxis; 2],
    /// `None` is `transform: none`.
    pub transform: Option<TransformList>,
    pub transform_origin: (Len, Len),
    /// `None` is `box-shadow: none`.
    pub box_shadow: Option<ShadowList>,
    pub flex_direction: FlexDirection,
    /// `flex-direction: row-reverse | column-reverse`: the main axis runs
    /// from the right (or bottom) edge.
    pub flex_reverse: bool,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Len,
    pub order: i32,
    pub align_items: Align,
    pub align_self: Align,
    pub justify_content: Justify,
    pub justify_anchor: JustifyAnchor,
    pub align_content: AlignContent,
    /// `(row-gap, column-gap)`.
    pub gap: (f32, f32),
    pub table_layout_fixed: bool,
    /// Grid container and grid item properties; `None` when all are initial.
    pub grid: Option<Rc<GridStyle>>,
    /// `Auto` is `normal` (or `legacy`).
    pub justify_items: Align,
    pub justify_self: Align,
    pub break_before: Break,
    pub break_after: Break,
    pub break_inside: Break,
    pub content: Content,
    pub counter_reset: Rc<Vec<(String, i32)>>,
    pub counter_increment: Rc<Vec<(String, i32)>>,
    pub counter_set: Rc<Vec<(String, i32)>>,
    pub string_set: Rc<Vec<(String, Vec<ContentItem>)>>,
    pub bookmark_level: Option<u8>,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            color: Color::BLACK,
            font_family: Rc::new(vec!["serif".to_string()]),
            font_size: 16.0 * PX,
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            text_align: TextAlign::Start,
            text_transform: TextTransform::None,
            text_indent: Len::ZERO,
            white_space: WhiteSpace::Normal,
            overflow_wrap: OverflowWrap::Normal,
            hyphens: Hyphens::Manual,
            hyphenate_character: None,
            hyphenate_limit_chars: [0; 3],
            direction: Direction::Ltr,
            tabular_nums: false,
            list_style_type: CounterStyle::Disc,
            orphans: 2,
            widows: 2,
            border_collapse: false,
            border_spacing: (0.0, 0.0),
            visible: true,
            underline: false,
            line_through: false,
            page: None,
            lang: None,
            custom: Rc::new(HashMap::new()),

            display: Display::Inline,
            position: Position::Static,
            running: None,
            float: Float::None,
            inset: [Len::Auto; 4],
            width: Len::Auto,
            height: Len::Auto,
            min_width: Len::Auto,
            min_height: Len::Auto,
            max_width: Len::Auto,
            max_height: Len::Auto,
            box_sizing: BoxSizing::ContentBox,
            column_count: None,
            column_width: None,
            column_gap_normal: true,
            column_rule_width: 3.0 * PX,
            column_rule_style: BorderStyle::None,
            column_rule_color: None,
            column_fill: ColumnFill::Balance,
            column_span_all: false,
            margin: [Len::ZERO; 4],
            padding: [Len::ZERO; 4],
            border_width: [3.0 * PX; 4],
            border_style: [BorderStyle::None; 4],
            border_color: [None; 4],
            border_radius: [(Len::ZERO, Len::ZERO); 4],
            background_color: Color::TRANSPARENT,
            background_image: None,
            background_position: (
                BgPosition {
                    fraction: 0.0,
                    offset: 0.0,
                },
                BgPosition {
                    fraction: 0.0,
                    offset: 0.0,
                },
            ),
            background_size: BgSize::Auto,
            background_repeat: true,
            vertical_align: VAlign::Baseline,
            unicode_bidi: UnicodeBidi::Normal,
            opacity: 1.0,
            overflow: Overflow::Visible,
            overflow_axes: [OverflowAxis::Visible; 2],
            transform: None,
            transform_origin: (Len::Pct(0.5), Len::Pct(0.5)),
            box_shadow: None,
            flex_direction: FlexDirection::Row,
            flex_reverse: false,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Len::Auto,
            order: 0,
            align_items: Align::Auto,
            align_self: Align::Auto,
            justify_content: Justify::Normal,
            justify_anchor: JustifyAnchor::Flex,
            align_content: AlignContent::Normal,
            gap: (0.0, 0.0),
            table_layout_fixed: false,
            grid: None,
            justify_items: Align::Auto,
            justify_self: Align::Auto,
            break_before: Break::Auto,
            break_after: Break::Auto,
            break_inside: Break::Auto,
            content: Content::Normal,
            counter_reset: Rc::new(Vec::new()),
            counter_increment: Rc::new(Vec::new()),
            counter_set: Rc::new(Vec::new()),
            string_set: Rc::new(Vec::new()),
            bookmark_level: None,
        }
    }
}

impl Style {
    /// A fresh style for a child of `parent`: inherited properties are copied,
    /// everything else takes its initial value.
    pub fn inherit(parent: &Style) -> Style {
        Style {
            color: parent.color,
            font_family: parent.font_family.clone(),
            font_size: parent.font_size,
            font_weight: parent.font_weight,
            font_style: parent.font_style,
            line_height: parent.line_height,
            letter_spacing: parent.letter_spacing,
            word_spacing: parent.word_spacing,
            text_align: parent.text_align,
            text_transform: parent.text_transform,
            text_indent: parent.text_indent,
            white_space: parent.white_space,
            overflow_wrap: parent.overflow_wrap,
            hyphens: parent.hyphens,
            hyphenate_character: parent.hyphenate_character.clone(),
            hyphenate_limit_chars: parent.hyphenate_limit_chars,
            direction: parent.direction,
            tabular_nums: parent.tabular_nums,
            list_style_type: parent.list_style_type,
            orphans: parent.orphans,
            widows: parent.widows,
            border_collapse: parent.border_collapse,
            border_spacing: parent.border_spacing,
            visible: parent.visible,
            underline: parent.underline,
            line_through: parent.line_through,
            page: parent.page.clone(),
            lang: parent.lang.clone(),
            custom: parent.custom.clone(),
            ..Style::default()
        }
    }

    /// Style of an anonymous box wrapping content of `parent`.
    pub fn anonymous(parent: &Style, display: Display) -> Style {
        let mut style = Style::inherit(parent);
        style.display = display;
        style
    }

    /// Whether the box is the containing block of its absolutely positioned
    /// descendants: it is positioned, or transformed (CSS Transforms 1 §3).
    pub fn is_positioned(&self) -> bool {
        self.position != Position::Static || self.transform.is_some()
    }

    /// Whether the box clips its content horizontally and vertically.
    pub fn clips(&self) -> (bool, bool) {
        crate::effects::clip_axes(self.overflow_axes)
    }

    /// Used border width: zero when the border style is `none` or `hidden`.
    pub fn border(&self, edge: usize) -> f32 {
        if self.border_style[edge].is_none() {
            0.0
        } else {
            self.border_width[edge]
        }
    }

    pub fn border_color(&self, edge: usize) -> Color {
        self.border_color[edge].unwrap_or(self.color)
    }

    /// One side of the border, its color resolved against this style.
    pub fn border_side(&self, edge: usize) -> BorderSide {
        BorderSide {
            style: self.border_style[edge],
            width: self.border_width[edge],
            color: self.border_color(edge),
        }
    }

    /// Sets one side of the border, its color made explicit so that it no
    /// longer depends on the `color` of the box it moved to.
    pub fn set_border_side(&mut self, edge: usize, side: BorderSide) {
        self.border_style[edge] = side.style;
        self.border_width[edge] = side.width;
        self.border_color[edge] = Some(side.color);
    }

    pub fn has_border(&self) -> bool {
        (0..4).any(|e| self.border(e) > 0.0)
    }

    pub fn has_decoration(&self) -> bool {
        self.background_color.is_visible()
            || self.background_image.is_some()
            || self.has_border()
            || self.box_shadow.is_some()
    }

    /// Whether the cross-axis alignment for this flex item, given its
    /// container, is `stretch`.
    pub fn align_in(&self, container: &Style) -> Align {
        let align = if self.align_self == Align::Auto {
            container.align_items
        } else {
            self.align_self
        };
        if align == Align::Auto {
            Align::Stretch
        } else {
            align
        }
    }
}

/// Formats a counter value in the given style.
pub fn format_counter(value: i32, style: CounterStyle) -> String {
    match style {
        CounterStyle::None => String::new(),
        CounterStyle::Disc => "\u{2022}".to_string(),
        CounterStyle::Circle => "\u{25e6}".to_string(),
        CounterStyle::Square => "\u{25aa}".to_string(),
        CounterStyle::Decimal => value.to_string(),
        CounterStyle::DecimalLeadingZero => {
            if value < 0 {
                format!("-{:02}", -value)
            } else {
                format!("{value:02}")
            }
        }
        CounterStyle::LowerRoman => roman(value).to_lowercase(),
        CounterStyle::UpperRoman => roman(value),
        CounterStyle::LowerAlpha => alpha(value, b'a'),
        CounterStyle::UpperAlpha => alpha(value, b'A'),
    }
}

fn roman(value: i32) -> String {
    if !(1..=3999).contains(&value) {
        return value.to_string();
    }
    const TABLE: [(i32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut n = value;
    let mut out = String::new();
    for (unit, symbol) in TABLE {
        while n >= unit {
            out.push_str(symbol);
            n -= unit;
        }
    }
    out
}

fn alpha(value: i32, base: u8) -> String {
    if value < 1 {
        return value.to_string();
    }
    let mut n = value;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(base + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_formats() {
        assert_eq!(format_counter(7, CounterStyle::DecimalLeadingZero), "07");
        assert_eq!(format_counter(12, CounterStyle::DecimalLeadingZero), "12");
        assert_eq!(format_counter(1994, CounterStyle::UpperRoman), "MCMXCIV");
        assert_eq!(format_counter(4, CounterStyle::LowerRoman), "iv");
        assert_eq!(format_counter(27, CounterStyle::LowerAlpha), "aa");
        assert_eq!(format_counter(26, CounterStyle::UpperAlpha), "Z");
    }

    #[test]
    fn inheritance_resets_box_properties() {
        let parent = Style {
            color: Color::rgb(1, 2, 3),
            margin: [Len::Abs(5.0); 4],
            display: Display::Block,
            ..Style::default()
        };
        let child = Style::inherit(&parent);
        assert_eq!(child.color, Color::rgb(1, 2, 3));
        assert_eq!(child.margin, [Len::ZERO; 4]);
        assert_eq!(child.display, Display::Inline);
    }
}
