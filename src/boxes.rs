//! Box tree generation: turns the styled DOM into the tree layout consumes.
//!
//! This is where CSS's structural fix-ups happen: anonymous block and table
//! boxes, blockification, pseudo-elements, list markers, counters, and the
//! extraction of out-of-flow boxes that belong to the page (fixed and running
//! elements).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::css::cascade::{Matched, Stylist};
use crate::css::selector::PseudoElement;
use crate::diag;
use crate::dom::{Dom, NodeData, NodeId};
use crate::layout::inline::InlineContent;
use crate::resources::{ImageData, Resources};
use crate::style::*;

/// A piece of text; page-dependent pieces are resolved once pages are known.
#[derive(Clone, Debug, PartialEq)]
pub enum TextPart {
    Lit(String),
    /// `counter(page)`.
    Page(CounterStyle),
    /// `counter(pages)`.
    Pages(CounterStyle),
    /// `target-counter(#id, page)`.
    TargetPage(String, CounterStyle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKind {
    Header,
    Body,
    Footer,
}

/// What a table box carries beyond its style.
pub struct TableBox {
    /// Column widths declared by `<col>` elements, one entry per column.
    pub columns: Vec<Len>,
    /// Under `border-collapse: collapse`, the table's own border. It is
    /// taken out of the table's style, so that the table box neither takes
    /// space for it nor paints it, and resolved against the borders of the
    /// cells on the table's edges instead.
    pub collapsed_border: Option<Box<[BorderSide; 4]>>,
}

pub enum BoxKind {
    /// A block container. Its children are either all block-level or all inline-level.
    Block,
    Inline,
    Text(Vec<TextPart>),
    LineBreak,
    Replaced(Rc<ImageData>),
    Flex,
    Grid,
    Table(TableBox),
    RowGroup(GroupKind),
    Row,
    Cell {
        colspan: usize,
        rowspan: usize,
    },
    /// Zero-size marker recording where a running element was taken from.
    RunningAnchor(usize),
}

pub struct BoxNode {
    pub style: Rc<Style>,
    pub kind: BoxKind,
    pub children: Vec<BoxNode>,
    /// The element that generated this box, or the text node a text box
    /// renders; `None` for anonymous boxes and generated content.
    pub node: Option<NodeId>,
    /// Outside list marker, positioned beside the principal box.
    pub marker: Option<Box<BoxNode>>,
    /// Shaped inline content, cached per layout generation.
    pub inline_cache: RefCell<Option<(u32, Rc<InlineContent>)>>,
}

impl BoxNode {
    pub fn new(
        style: Rc<Style>,
        kind: BoxKind,
        children: Vec<BoxNode>,
        node: Option<NodeId>,
    ) -> BoxNode {
        BoxNode {
            style,
            kind,
            children,
            node,
            marker: None,
            inline_cache: RefCell::new(None),
        }
    }

    pub fn is_inline_level(&self) -> bool {
        match self.kind {
            BoxKind::Inline | BoxKind::Text(_) | BoxKind::LineBreak => true,
            BoxKind::Block
            | BoxKind::Replaced(_)
            | BoxKind::Flex
            | BoxKind::Grid
            | BoxKind::Table(_) => self.style.display.is_inline_level(),
            _ => false,
        }
    }

    /// Text and inline boxes share their parent's style object, so box-level
    /// properties are only meaningful on boxes that own their style.
    fn owns_box_properties(&self) -> bool {
        !matches!(
            self.kind,
            BoxKind::Text(_) | BoxKind::LineBreak | BoxKind::Inline | BoxKind::RunningAnchor(_)
        )
    }

    pub fn is_out_of_flow(&self) -> bool {
        self.owns_box_properties()
            && matches!(self.style.position, Position::Absolute | Position::Fixed)
    }

    pub fn is_float(&self) -> bool {
        self.owns_box_properties() && self.style.float != Float::None && !self.is_out_of_flow()
    }

    /// Whether a block container lays its children out as inline content.
    pub fn has_inline_children(&self) -> bool {
        // `block_children` guarantees a block container never mixes levels,
        // so one inline-level (or floated) child settles the question.
        self.children
            .iter()
            .any(|c| !c.is_out_of_flow() && (c.is_inline_level() || c.is_float()))
    }

    fn is_collapsible_whitespace(&self) -> bool {
        match &self.kind {
            BoxKind::Text(parts) => {
                self.style.white_space.collapses()
                    && parts.iter().all(|part| match part {
                        TextPart::Lit(text) => text
                            .chars()
                            .all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')),
                        _ => false,
                    })
            }
            _ => false,
        }
    }
}

pub struct RunningElement {
    pub name: String,
    pub root: BoxNode,
}

pub struct BoxTree {
    pub root: BoxNode,
    /// `position: fixed` boxes, repeated on every page.
    pub fixed: Vec<BoxNode>,
    pub running: Vec<RunningElement>,
    /// `string-set` assignments by element.
    pub strings: HashMap<NodeId, Vec<(String, String)>>,
    /// Some in-flow text depends on page numbers: layout needs a second pass.
    pub has_dynamic_flow_text: bool,
    pub title: Option<String>,
    pub lang: Option<String>,
    /// Background of the root element or body, painted across each page.
    pub canvas_background: Color,
}

pub fn build(dom: &Dom, stylist: &Stylist, resources: &Resources) -> Option<BoxTree> {
    let root_node = dom.root_element()?;
    let mut builder = Builder {
        dom,
        stylist,
        resources,
        counters: HashMap::new(),
        scopes: vec![Vec::new()],
        fixed: Vec::new(),
        running: Vec::new(),
        strings: HashMap::new(),
        dynamic_flow_text: false,
        in_page_context: 0,
        in_transform: 0,
        canvas_background: Color::TRANSPARENT,
    };
    let initial = Rc::new(Style::default());
    let mut boxes = builder.element(root_node, &initial, Blockify::Yes);
    let root = if boxes.len() == 1 && matches!(boxes[0].kind, BoxKind::Block) {
        boxes.remove(0)
    } else {
        // `display: none` or an exotic display on the root: wrap what exists.
        let style = Style {
            display: Display::Block,
            ..Style::default()
        };
        BoxNode::new(
            Rc::new(style),
            BoxKind::Block,
            block_children(boxes, &initial),
            None,
        )
    };
    let title = dom
        .find_tag("title")
        .map(|t| {
            dom.text_content(t)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|t| !t.is_empty());
    let lang = dom
        .element(root_node)
        .and_then(|el| el.attr("lang"))
        .map(str::to_string)
        .filter(|l| !l.is_empty());
    Some(BoxTree {
        root,
        fixed: builder.fixed,
        running: builder.running,
        strings: builder.strings,
        has_dynamic_flow_text: builder.dynamic_flow_text,
        title,
        lang,
        canvas_background: builder.canvas_background,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Blockify {
    Yes,
    No,
}

struct Builder<'a> {
    dom: &'a Dom,
    stylist: &'a Stylist,
    resources: &'a Resources,
    counters: HashMap<String, Vec<i32>>,
    /// Counters created by the children of each open element.
    scopes: Vec<Vec<String>>,
    fixed: Vec<BoxNode>,
    running: Vec<RunningElement>,
    strings: HashMap<NodeId, Vec<(String, String)>>,
    dynamic_flow_text: bool,
    /// Depth inside fixed/running subtrees, whose text is resolved per page.
    in_page_context: u32,
    /// Depth inside transformed boxes.
    in_transform: u32,
    canvas_background: Color,
}

impl Builder<'_> {
    fn element(
        &mut self,
        node: NodeId,
        parent_style: &Rc<Style>,
        blockify: Blockify,
    ) -> Vec<BoxNode> {
        let Some(el) = self.dom.element(node) else {
            return Vec::new();
        };
        let matched = self.stylist.matched(self.dom, node);
        let mut style = self
            .stylist
            .element_style(&matched, el.attr("style"), parent_style);
        if style.display == Display::None {
            return Vec::new();
        }
        // The content language is inherited down the tree like a property
        // (HTML §3.2.6.2); it selects the hyphenation patterns.
        if let Some(lang) = el.attr("lang").or_else(|| el.attr("xml:lang")) {
            let lang = lang.trim();
            style.lang = (!lang.is_empty()).then(|| Rc::from(lang));
        }
        // `dir="auto"` takes the direction of the element's first strong
        // character (HTML §3.2.6.4); the UA sheet maps the other values.
        let auto_direction = match el.attr("dir") {
            Some(dir) => dir.trim().eq_ignore_ascii_case("auto"),
            // `<bdi>` defaults to `dir="auto"`.
            None => el.tag == "bdi" && !el.svg,
        };
        if auto_direction {
            let text = self.dom.text_content(node);
            style.direction = match unicode_bidi::get_base_direction(text.as_str()) {
                unicode_bidi::Direction::Rtl => Direction::Rtl,
                _ => Direction::Ltr,
            };
        }

        if !el.svg {
            match el.tag.as_str() {
                "html" | "body" => {
                    if style.background_color.is_visible() && !self.canvas_background.is_visible() {
                        self.canvas_background = style.background_color;
                        style.background_color = Color::TRANSPARENT;
                    }
                    // `overflow` on the root (or the body) belongs to the
                    // viewport (CSS Overflow 3 §3.3), which pages do not
                    // clip: the content flows on to the next page.
                    style.overflow = Overflow::Visible;
                    style.overflow_axes = [OverflowAxis::Visible; 2];
                    // These two boxes span every page of the document, and
                    // a transformed box cannot be split across pages.
                    if style.transform.take().is_some() {
                        diag::warn("transform on the root or body element is not supported");
                    }
                }
                "br" => {
                    return vec![BoxNode::new(
                        parent_style.clone(),
                        BoxKind::LineBreak,
                        Vec::new(),
                        None,
                    )];
                }
                _ => {}
            }
        }

        // A transformed ancestor is the containing block of fixed
        // descendants too (CSS Transforms 1 §3): they are then positioned
        // like absolute boxes instead of repeating on every page.
        if style.position == Position::Fixed && self.in_transform > 0 {
            style.position = Position::Absolute;
        }
        let out_of_flow = matches!(style.position, Position::Absolute | Position::Fixed)
            || style.running.is_some();
        if blockify == Blockify::Yes || out_of_flow || style.float != Float::None {
            style.display = match style.display {
                Display::Inline | Display::InlineBlock => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineGrid => Display::Grid,
                other => other,
            };
        }
        if out_of_flow {
            style.float = Float::None;
        }

        self.apply_counters(&style, el.tag.as_str(), node);
        let page_scoped = style.position == Position::Fixed || style.running.is_some();
        if page_scoped {
            self.in_page_context += 1;
        }
        let style = Rc::new(style);
        self.record_string_set(node, &style);

        // Non-replaced inline boxes are not transformable (CSS Transforms 1
        // §2). Table rows and row groups are, but they are split across
        // pages, which a transformed box cannot be.
        let unbreakable = !matches!(
            style.display,
            Display::TableRow
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
        );
        if style.transform.is_some() && !unbreakable {
            diag::warn("transform on table rows and row groups is not supported");
        }
        if style.display == Display::Table && style.clips() != (false, false) {
            diag::warn("overflow on a table does not clip its content");
        }
        let transformed =
            style.transform.is_some() && unbreakable && style.display != Display::Inline;
        if transformed {
            self.in_transform += 1;
        }
        let boxes = self.generate(node, &matched, style.clone());
        if transformed {
            self.in_transform -= 1;
        }

        if page_scoped {
            self.in_page_context -= 1;
        }
        if style.position == Position::Fixed {
            self.fixed.extend(boxes);
            return Vec::new();
        }
        if let Some(name) = &style.running {
            let mut anchors = Vec::new();
            for root in boxes {
                let index = self.running.len();
                self.running.push(RunningElement {
                    name: name.to_string(),
                    root,
                });
                let mut anchor_style = Style::inherit(parent_style);
                anchor_style.display = Display::Block;
                anchors.push(BoxNode::new(
                    Rc::new(anchor_style),
                    BoxKind::RunningAnchor(index),
                    Vec::new(),
                    Some(node),
                ));
            }
            return anchors;
        }
        boxes
    }

    /// Builds the box (or boxes, when an inline is split by blocks) of an element.
    fn generate(&mut self, node: NodeId, matched: &Matched, style: Rc<Style>) -> Vec<BoxNode> {
        let el = self.dom.element(node).expect("element");

        // Replaced elements.
        let replaced = if el.svg && el.tag.eq_ignore_ascii_case("svg") {
            Some(self.resources.svg_from_str(
                &self.dom.serialize_svg(node),
                &style.font_family,
                style.font_size,
            ))
        } else if !el.svg && el.tag == "img" {
            Some(el.attr("src").and_then(|src| self.resources.image(src)))
        } else {
            None
        };
        if let Some(image) = replaced {
            let Some(image) = image else {
                // Undecodable image: render the alternative text, if any.
                let alt = el.attr("alt").unwrap_or("").to_string();
                if alt.is_empty() {
                    return Vec::new();
                }
                return vec![BoxNode::new(
                    style,
                    BoxKind::Text(vec![TextPart::Lit(alt)]),
                    Vec::new(),
                    Some(node),
                )];
            };
            let mut style = (*style).clone();
            // Presentational size attributes act as low-priority hints.
            if !el.svg {
                for (attr, slot) in [("width", &mut style.width), ("height", &mut style.height)] {
                    if slot.is_auto()
                        && let Some(px) = el.attr(attr).and_then(|v| v.trim().parse::<f32>().ok())
                    {
                        *slot = Len::Abs(px * PX);
                    }
                }
            }
            if style.display == Display::Inline {
                style.display = Display::InlineBlock;
            }
            return vec![BoxNode::new(
                Rc::new(style),
                BoxKind::Replaced(image),
                Vec::new(),
                Some(node),
            )];
        }

        self.scopes.push(Vec::new());
        let mut children = Vec::new();
        let child_blockify = if matches!(
            style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        ) {
            Blockify::Yes
        } else {
            Blockify::No
        };
        // `::before` and `::after` are children like any other: in a flex or
        // grid container each is an item of its own (css-flexbox-1 §4).
        if let Some(before) =
            self.pseudo(node, matched, PseudoElement::Before, &style, child_blockify)
        {
            children.push(before);
        }
        for &child in &self.dom.nodes[node].children {
            match &self.dom.nodes[child].data {
                NodeData::Text(text) => {
                    // The text node itself, so that tagged PDF can file each
                    // run under the node it renders.
                    children.push(BoxNode::new(
                        style.clone(),
                        BoxKind::Text(vec![TextPart::Lit(text.clone())]),
                        Vec::new(),
                        Some(child),
                    ));
                }
                NodeData::Element(_) => {
                    children.extend(self.element(child, &style, child_blockify))
                }
                NodeData::Document => {}
            }
        }
        if let Some(after) =
            self.pseudo(node, matched, PseudoElement::After, &style, child_blockify)
        {
            children.push(after);
        }
        self.close_scope();

        match style.display {
            Display::Contents => children,
            Display::Inline => split_inline(style, children, node),
            Display::Flex | Display::InlineFlex => {
                vec![BoxNode::new(
                    style.clone(),
                    BoxKind::Flex,
                    flex_items(children, &style),
                    Some(node),
                )]
            }
            Display::Grid | Display::InlineGrid => {
                vec![BoxNode::new(
                    style.clone(),
                    BoxKind::Grid,
                    flex_items(children, &style),
                    Some(node),
                )]
            }
            Display::Table => {
                let columns = declared_columns(self.dom, self.stylist, node, &style);
                vec![table_from_parts(style, children, Some(node), columns)]
            }
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup => {
                let kind = match style.display {
                    Display::TableHeaderGroup => GroupKind::Header,
                    Display::TableFooterGroup => GroupKind::Footer,
                    _ => GroupKind::Body,
                };
                let rows = table_rows(children, &style);
                vec![BoxNode::new(
                    style,
                    BoxKind::RowGroup(kind),
                    rows,
                    Some(node),
                )]
            }
            Display::TableRow => {
                let cells = table_cells(children, &style);
                vec![BoxNode::new(style, BoxKind::Row, cells, Some(node))]
            }
            Display::TableCell => {
                let span = |name: &str| table_span(name, el.attr(name));
                let kind = BoxKind::Cell {
                    colspan: span("colspan"),
                    rowspan: span("rowspan"),
                };
                let children = block_children(children, &style);
                vec![BoxNode::new(style, kind, children, Some(node))]
            }
            Display::TableColumn | Display::TableColumnGroup => {
                // Columns only carry widths; `build_table` reads them from the DOM.
                Vec::new()
            }
            Display::TableCaption => {
                diag::warn("table captions are laid out as plain blocks");
                let mut style = (*style).clone();
                style.display = Display::Block;
                let style = Rc::new(style);
                let children = block_children(children, &style);
                vec![BoxNode::new(style, BoxKind::Block, children, Some(node))]
            }
            Display::Block | Display::InlineBlock | Display::ListItem => {
                let marker = if style.display == Display::ListItem {
                    self.marker(node, matched, &style)
                } else {
                    None
                };
                let children = block_children(children, &style);
                let mut block = BoxNode::new(style, BoxKind::Block, children, Some(node));
                block.marker = marker.map(Box::new);
                vec![block]
            }
            Display::None => Vec::new(),
        }
    }

    fn pseudo(
        &mut self,
        node: NodeId,
        matched: &Matched,
        which: PseudoElement,
        parent: &Rc<Style>,
        blockify: Blockify,
    ) -> Option<BoxNode> {
        let mut style = self.stylist.pseudo_style(matched, which, parent)?;
        let Content::Items(items) = style.content.clone() else {
            return None;
        };
        if style.display == Display::None {
            return None;
        }
        self.apply_counters(&style, "", node);
        let out_of_flow = matches!(style.position, Position::Absolute | Position::Fixed);
        if blockify == Blockify::Yes || out_of_flow || style.float != Float::None {
            style.display = match style.display {
                Display::Inline | Display::InlineBlock => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineGrid => Display::Grid,
                other => other,
            };
        }
        if out_of_flow {
            style.float = Float::None;
        }
        let style = Rc::new(style);
        let parts = self.resolve_content(&items, node);
        let text = if parts.is_empty() {
            Vec::new()
        } else {
            vec![BoxNode::new(
                style.clone(),
                BoxKind::Text(parts),
                Vec::new(),
                None,
            )]
        };
        Some(match style.display {
            Display::Inline => BoxNode::new(style, BoxKind::Inline, text, None),
            Display::Flex | Display::InlineFlex => {
                let items = flex_items(text, &style);
                BoxNode::new(style, BoxKind::Flex, items, None)
            }
            Display::Grid | Display::InlineGrid => {
                let items = flex_items(text, &style);
                BoxNode::new(style, BoxKind::Grid, items, None)
            }
            _ => {
                let children = block_children(text, &style);
                BoxNode::new(style, BoxKind::Block, children, None)
            }
        })
    }

    /// Builds the `::marker` box of a list item.
    fn marker(
        &mut self,
        node: NodeId,
        matched: &Matched,
        item_style: &Rc<Style>,
    ) -> Option<BoxNode> {
        let mut style = self
            .stylist
            .pseudo_style(matched, PseudoElement::Marker, item_style)
            .unwrap_or_else(|| Style::inherit(item_style));
        let parts = match &style.content {
            Content::None => return None,
            Content::Items(items) => self.resolve_content(&items.clone(), node),
            Content::Normal => {
                let value = self.counter_value("list-item");
                let text = match item_style.list_style_type {
                    CounterStyle::None => return None,
                    CounterStyle::Disc | CounterStyle::Circle | CounterStyle::Square => {
                        format!("{} ", format_counter(value, item_style.list_style_type))
                    }
                    numeric => format!("{}. ", format_counter(value, numeric)),
                };
                vec![TextPart::Lit(text)]
            }
        };
        style.display = Display::Block;
        style.white_space = WhiteSpace::Pre;
        style.text_transform = TextTransform::None;
        style.tabular_nums = true;
        let style = Rc::new(style);
        let text = BoxNode::new(style.clone(), BoxKind::Text(parts), Vec::new(), None);
        Some(BoxNode::new(style, BoxKind::Block, vec![text], None))
    }

    // ---- counters ----

    fn apply_counters(&mut self, style: &Style, tag: &str, node: NodeId) {
        let el = self.dom.element(node);
        for (name, value) in style.counter_reset.iter() {
            self.reset_counter(name, *value);
        }
        if !tag.is_empty() {
            match tag {
                "ol" | "ul" | "menu" => {
                    let start = el
                        .and_then(|e| e.attr("start"))
                        .and_then(|v| v.trim().parse::<i32>().ok())
                        .unwrap_or(1);
                    // Registered in the scope that contains the list, like any reset.
                    self.reset_counter("list-item", start - 1);
                }
                _ => {}
            }
            if style.display == Display::ListItem {
                match el
                    .and_then(|e| e.attr("value"))
                    .and_then(|v| v.trim().parse::<i32>().ok())
                {
                    Some(value) => self.set_counter("list-item", value),
                    None => self.increment_counter("list-item", 1),
                }
            }
        }
        for (name, value) in style.counter_set.iter() {
            self.set_counter(name, *value);
        }
        for (name, value) in style.counter_increment.iter() {
            self.increment_counter(name, *value);
        }
    }

    fn reset_counter(&mut self, name: &str, value: i32) {
        let scope = self.scopes.last_mut().expect("scope");
        let stack = self.counters.entry(name.to_string()).or_default();
        if scope.iter().any(|n| n == name) {
            if let Some(top) = stack.last_mut() {
                *top = value;
            }
        } else {
            scope.push(name.to_string());
            stack.push(value);
        }
    }

    fn set_counter(&mut self, name: &str, value: i32) {
        match self.counters.get_mut(name).and_then(|s| s.last_mut()) {
            Some(top) => *top = value,
            None => self.reset_counter(name, value),
        }
    }

    fn increment_counter(&mut self, name: &str, by: i32) {
        match self.counters.get_mut(name).and_then(|s| s.last_mut()) {
            Some(top) => *top += by,
            None => self.reset_counter(name, by),
        }
    }

    fn counter_value(&self, name: &str) -> i32 {
        self.counters
            .get(name)
            .and_then(|s| s.last())
            .copied()
            .unwrap_or(0)
    }

    fn close_scope(&mut self) {
        for name in self.scopes.pop().unwrap_or_default() {
            if let Some(stack) = self.counters.get_mut(&name) {
                stack.pop();
            }
        }
    }

    // ---- generated content ----

    fn resolve_content(&mut self, items: &[ContentItem], node: NodeId) -> Vec<TextPart> {
        let mut parts: Vec<TextPart> = Vec::new();
        let push_text = |parts: &mut Vec<TextPart>, text: String| {
            if text.is_empty() {
                return;
            }
            match parts.last_mut() {
                Some(TextPart::Lit(last)) => last.push_str(&text),
                _ => parts.push(TextPart::Lit(text)),
            }
        };
        for item in items {
            match item {
                ContentItem::Text(text) => push_text(&mut parts, text.clone()),
                ContentItem::Attr(name) => {
                    let value = self
                        .dom
                        .element(node)
                        .and_then(|el| el.attr(name))
                        .unwrap_or("");
                    push_text(&mut parts, value.to_string());
                }
                ContentItem::Counter(name, style) => match name.as_str() {
                    "page" => parts.push(TextPart::Page(*style)),
                    "pages" => parts.push(TextPart::Pages(*style)),
                    _ => push_text(&mut parts, format_counter(self.counter_value(name), *style)),
                },
                ContentItem::Counters(name, separator, style) => {
                    let values = self.counters.get(name).cloned().unwrap_or_default();
                    let text = values
                        .iter()
                        .map(|v| format_counter(*v, *style))
                        .collect::<Vec<_>>()
                        .join(separator);
                    push_text(&mut parts, text);
                }
                ContentItem::TargetCounter(target, counter, style) => {
                    let url = match target {
                        TargetRef::Url(url) => url.clone(),
                        TargetRef::Attr(attr) => self
                            .dom
                            .element(node)
                            .and_then(|el| el.attr(attr))
                            .unwrap_or("")
                            .to_string(),
                    };
                    match (url.strip_prefix('#'), counter.as_str()) {
                        (Some(id), "page") => {
                            parts.push(TextPart::TargetPage(id.to_string(), *style))
                        }
                        _ => diag::warn(format!(
                            "target-counter({url}, {counter}) is not supported: only `page` on local anchors"
                        )),
                    }
                }
                ContentItem::Contents => {
                    let text = self.dom.text_content(node);
                    push_text(
                        &mut parts,
                        text.split_whitespace().collect::<Vec<_>>().join(" "),
                    );
                }
                ContentItem::NamedString(_) | ContentItem::Element(_) => {
                    diag::warn("string() and element() are only valid in page margin boxes");
                }
            }
        }
        let dynamic = parts.iter().any(|p| !matches!(p, TextPart::Lit(_)));
        if dynamic && self.in_page_context == 0 {
            self.dynamic_flow_text = true;
        }
        parts
    }

    fn record_string_set(&mut self, node: NodeId, style: &Style) {
        if style.string_set.is_empty() {
            return;
        }
        let mut assignments = Vec::new();
        for (name, items) in style.string_set.iter() {
            let text: String = self
                .resolve_content(items, node)
                .into_iter()
                .filter_map(|part| match part {
                    TextPart::Lit(text) => Some(text),
                    _ => None,
                })
                .collect();
            assignments.push((name.clone(), text));
        }
        self.strings.insert(node, assignments);
    }
}

fn anonymous(
    parent: &Rc<Style>,
    display: Display,
    kind: BoxKind,
    children: Vec<BoxNode>,
) -> BoxNode {
    BoxNode::new(
        Rc::new(Style::anonymous(parent, display)),
        kind,
        children,
        None,
    )
}

/// Normalizes the children of a block container: when block-level and
/// inline-level boxes are mixed, inline runs are wrapped in anonymous blocks;
/// whitespace-only runs between blocks disappear.
fn block_children(children: Vec<BoxNode>, parent: &Rc<Style>) -> Vec<BoxNode> {
    // Table parts without a table parent get an anonymous table.
    let children = wrap_stray_table_parts(children, parent);

    let has_block = children
        .iter()
        .any(|c| !c.is_inline_level() && !c.is_out_of_flow() && !c.is_float());
    if !has_block {
        return children;
    }
    let mut out = Vec::new();
    let mut run: Vec<BoxNode> = Vec::new();
    let flush = |run: &mut Vec<BoxNode>, out: &mut Vec<BoxNode>| {
        if run.is_empty() {
            return;
        }
        let boxes = std::mem::take(run);
        if boxes.iter().all(|b| b.is_collapsible_whitespace()) {
            return;
        }
        if boxes
            .iter()
            .all(|b| b.is_out_of_flow() || b.is_collapsible_whitespace())
        {
            // Only positioned boxes: keep them at block level.
            out.extend(boxes.into_iter().filter(|b| b.is_out_of_flow()));
            return;
        }
        out.push(anonymous(parent, Display::Block, BoxKind::Block, boxes));
    };
    for mut child in children {
        if child.is_inline_level()
            || child.is_float()
            || (child.is_out_of_flow() && !run.is_empty())
        {
            run.push(child);
        } else {
            if only_floats(&run) && receives_floats(&child) {
                // Floats before a block: in an anonymous block of their own
                // they would take room in the flow and push the block down
                // by their height. Floats are out of flow; moved to the
                // start of the block's lines they sit where they would, and
                // the block's first lines run beside them.
                let floats = std::mem::take(&mut run)
                    .into_iter()
                    .filter(|b| b.is_float());
                child.children.splice(0..0, floats);
            } else {
                flush(&mut run, &mut out);
            }
            out.push(child);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Whether a run of inline-level boxes holds floats and nothing that takes
/// room in a line.
fn only_floats(run: &[BoxNode]) -> bool {
    run.iter().any(BoxNode::is_float)
        && run
            .iter()
            .all(|b| b.is_float() || b.is_collapsible_whitespace())
}

/// Whether the floats of a preceding run can move to the start of `block`
/// without moving: a plain block with inline content whose content box
/// starts where its margin box does on the top and both sides.
fn receives_floats(block: &BoxNode) -> bool {
    let style = &block.style;
    let zero = |len: &Len| len.resolve(0.0) == Some(0.0);
    matches!(block.kind, BoxKind::Block)
        && block.has_inline_children()
        && !block.is_float()
        && !block.is_out_of_flow()
        && !style.is_positioned()
        && style.transform.is_none()
        && style.clips() == (false, false)
        && [TOP, LEFT, RIGHT].iter().all(|&edge| {
            style.border(edge) == 0.0 && zero(&style.padding[edge]) && zero(&style.margin[edge])
        })
}

/// Flex and grid items: every child is blockified and runs of text become
/// anonymous items.
fn flex_items(children: Vec<BoxNode>, parent: &Rc<Style>) -> Vec<BoxNode> {
    let mut out = Vec::new();
    let mut run: Vec<BoxNode> = Vec::new();
    let flush = |run: &mut Vec<BoxNode>, out: &mut Vec<BoxNode>| {
        let boxes = std::mem::take(run);
        if boxes.is_empty() || boxes.iter().all(|b| b.is_collapsible_whitespace()) {
            return;
        }
        out.push(anonymous(parent, Display::Block, BoxKind::Block, boxes));
    };
    for child in children {
        if matches!(
            child.kind,
            BoxKind::Text(_) | BoxKind::LineBreak | BoxKind::Inline
        ) {
            run.push(child);
        } else {
            flush(&mut run, &mut out);
            out.push(child);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// An inline box may not contain block-level boxes: split it around them.
fn split_inline(style: Rc<Style>, children: Vec<BoxNode>, node: NodeId) -> Vec<BoxNode> {
    let has_block = children
        .iter()
        .any(|c| !c.is_inline_level() && !c.is_out_of_flow() && !c.is_float());
    if !has_block {
        return vec![BoxNode::new(style, BoxKind::Inline, children, Some(node))];
    }
    let mut out = Vec::new();
    let mut run: Vec<BoxNode> = Vec::new();
    for child in children {
        if child.is_inline_level() || child.is_out_of_flow() || child.is_float() {
            run.push(child);
        } else {
            if !run.is_empty() {
                out.push(BoxNode::new(
                    style.clone(),
                    BoxKind::Inline,
                    std::mem::take(&mut run),
                    Some(node),
                ));
            }
            out.push(child);
        }
    }
    if !run.is_empty() {
        out.push(BoxNode::new(style, BoxKind::Inline, run, Some(node)));
    }
    out
}

/// The span a cell's `colspan` or `rowspan` attribute gives, clamped as
/// HTML does: at most 1000 columns and 65534 rows, and 1 when the value is
/// missing, invalid or zero (a zero `rowspan`, "to the end of the row
/// group" in HTML, is not supported). Without the bound, `colspan=70000`
/// builds a 70 000-column grid, which the collapsed-border resolution then
/// walks slot by slot.
pub(crate) fn table_span(name: &str, value: Option<&str>) -> usize {
    let max = if name == "colspan" { 1000 } else { 65534 };
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v >= 1)
        .map_or(1, |v| v.min(max))
}

fn is_table_part(b: &BoxNode) -> bool {
    matches!(
        b.kind,
        BoxKind::RowGroup(_) | BoxKind::Row | BoxKind::Cell { .. }
    )
}

fn wrap_stray_table_parts(children: Vec<BoxNode>, parent: &Rc<Style>) -> Vec<BoxNode> {
    if !children.iter().any(is_table_part) {
        return children;
    }
    let mut out = Vec::new();
    let mut run: Vec<BoxNode> = Vec::new();
    for child in children {
        if is_table_part(&child) || (!run.is_empty() && child.is_collapsible_whitespace()) {
            run.push(child);
        } else {
            if !run.is_empty() {
                let style = Rc::new(Style::anonymous(parent, Display::Table));
                out.push(table_from_parts(
                    style,
                    std::mem::take(&mut run),
                    None,
                    Vec::new(),
                ));
            }
            out.push(child);
        }
    }
    if !run.is_empty() {
        let style = Rc::new(Style::anonymous(parent, Display::Table));
        out.push(table_from_parts(style, run, None, Vec::new()));
    }
    out
}

fn table_from_parts(
    style: Rc<Style>,
    children: Vec<BoxNode>,
    node: Option<NodeId>,
    columns: Vec<Len>,
) -> BoxNode {
    let mut groups: Vec<BoxNode> = Vec::new();
    let mut loose_rows: Vec<BoxNode> = Vec::new();
    let mut loose_cells: Vec<BoxNode> = Vec::new();
    let flush_cells = |cells: &mut Vec<BoxNode>, rows: &mut Vec<BoxNode>| {
        if !cells.is_empty() {
            rows.push(anonymous(
                &style,
                Display::TableRow,
                BoxKind::Row,
                std::mem::take(cells),
            ));
        }
    };
    let flush_rows = |rows: &mut Vec<BoxNode>, groups: &mut Vec<BoxNode>| {
        if !rows.is_empty() {
            groups.push(anonymous(
                &style,
                Display::TableRowGroup,
                BoxKind::RowGroup(GroupKind::Body),
                std::mem::take(rows),
            ));
        }
    };
    for child in children {
        match child.kind {
            BoxKind::RowGroup(_) => {
                flush_cells(&mut loose_cells, &mut loose_rows);
                flush_rows(&mut loose_rows, &mut groups);
                groups.push(child);
            }
            BoxKind::Row => {
                flush_cells(&mut loose_cells, &mut loose_rows);
                loose_rows.push(child);
            }
            BoxKind::Cell { .. } => loose_cells.push(child),
            _ if child.is_collapsible_whitespace() => {}
            _ => {
                // Anything else becomes the content of an anonymous cell.
                let cell_style = Rc::new(Style::anonymous(&style, Display::TableCell));
                let content = block_children(vec![child], &cell_style);
                loose_cells.push(BoxNode::new(
                    cell_style,
                    BoxKind::Cell {
                        colspan: 1,
                        rowspan: 1,
                    },
                    content,
                    None,
                ));
            }
        }
    }
    flush_cells(&mut loose_cells, &mut loose_rows);
    flush_rows(&mut loose_rows, &mut groups);

    // Header groups first, footer groups last, as the table model requires.
    let order = |g: &BoxNode| match g.kind {
        BoxKind::RowGroup(GroupKind::Header) => 0,
        BoxKind::RowGroup(GroupKind::Footer) => 2,
        _ => 1,
    };
    groups.sort_by_key(order);
    let (style, collapsed_border) = if style.border_collapse {
        // In the collapsing model the table has no padding, and its border
        // joins the conflict resolution of the outer cell edges.
        let border = Box::new(std::array::from_fn(|edge| style.border_side(edge)));
        let mut own = (*style).clone();
        own.border_style = [BorderStyle::None; 4];
        own.padding = [Len::ZERO; 4];
        (Rc::new(own), Some(border))
    } else {
        (style, None)
    };
    let table = TableBox {
        columns,
        collapsed_border,
    };
    BoxNode::new(style, BoxKind::Table(table), groups, node)
}

fn table_rows(children: Vec<BoxNode>, parent: &Rc<Style>) -> Vec<BoxNode> {
    let mut rows = Vec::new();
    let mut loose: Vec<BoxNode> = Vec::new();
    for child in children {
        match child.kind {
            BoxKind::Row => {
                if !loose.is_empty() {
                    rows.push(anonymous(
                        parent,
                        Display::TableRow,
                        BoxKind::Row,
                        std::mem::take(&mut loose),
                    ));
                }
                rows.push(child);
            }
            BoxKind::Cell { .. } => loose.push(child),
            _ if child.is_collapsible_whitespace() => {}
            _ => diag::warn("non-row content inside a table row group was dropped"),
        }
    }
    if !loose.is_empty() {
        rows.push(anonymous(parent, Display::TableRow, BoxKind::Row, loose));
    }
    rows
}

fn table_cells(children: Vec<BoxNode>, parent: &Rc<Style>) -> Vec<BoxNode> {
    let mut cells = Vec::new();
    for child in children {
        match child.kind {
            BoxKind::Cell { .. } => cells.push(child),
            _ if child.is_collapsible_whitespace() => {}
            _ => {
                let cell_style = Rc::new(Style::anonymous(parent, Display::TableCell));
                let content = block_children(vec![child], &cell_style);
                cells.push(BoxNode::new(
                    cell_style,
                    BoxKind::Cell {
                        colspan: 1,
                        rowspan: 1,
                    },
                    content,
                    None,
                ));
            }
        }
    }
    cells
}

/// Reads the column widths declared by `<col>`/`<colgroup>` under a table element.
pub fn declared_columns(
    dom: &Dom,
    stylist: &Stylist,
    table: NodeId,
    table_style: &Rc<Style>,
) -> Vec<Len> {
    let mut columns = Vec::new();
    let visit = |node: NodeId, parent: &Rc<Style>, columns: &mut Vec<Len>| -> Option<Rc<Style>> {
        let el = dom.element(node)?;
        let matched = stylist.matched(dom, node);
        let style = Rc::new(stylist.element_style(&matched, el.attr("style"), parent));
        let span = el
            .attr("span")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(1);
        if style.display == Display::TableColumn {
            columns.extend(std::iter::repeat_n(style.width, span));
        }
        Some(style)
    };
    for child in dom.child_elements(table) {
        let Some(style) = visit(child, table_style, &mut columns) else {
            continue;
        };
        if style.display == Display::TableColumnGroup {
            let before = columns.len();
            for col in dom.child_elements(child) {
                visit(col, &style, &mut columns);
            }
            if columns.len() == before {
                // A column group without `<col>` children is itself a column.
                columns.push(style.width);
            }
        }
    }
    columns
}
