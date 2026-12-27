//! Tagged PDF: the logical structure tree and the marked content it points to.
//!
//! PDF/UA and the "a" levels of PDF/A need every piece of painted content to
//! be either attached to a structure element (heading, paragraph, table
//! cell…) or marked as an artifact (page furniture, decoration), with the
//! structure in reading order.
//!
//! The work is split in three so that painting stays a flat walk:
//!
//! 1. [`Tagger::scan`] walks the laid-out fragment trees once and records,
//!    for each leaf that paints content (a text run, an image), the DOM node
//!    it renders. Leaves are keyed by fragment address: fragments do not move
//!    between layout and painting.
//! 2. While painting, [`Tagger::start`] wraps each leaf draw call in a
//!    marked-content sequence and files the identifier under that DOM node.
//!    Anything painted outside the document flow (margin boxes, running and
//!    fixed elements), box decorations, and the second and later paints of a
//!    leaf (a table header repeated on a continuation page) are artifacts.
//! 3. [`Tagger::finish`] walks the DOM, not the pages, to build the tree:
//!    reading order is document order, so a float or an absolutely
//!    positioned box stays where the author wrote it, and an element split
//!    across lines or pages is one structure element with several pieces of
//!    content.
//!
//! Nothing here runs unless tagging was asked for.

use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU16, NonZeroU32};

use krilla::geom::Rect;
use krilla::surface::Surface;
use krilla::tagging::{
    Artifact, ArtifactType, BBox, ContentTag, Identifier, ListNumbering, Node, Placement, SpanTag,
    TableHeaderScope, Tag, TagGroup, TagKind, TagTree,
};

use crate::conformance;
use crate::dom::{Dom, Element, NodeData, NodeId};
use crate::layout::{FragKind, Fragment};
use crate::style::{CounterStyle, Display, WhiteSpace};

/// One element of the structure tree, as reported by
/// [`Output::structure`](crate::Output::structure).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagTrace {
    /// The PDF structure type: `H1`, `P`, `L`, `LI`, `Table`, `TD`, `Figure`…
    pub role: String,
    /// The `id` attribute of the HTML element, if it has one.
    pub id: Option<String>,
    /// The alternative text of a figure.
    pub alt: Option<String>,
    /// The text attached directly to this element (not to its children), in
    /// reading order.
    pub text: String,
    /// The pages (from 0) holding content attached directly to this element.
    pub pages: Vec<usize>,
    pub children: Vec<TagTrace>,
}

impl TagTrace {
    /// This element and its descendants, in reading order.
    pub fn walk(&self) -> Vec<&TagTrace> {
        let mut out = vec![self];
        for child in &self.children {
            out.extend(child.walk());
        }
        out
    }

    /// All the text of this element and its descendants, in reading order.
    pub fn full_text(&self) -> String {
        self.walk()
            .iter()
            .map(|element| element.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What is being painted, which decides the artifact type of untracked content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The document flow.
    Flow,
    /// `position: fixed` boxes, repeated on every page.
    Fixed,
    /// A margin box in the top page margin: a running header.
    Header,
    /// A margin box in the bottom page margin: a running footer.
    Footer,
    /// A margin box in a side margin.
    Margin,
}

/// How a piece of content relates to the DOM node it is filed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// A run of a DOM text node; the node is the anchor.
    Text,
    /// Generated content (`::before`, `::after`, fallback alt text) of the anchor element.
    Generated,
    /// The list marker of the anchor element.
    Marker,
    /// The image of a replaced anchor element.
    Replaced,
    /// A link annotation of the anchor element.
    Annotation,
}

enum Leaf {
    /// Inside an `aria-hidden` subtree, or a decorative image.
    Hidden,
    Content {
        /// The DOM node the content is filed under.
        anchor: NodeId,
        /// The element named when a validator rejects this content.
        owner: NodeId,
        slot: Slot,
        painted: bool,
    },
}

struct Entry {
    slot: Slot,
    /// Paint order across the whole document.
    sequence: u32,
    id: Identifier,
    page: usize,
    /// Page rectangle of an image, for the figure's bounding box.
    rect: Option<(f32, f32, f32, f32)>,
    text: String,
}

/// The structure role of an HTML element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// No structure element: children belong to the parent.
    Transparent,
    P,
    Heading(u16),
    List,
    /// `<dl>`: its terms and descriptions are paired into list items.
    DescriptionList,
    ListItem,
    Label,
    Body,
    Table,
    THead,
    TBody,
    TFoot,
    Row,
    HeaderCell,
    Cell,
    Caption,
    Link,
    Figure,
    BlockQuote,
    Code {
        block: bool,
    },
    Section,
    Article,
    Div,
    Span,
    Em,
    Strong,
    Quote,
    Note,
}

impl Role {
    /// Grouping elements must not hold content directly (ISO 32000-1
    /// §14.8.4.2): loose text inside them is wrapped in a paragraph.
    fn wraps_loose_content(self) -> bool {
        matches!(
            self,
            Role::Section | Role::Article | Role::Div | Role::BlockQuote
        )
    }

    fn name(self) -> String {
        match self {
            Role::Transparent => "NonStruct",
            Role::P => "P",
            Role::Heading(level) => return format!("H{level}"),
            Role::List | Role::DescriptionList => "L",
            Role::ListItem => "LI",
            Role::Label => "Lbl",
            Role::Body => "LBody",
            Role::Table => "Table",
            Role::THead => "THead",
            Role::TBody => "TBody",
            Role::TFoot => "TFoot",
            Role::Row => "TR",
            Role::HeaderCell => "TH",
            Role::Cell => "TD",
            Role::Caption => "Caption",
            Role::Link => "Link",
            Role::Figure => "Figure",
            Role::BlockQuote => "BlockQuote",
            Role::Code { .. } => "Code",
            Role::Section => "Sect",
            Role::Article => "Art",
            Role::Div => "Div",
            Role::Span => "Span",
            Role::Em => "Em",
            Role::Strong => "Strong",
            Role::Quote => "Quote",
            Role::Note => "Note",
        }
        .to_string()
    }
}

struct Elem {
    role: Role,
    /// The HTML element; `None` for the paragraphs, labels and bodies the
    /// builder adds.
    node: Option<NodeId>,
    children: Vec<Child>,
}

enum Child {
    Elem(Elem),
    Leaf(Entry),
}

/// A built child with what its parent needs to place it.
struct Built {
    child: Child,
    /// Inline-level: may sit in a paragraph next to loose text.
    inline: bool,
    /// Paint order of its first content.
    first: u32,
}

impl Built {
    fn leaf(entry: Entry) -> Built {
        Built {
            first: entry.sequence,
            inline: true,
            child: Child::Leaf(entry),
        }
    }
}

pub struct Tagger {
    /// Mark content and build the structure tree. When false the tagger
    /// only names elements to the validator.
    mark: bool,
    leaves: HashMap<usize, Leaf>,
    /// Text leaves ending a line that another line of the same block follows.
    line_ends: HashSet<usize>,
    displays: HashMap<NodeId, Display>,
    list_styles: HashMap<NodeId, CounterStyle>,
    hidden: HashMap<NodeId, bool>,
    entries: HashMap<NodeId, Vec<Entry>>,
    sequence: u32,
    page: usize,
    layer: Layer,
    /// Header and footer artifact subtypes exist from PDF 1.7.
    header_footer_subtypes: bool,
    /// Tell the backend which element is being painted, so that a
    /// validation error can name it.
    locate: bool,
    /// Keep the text of each run for [`TagTrace`].
    keep_text: bool,
}

fn attr_is(el: &Element, name: &str, value: &str) -> bool {
    el.attr(name)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(value))
}

/// The first token of the `role` attribute, lowercase.
fn aria_role(el: &Element) -> Option<String> {
    el.attr("role")
        .and_then(|role| role.split_whitespace().next())
        .map(str::to_ascii_lowercase)
}

fn is_presentational(el: &Element) -> bool {
    matches!(aria_role(el).as_deref(), Some("presentation" | "none"))
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(collapse_whitespace).filter(|t| !t.is_empty())
}

fn is_replaced(el: &Element) -> bool {
    (el.svg && el.tag.eq_ignore_ascii_case("svg")) || (!el.svg && el.tag == "img")
}

/// The text alternative of a replaced element: `aria-label`, then `alt` for
/// images or the `<title>` child for inline SVG, then `title`.
fn alternative_text(dom: &Dom, node: NodeId, el: &Element) -> Option<String> {
    if let Some(label) = non_empty(el.attr("aria-label")) {
        return Some(label);
    }
    if el.svg {
        let title = dom
            .child_elements(node)
            .find(|&child| dom.element(child).is_some_and(|c| c.tag == "title"));
        if let Some(title) = title.and_then(|t| non_empty(Some(&dom.text_content(t)))) {
            return Some(title);
        }
    } else if let Some(alt) = non_empty(el.attr("alt")) {
        return Some(alt);
    }
    non_empty(el.attr("title"))
}

/// What a screen reader should announce for a link.
pub fn link_text(dom: &Dom, node: NodeId) -> String {
    let Some(el) = dom.element(node) else {
        return String::new();
    };
    non_empty(el.attr("aria-label"))
        .or_else(|| non_empty(Some(&dom.text_content(node))))
        .or_else(|| non_empty(el.attr("title")))
        .or_else(|| non_empty(el.attr("href")))
        .unwrap_or_default()
}

impl Tagger {
    pub fn new(mark: bool, header_footer_subtypes: bool, locate: bool, keep_text: bool) -> Tagger {
        Tagger {
            mark,
            leaves: HashMap::new(),
            line_ends: HashSet::new(),
            displays: HashMap::new(),
            list_styles: HashMap::new(),
            hidden: HashMap::new(),
            entries: HashMap::new(),
            sequence: 0,
            page: 0,
            layer: Layer::Flow,
            header_footer_subtypes,
            locate,
            keep_text,
        }
    }

    /// Whether the element sits in an `aria-hidden="true"` subtree.
    pub fn hides(&mut self, dom: &Dom, node: NodeId) -> bool {
        if let Some(known) = self.hidden.get(&node) {
            return *known;
        }
        let own = dom
            .element(node)
            .is_some_and(|el| attr_is(el, "aria-hidden", "true"));
        let hidden = own
            || dom
                .parent_element(node)
                .is_some_and(|parent| self.hides(dom, parent));
        self.hidden.insert(node, hidden);
        hidden
    }

    /// Records which DOM node each content leaf of a laid-out tree renders.
    pub fn scan(&mut self, dom: &Dom, root: &Fragment<'_>) {
        self.visit(dom, root, None, false, false);
    }

    fn visit(
        &mut self,
        dom: &Dom,
        frag: &Fragment<'_>,
        mut owner: Option<NodeId>,
        mut marker: bool,
        in_list_item: bool,
    ) {
        // The outside marker of a list item is an anonymous out-of-flow box
        // laid out with `white-space: pre` and tabular figures (see
        // `Builder::marker` and `layout_container`).
        if in_list_item
            && frag.node.is_none()
            && frag.brk.out_of_flow
            && frag.style.white_space == WhiteSpace::Pre
            && frag.style.tabular_nums
        {
            marker = true;
        }
        let is_box = matches!(
            frag.kind,
            FragKind::Box
                | FragKind::Table { .. }
                | FragKind::RowGroup
                | FragKind::Row
                | FragKind::InlineBox { .. }
        );
        let element = frag
            .node
            .filter(|&node| is_box && dom.element(node).is_some());
        if let Some(node) = element {
            owner = Some(node);
            self.displays.entry(node).or_insert(frag.style.display);
            if frag.style.display == Display::ListItem {
                self.list_styles
                    .entry(node)
                    .or_insert(frag.style.list_style_type);
            }
        }

        let filed = match &frag.kind {
            FragKind::Text(_) => {
                let found = match frag.node {
                    Some(node) => match dom.nodes.get(node).map(|n| &n.data) {
                        Some(NodeData::Text(_)) => {
                            dom.parent_element(node).map(|parent| (node, parent, false))
                        }
                        Some(NodeData::Element(_)) => Some((node, node, true)),
                        _ => None,
                    },
                    None => owner.map(|owner| (owner, owner, true)),
                };
                // Text of anonymous boxes above every element: file it under the root.
                found
                    .or_else(|| dom.root_element().map(|root| (root, root, true)))
                    .map(|(anchor, owner, generated)| {
                        let slot = if marker {
                            Slot::Marker
                        } else if generated {
                            Slot::Generated
                        } else {
                            Slot::Text
                        };
                        (anchor, owner, slot, false)
                    })
            }
            FragKind::Image(_) => owner.map(|owner| {
                // `alt=""` and `role="presentation"` declare an image decorative.
                let decorative = dom.element(owner).is_some_and(|el| {
                    is_replaced(el)
                        && (is_presentational(el) || (!el.svg && el.attr("alt") == Some("")))
                });
                (owner, owner, Slot::Replaced, decorative)
            }),
            _ => None,
        };
        if let Some((anchor, owner, slot, decorative)) = filed {
            let leaf = if decorative || self.hides(dom, owner) {
                Leaf::Hidden
            } else {
                Leaf::Content {
                    anchor,
                    owner,
                    slot,
                    painted: false,
                }
            };
            self.leaves
                .insert(frag as *const Fragment<'_> as usize, leaf);
        }

        let list_item = element.is_some() && frag.style.display == Display::ListItem;
        let mut line_end: Option<usize> = None;
        for child in &frag.children {
            if matches!(child.kind, FragKind::Line { .. }) {
                // Another line follows the previous one: its last run ends
                // at a soft or forced line break.
                if let Some(previous) = line_end.take() {
                    self.line_ends.insert(previous);
                }
                line_end = child
                    .children
                    .iter()
                    .rev()
                    .find(|run| matches!(run.kind, FragKind::Text(_)))
                    .map(|run| run as *const Fragment<'_> as usize);
            }
            self.visit(dom, child, owner, marker, list_item);
        }
    }

    pub fn begin_page(&mut self, page: usize) {
        self.page = page;
        self.layer = Layer::Flow;
    }

    pub fn layer(&mut self, layer: Layer) {
        self.layer = layer;
    }

    fn page_artifact(&self) -> Option<ArtifactType> {
        match self.layer {
            Layer::Flow => None,
            Layer::Header if self.header_footer_subtypes => Some(ArtifactType::Header),
            Layer::Footer if self.header_footer_subtypes => Some(ArtifactType::Footer),
            Layer::Fixed | Layer::Header | Layer::Footer | Layer::Margin => {
                Some(ArtifactType::PaginationOther)
            }
        }
    }

    /// Whether content is marked and a structure tree will be built.
    pub fn marks(&self) -> bool {
        self.mark
    }

    /// Names the node being painted to the backend's validator.
    fn locate(&self, surface: &mut Surface<'_>, node: Option<NodeId>) -> bool {
        match node.filter(|_| self.locate).and_then(conformance::location) {
            Some(location) => {
                surface.set_location(location);
                true
            }
            None => false,
        }
    }

    /// Prepares one draw call of `frag` painted at page position `(x, y)`:
    /// the `content` of a leaf (a text run, an image) or the decoration of a
    /// box. Opens the marked-content sequence a tagged PDF needs and names
    /// the element to the validator. Returns whether the caller must call
    /// [`Tagger::end`] after drawing. Sequences do not nest.
    pub fn start(
        &mut self,
        surface: &mut Surface<'_>,
        frag: &Fragment<'_>,
        content: bool,
        x: f32,
        y: f32,
    ) -> bool {
        let key = frag as *const Fragment<'_> as usize;
        if !self.mark {
            let node = match self.leaves.get(&key) {
                Some(Leaf::Content { owner, .. }) if content => Some(*owner),
                _ => frag.node,
            };
            return self.locate(surface, node);
        }
        let page_artifact = self.page_artifact();
        if !content {
            // Backgrounds and borders are decoration wherever they are.
            self.locate(surface, frag.node);
            surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
                page_artifact.unwrap_or(ArtifactType::Layout),
            )));
            return true;
        }
        let mut artifact = |kind: ArtifactType| {
            surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(kind)));
        };
        let text = match &frag.kind {
            FragKind::Text(run) => {
                if run.size <= 0.0 || run.glyphs.is_empty() || !run.color.is_visible() {
                    return false;
                }
                Some(run.text.as_str())
            }
            _ => None,
        };
        let (anchor, owner, slot) = match self.leaves.get_mut(&key) {
            // Not part of the flow: page furniture.
            None => {
                artifact(page_artifact.unwrap_or(ArtifactType::PaginationOther));
                return true;
            }
            Some(Leaf::Hidden) => {
                artifact(ArtifactType::Layout);
                return true;
            }
            // Painted again on a later page (repeated table header or
            // footer): the first paint is the content, the rest is pagination.
            Some(Leaf::Content { painted: true, .. }) => {
                artifact(ArtifactType::PaginationOther);
                return true;
            }
            Some(Leaf::Content {
                anchor,
                owner,
                slot,
                painted,
            }) => {
                *painted = true;
                (*anchor, *owner, *slot)
            }
        };
        self.locate(surface, Some(owner));
        // The space a line break replaced is not painted, but the words on
        // both sides must stay apart for whoever reads the structure
        // (ISO 14289-1 §7.2, ISO 19005-2 §6.8): say so with `ActualText`.
        let spaced = text
            .filter(|text| self.line_ends.contains(&key) && breaks_words(text))
            .map(|text| format!("{text} "));
        let tag = match text {
            Some(_) => ContentTag::Span(SpanTag::empty().with_actual_text(spaced.as_deref())),
            None => ContentTag::Other,
        };
        let id = surface.start_tagged(tag);
        let entry = Entry {
            slot,
            sequence: self.sequence,
            id,
            page: self.page,
            rect: text.is_none().then_some((x, y, frag.w, frag.h)),
            text: match (spaced, text) {
                _ if !self.keep_text => String::new(),
                (Some(spaced), _) => spaced,
                (None, text) => text.unwrap_or_default().to_string(),
            },
        };
        self.sequence += 1;
        self.entries.entry(anchor).or_default().push(entry);
        true
    }

    /// Closes what [`Tagger::start`] or [`Tagger::start_background`] opened.
    pub fn end(&self, surface: &mut Surface<'_>) {
        if self.mark {
            surface.end_tagged();
        }
        surface.reset_location();
    }

    /// Opens a background artifact covering the given page rectangle.
    pub fn start_background(&mut self, surface: &mut Surface<'_>, width: f32, height: f32) -> bool {
        // PDF 1.7 requires the bounding box of a background artifact.
        let Some(bbox) = Rect::from_xywh(0.0, 0.0, width, height).filter(|_| self.mark) else {
            return false;
        };
        surface.start_tagged(ContentTag::Artifact(Artifact::new(
            ArtifactType::Background,
            Some(bbox),
        )));
        true
    }

    /// Files a link annotation under its `<a>` element.
    pub fn link(&mut self, node: NodeId, id: Identifier, page: usize) {
        let entry = Entry {
            slot: Slot::Annotation,
            sequence: self.sequence,
            id,
            page,
            rect: None,
            text: String::new(),
        };
        self.sequence += 1;
        self.entries.entry(node).or_default().push(entry);
    }

    // ---- structure tree ----

    fn is_inline(&self, node: NodeId) -> bool {
        self.displays
            .get(&node)
            .is_some_and(|display| display.is_inline_level())
    }

    fn role(&self, node: NodeId, el: &Element, in_pre: bool) -> Role {
        if el.svg {
            return if is_replaced(el) {
                Role::Figure
            } else {
                Role::Transparent
            };
        }
        // An explicit ARIA role wins over the element's own semantics.
        if let Some(role) = aria_role(el) {
            let mapped = match role.as_str() {
                "heading" => {
                    let level = el
                        .attr("aria-level")
                        .and_then(|l| l.trim().parse::<u16>().ok())
                        .filter(|l| *l >= 1)
                        .unwrap_or(2);
                    Some(Role::Heading(level))
                }
                "paragraph" => Some(Role::P),
                "list" => Some(Role::List),
                "listitem" => Some(Role::ListItem),
                "table" | "grid" => Some(Role::Table),
                "rowgroup" => Some(Role::TBody),
                "row" => Some(Role::Row),
                "cell" | "gridcell" => Some(Role::Cell),
                "columnheader" | "rowheader" => Some(Role::HeaderCell),
                "caption" => Some(Role::Caption),
                "img" | "image" => Some(Role::Figure),
                "blockquote" => Some(Role::BlockQuote),
                "code" => Some(Role::Code { block: false }),
                "article" => Some(Role::Article),
                "region" => Some(Role::Section),
                "note" | "doc-footnote" | "doc-endnote" => Some(Role::Note),
                "strong" => Some(Role::Strong),
                "emphasis" => Some(Role::Em),
                "presentation" | "none" => Some(Role::Transparent),
                "group" | "navigation" | "main" | "complementary" | "banner" | "contentinfo"
                | "form" | "search" | "figure" => Some(Role::Div),
                _ => None,
            };
            if let Some(mapped) = mapped {
                return mapped;
            }
        }
        match el.tag.as_str() {
            "html" | "body" => Role::Transparent,
            "h1" => Role::Heading(1),
            "h2" => Role::Heading(2),
            "h3" => Role::Heading(3),
            "h4" => Role::Heading(4),
            "h5" => Role::Heading(5),
            "h6" => Role::Heading(6),
            "p" => Role::P,
            "ul" | "ol" | "menu" => Role::List,
            "li" => Role::ListItem,
            "dl" => Role::DescriptionList,
            "dt" => Role::Label,
            "dd" => Role::Body,
            "table" => Role::Table,
            "thead" => Role::THead,
            "tbody" => Role::TBody,
            "tfoot" => Role::TFoot,
            "tr" => Role::Row,
            "th" => Role::HeaderCell,
            "td" => Role::Cell,
            "caption" | "figcaption" => Role::Caption,
            "a" if el.attr("href").is_some() => Role::Link,
            "img" => Role::Figure,
            "blockquote" => Role::BlockQuote,
            "pre" => Role::Code { block: true },
            // `<pre><code>` is one block of code, not two nested ones.
            "code" | "kbd" | "samp" if in_pre => Role::Transparent,
            "code" | "kbd" | "samp" => Role::Code { block: false },
            "section" => Role::Section,
            "article" => Role::Article,
            "em" => Role::Em,
            "strong" => Role::Strong,
            "q" => Role::Quote,
            "abbr" if el.attr("title").is_some() => Role::Span,
            // Everything else carries no semantics of its own: what it is
            // depends on how it is displayed. Inline boxes melt into their
            // parent (unless they change the language), block boxes group.
            // CSS tables built from generic elements are groups too: nothing
            // says their rows and columns are data relationships.
            _ => match self.displays.get(&node) {
                Some(display) if display.is_inline_level() => {
                    if el.attr("lang").is_some() {
                        Role::Span
                    } else {
                        Role::Transparent
                    }
                }
                Some(_) => Role::Div,
                // No box of its own (`display: contents`, or nothing painted).
                None => Role::Transparent,
            },
        }
    }

    fn build(&mut self, dom: &Dom, node: NodeId, in_pre: bool) -> Vec<Built> {
        let Some(el) = dom.element(node) else {
            return Vec::new();
        };
        let role = self.role(node, el, in_pre);
        let mut kids: Vec<Built> = Vec::new();
        for &child in &dom.nodes[node].children {
            match &dom.nodes[child].data {
                NodeData::Text(_) => {
                    for entry in self.entries.remove(&child).unwrap_or_default() {
                        kids.push(Built::leaf(entry));
                    }
                }
                NodeData::Element(_) => {
                    let nested = in_pre || matches!(role, Role::Code { block: true });
                    kids.extend(self.build(dom, child, nested));
                }
                NodeData::Document => {}
            }
        }
        if role == Role::DescriptionList {
            kids = pair_terms(kids);
        }

        // Content filed under the element itself. Generated content painted
        // before everything else of the element is `::before`, the rest `::after`.
        let first_real = kids.iter().map(|k| k.first).min().unwrap_or(u32::MAX);
        let (mut markers, mut lead, mut trail) = (Vec::new(), Vec::new(), Vec::new());
        for entry in self.entries.remove(&node).unwrap_or_default() {
            match entry.slot {
                Slot::Marker => markers.push(Built::leaf(entry)),
                // The annotation comes first in a link, as the backend recommends.
                Slot::Annotation | Slot::Replaced => lead.push(Built::leaf(entry)),
                Slot::Generated if entry.sequence < first_real => lead.push(Built::leaf(entry)),
                Slot::Generated | Slot::Text => trail.push(Built::leaf(entry)),
            }
        }
        lead.sort_by_key(|built| match &built.child {
            Child::Leaf(entry) if entry.slot == Slot::Annotation => 0,
            _ => 1,
        });

        let mut content = lead;
        content.append(&mut kids);
        content.append(&mut trail);

        let children: Vec<Built> = match role {
            Role::Transparent => {
                markers.append(&mut content);
                return markers;
            }
            Role::ListItem => {
                let mut parts = Vec::new();
                if !markers.is_empty() {
                    parts.push(group(Role::Label, None, markers, false));
                }
                if !content.is_empty() {
                    parts.push(group(Role::Body, None, content, false));
                }
                parts
            }
            _ => {
                markers.append(&mut content);
                if role.wraps_loose_content() {
                    wrap_loose_content(markers)
                } else {
                    markers
                }
            }
        };
        // An element that painted nothing has no place in the tree, except a
        // laid-out table cell: dropping an empty cell would shift the cells
        // after it into the wrong columns.
        let empty_cell =
            matches!(role, Role::Cell | Role::HeaderCell) && self.displays.contains_key(&node);
        if children.is_empty() && !empty_cell {
            return Vec::new();
        }
        let inline = match role {
            Role::Span
            | Role::Em
            | Role::Strong
            | Role::Link
            | Role::Quote
            | Role::Code { block: false } => true,
            Role::Figure => self.is_inline(node),
            _ => false,
        };
        let built = group(role, Some(node), children, inline);
        // `Link` is an inline-level structure type: a link displayed as a
        // block (a row of a table of contents) is a paragraph of its own
        // rather than part of a run with its neighbours.
        if role == Role::Link && self.displays.contains_key(&node) && !self.is_inline(node) {
            return vec![group(Role::P, None, vec![built], false)];
        }
        vec![built]
    }

    /// Builds the structure tree in document order. Also returns its report
    /// when the tagger was created with `keep_text`.
    pub fn finish(mut self, dom: &Dom, lang: Option<&str>) -> (TagTree, Vec<TagTrace>) {
        let mut top = match dom.root_element() {
            Some(root) => wrap_loose_content(self.build(dom, root, false)),
            None => Vec::new(),
        };
        // Every identifier must have a parent or the backend refuses the
        // document; nothing should be left, but never lose content to a bug.
        let mut orphans: Vec<Entry> = std::mem::take(&mut self.entries)
            .into_values()
            .flatten()
            .collect();
        if !orphans.is_empty() {
            orphans.sort_by_key(|entry| entry.sequence);
            let leaves = orphans.into_iter().map(Built::leaf).collect();
            top.push(group(Role::P, None, leaves, false));
        }

        let mut tree = TagTree::new().with_lang(lang.map(str::to_string));
        let mut trace = Vec::new();
        for built in top {
            if self.keep_text
                && let Child::Elem(elem) = &built.child
            {
                trace.push(self.trace(dom, elem));
            }
            tree.push(self.node(dom, built.child));
        }
        (tree, trace)
    }

    fn node(&self, dom: &Dom, child: Child) -> Node {
        match child {
            Child::Leaf(entry) => Node::Leaf(entry.id),
            Child::Elem(elem) => {
                let tag = self.tag(dom, &elem);
                let children = elem
                    .children
                    .into_iter()
                    .map(|child| self.node(dom, child))
                    .collect();
                Node::Group(TagGroup::with_children(tag, children))
            }
        }
    }

    /// The text alternative of a figure and, when it is a single image, its
    /// bounding box.
    fn figure(&self, dom: &Dom, elem: &Elem) -> (Option<String>, Option<BBox>) {
        let alt = elem.node.and_then(|node| {
            dom.element(node)
                .and_then(|el| alternative_text(dom, node, el))
        });
        let mut images = elem.children.iter().filter_map(|child| match child {
            Child::Leaf(entry) => entry.rect.map(|rect| (entry.page, rect)),
            Child::Elem(_) => None,
        });
        let bbox = match (images.next(), images.next()) {
            (Some((page, (x, y, w, h))), None) => {
                Rect::from_xywh(x, y, w, h).map(|rect| BBox::new(page, rect))
            }
            _ => None,
        };
        (alt, bbox)
    }

    fn tag(&self, dom: &Dom, elem: &Elem) -> TagKind {
        let el = elem.node.and_then(|node| dom.element(node));
        // The same span as the layout, so the structure tree matches the grid.
        let span = |name: &str| {
            let span = crate::boxes::table_span(name, el.and_then(|el| el.attr(name)));
            NonZeroU32::new(span as u32).filter(|span| span.get() >= 2)
        };
        let mut tag: TagKind = match elem.role {
            Role::Transparent => Tag::NonStruct.into(),
            Role::P => Tag::P.into(),
            Role::Heading(level) => {
                let title = elem
                    .node
                    .and_then(|node| non_empty(Some(&dom.text_content(node))))
                    .or_else(|| {
                        el.and_then(|el| non_empty(el.attr("aria-label").or(el.attr("title"))))
                    });
                let level = NonZeroU16::new(level.max(1)).unwrap_or(NonZeroU16::MIN);
                Tag::Hn(level, title).into()
            }
            Role::List => Tag::L(self.numbering(dom, elem.node)).into(),
            Role::DescriptionList => Tag::L(ListNumbering::None).into(),
            Role::ListItem => Tag::LI.into(),
            Role::Label => Tag::Lbl.into(),
            Role::Body => Tag::LBody.into(),
            Role::Table => Tag::Table
                .with_summary(el.and_then(|el| non_empty(el.attr("summary"))))
                .into(),
            Role::THead => Tag::THead.into(),
            Role::TBody => Tag::TBody.into(),
            Role::TFoot => Tag::TFoot.into(),
            Role::Row => Tag::TR.into(),
            Role::HeaderCell => Tag::TH(header_scope(dom, elem.node))
                .with_col_span(span("colspan"))
                .with_row_span(span("rowspan"))
                .into(),
            Role::Cell => Tag::TD
                .with_col_span(span("colspan"))
                .with_row_span(span("rowspan"))
                .into(),
            Role::Caption => Tag::Caption.into(),
            Role::Link => Tag::Link.into(),
            Role::Figure => {
                let (alt, bbox) = self.figure(dom, elem);
                Tag::Figure(alt).with_bbox(bbox).into()
            }
            Role::BlockQuote => Tag::BlockQuote.into(),
            // `Code` is an inline-level structure type; a `<pre>` says it
            // stands as a block.
            Role::Code { block } => Tag::Code
                .with_placement(block.then_some(Placement::Block))
                .into(),
            Role::Section => Tag::Section.into(),
            Role::Article => Tag::Article.into(),
            Role::Div => Tag::Div.into(),
            Role::Span => Tag::Span
                .with_expanded(
                    el.filter(|el| el.tag == "abbr")
                        .and_then(|el| non_empty(el.attr("title"))),
                )
                .into(),
            Role::Em => Tag::Em.into(),
            Role::Strong => Tag::Strong.into(),
            Role::Quote => Tag::InlineQuote.into(),
            Role::Note => Tag::Note.into(),
        };
        if let Some(lang) = el.and_then(|el| non_empty(el.attr("lang"))) {
            tag.set_lang(Some(lang));
        }
        tag.set_location(elem.node.and_then(conformance::location));
        tag
    }

    /// `ListNumbering` of a list, from the marker style of its first item.
    fn numbering(&self, dom: &Dom, node: Option<NodeId>) -> ListNumbering {
        let Some(node) = node else {
            return ListNumbering::None;
        };
        let style = dom
            .child_elements(node)
            .find_map(|item| self.list_styles.get(&item).copied());
        match style {
            Some(CounterStyle::Disc) => ListNumbering::Disc,
            Some(CounterStyle::Circle) => ListNumbering::Circle,
            Some(CounterStyle::Square) => ListNumbering::Square,
            Some(CounterStyle::Decimal | CounterStyle::DecimalLeadingZero) => {
                ListNumbering::Decimal
            }
            Some(CounterStyle::LowerRoman) => ListNumbering::LowerRoman,
            Some(CounterStyle::UpperRoman) => ListNumbering::UpperRoman,
            Some(CounterStyle::LowerAlpha) => ListNumbering::LowerAlpha,
            Some(CounterStyle::UpperAlpha) => ListNumbering::UpperAlpha,
            Some(CounterStyle::None) | None => ListNumbering::None,
        }
    }

    fn trace(&self, dom: &Dom, elem: &Elem) -> TagTrace {
        let el = elem.node.and_then(|node| dom.element(node));
        let mut out = TagTrace {
            role: elem.role.name(),
            id: el.and_then(|el| el.id.clone()),
            alt: match elem.role {
                Role::Figure => self.figure(dom, elem).0,
                _ => None,
            },
            ..TagTrace::default()
        };
        for child in &elem.children {
            match child {
                Child::Elem(nested) => out.children.push(self.trace(dom, nested)),
                Child::Leaf(entry) => {
                    out.text.push_str(&entry.text);
                    if !out.pages.contains(&entry.page) {
                        out.pages.push(entry.page);
                    }
                }
            }
        }
        out
    }
}

/// Whether a line break after `text` separates two words. It does not after
/// a hyphen (the word continues) nor in scripts written without spaces.
fn breaks_words(text: &str) -> bool {
    let Some(last) = text.chars().next_back() else {
        return false;
    };
    let unspaced_script = matches!(
        last,
        '\u{2e80}'..='\u{30ff}'    // CJK radicals and punctuation, kana
            | '\u{3400}'..='\u{4dbf}' // CJK extension A
            | '\u{4e00}'..='\u{9fff}' // CJK unified ideographs
            | '\u{f900}'..='\u{faff}' // CJK compatibility ideographs
            | '\u{ff00}'..='\u{ffef}' // full-width forms
            | '\u{0e00}'..='\u{0eff}' // Thai, Lao
    );
    !last.is_whitespace() && !matches!(last, '-' | '\u{2010}' | '\u{ad}') && !unspaced_script
}

fn group(role: Role, node: Option<NodeId>, children: Vec<Built>, inline: bool) -> Built {
    Built {
        first: children.iter().map(|c| c.first).min().unwrap_or(u32::MAX),
        inline,
        child: Child::Elem(Elem {
            role,
            node,
            children: children.into_iter().map(|c| c.child).collect(),
        }),
    }
}

/// Wraps each run of inline-level children in a paragraph. A run made only
/// of figures (an image standing alone between blocks) needs none.
fn wrap_loose_content(children: Vec<Built>) -> Vec<Built> {
    fn flush(run: &mut Vec<Built>, out: &mut Vec<Built>) {
        let only_figures = run
            .iter()
            .all(|built| matches!(&built.child, Child::Elem(elem) if elem.role == Role::Figure));
        if only_figures {
            out.append(run);
        } else {
            out.push(group(Role::P, None, std::mem::take(run), false));
        }
    }
    let mut out: Vec<Built> = Vec::with_capacity(children.len());
    let mut run: Vec<Built> = Vec::new();
    for child in children {
        if child.inline {
            run.push(child);
        } else {
            flush(&mut run, &mut out);
            out.push(child);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Pairs the terms (`Lbl`) and descriptions (`LBody`) of a description list
/// into list items: a term opens an item unless it follows another term.
fn pair_terms(children: Vec<Built>) -> Vec<Built> {
    let role_of = |built: &Built| match &built.child {
        Child::Elem(elem) => Some(elem.role),
        Child::Leaf(_) => None,
    };
    let mut out: Vec<Built> = Vec::new();
    let mut item: Vec<Built> = Vec::new();
    let mut has_body = false;
    for child in children {
        match role_of(&child) {
            Some(Role::Label) => {
                if has_body {
                    out.push(group(
                        Role::ListItem,
                        None,
                        std::mem::take(&mut item),
                        false,
                    ));
                    has_body = false;
                }
                item.push(child);
            }
            Some(Role::Body) => {
                has_body = true;
                item.push(child);
            }
            _ => {
                if !item.is_empty() {
                    out.push(group(
                        Role::ListItem,
                        None,
                        std::mem::take(&mut item),
                        false,
                    ));
                    has_body = false;
                }
                out.push(child);
            }
        }
    }
    if !item.is_empty() {
        out.push(group(Role::ListItem, None, item, false));
    }
    out
}

/// The scope of a header cell: the `scope` attribute, else its position
/// (a header in `<thead>` or in a row of headers labels its column, a header
/// leading a row of data labels its row).
fn header_scope(dom: &Dom, node: Option<NodeId>) -> TableHeaderScope {
    let Some(node) = node else {
        return TableHeaderScope::Column;
    };
    let scope = dom
        .element(node)
        .and_then(|el| el.attr("scope"))
        .map(|scope| scope.trim().to_ascii_lowercase());
    match scope.as_deref() {
        Some("row" | "rowgroup") => return TableHeaderScope::Row,
        Some("col" | "colgroup") => return TableHeaderScope::Column,
        _ => {}
    }
    let Some(row) = dom.parent_element(node) else {
        return TableHeaderScope::Column;
    };
    let in_head = dom
        .parent_element(row)
        .and_then(|group| dom.element(group))
        .is_some_and(|group| group.tag == "thead");
    let row_has_data = dom
        .child_elements(row)
        .any(|cell| dom.element(cell).is_some_and(|el| el.tag == "td"));
    let leads_row = dom.nodes[node].el_index == 1;
    if !in_head && row_has_data && leads_row {
        TableHeaderScope::Row
    } else {
        TableHeaderScope::Column
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(dom: &Dom, tag: &str) -> NodeId {
        dom.find_tag(tag).expect("element exists")
    }

    #[test]
    fn header_scope_follows_attribute_then_position() {
        let dom = Dom::parse(
            "<table><thead><tr><th id=a>A</th><th>B</th></tr></thead>\
             <tbody><tr><th id=r>Row</th><td>1</td></tr>\
             <tr><td>x</td><th id=mid scope=row>M</th></tr>\
             <tr><th id=c scope=col>C</th><td>2</td></tr></tbody></table>",
        );
        let by_id = |id: &str| {
            (0..dom.nodes.len()).find(|&n| {
                dom.element(n)
                    .is_some_and(|el| el.id.as_deref() == Some(id))
            })
        };
        assert_eq!(header_scope(&dom, by_id("a")), TableHeaderScope::Column);
        assert_eq!(header_scope(&dom, by_id("r")), TableHeaderScope::Row);
        assert_eq!(header_scope(&dom, by_id("mid")), TableHeaderScope::Row);
        assert_eq!(header_scope(&dom, by_id("c")), TableHeaderScope::Column);
    }

    #[test]
    fn alternative_text_sources() {
        let dom = Dom::parse(
            "<img alt=' A  chart '><svg><title>Trend</title><rect/></svg>\
             <p><img aria-label='Label' alt='Alt'></p>",
        );
        let images: Vec<NodeId> = (0..dom.nodes.len())
            .filter(|&n| dom.element(n).is_some_and(is_replaced))
            .collect();
        let alt = |node: NodeId| alternative_text(&dom, node, dom.element(node).unwrap());
        assert_eq!(alt(images[0]).as_deref(), Some("A chart"));
        assert_eq!(alt(images[1]).as_deref(), Some("Trend"));
        assert_eq!(alt(images[2]).as_deref(), Some("Label"));
    }

    #[test]
    fn line_breaks_separate_words_except_after_hyphens() {
        assert!(breaks_words("jumps"));
        assert!(breaks_words("end."));
        assert!(breaks_words("foo –"));
        assert!(!breaks_words("well-"));
        assert!(!breaks_words("hyphen\u{2010}"));
        assert!(!breaks_words("already "));
        assert!(!breaks_words("漢字"));
        assert!(!breaks_words(""));
    }

    #[test]
    fn hidden_subtrees_and_link_text() {
        let dom = Dom::parse(
            "<div aria-hidden=true><p><span>x</span></p></div>\
             <a href='https://example.org' title='T'> Read   more </a>",
        );
        let mut tagger = Tagger::new(true, true, false, false);
        assert!(tagger.hides(&dom, element(&dom, "span")));
        assert!(!tagger.hides(&dom, element(&dom, "a")));
        assert_eq!(link_text(&dom, element(&dom, "a")), "Read more");
    }
}
