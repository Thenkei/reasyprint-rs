//! Inline formatting contexts: text collection, shaping, line breaking and
//! line box construction.
//!
//! The content of a block container is flattened into one string so that
//! white-space collapsing and UAX #14 line breaking see across element
//! boundaries. Shaping results are cached on the box: intrinsic sizing and
//! layout (and repeated layouts of the same box) share one shaping pass.
//!
//! Everything up to the placement of a line works in logical order: words,
//! break opportunities, hyphenation points and the glyphs of every run,
//! right-to-left ones included. Only a paragraph that holds right-to-left
//! text, or asks for it through `direction` or `unicode-bidi`, goes through
//! the bidirectional algorithm (UAX #9); its lines are then reordered run
//! by run when they are built. Left-to-right paragraphs never pay for it.
//!
//! Hyphenation opportunities (soft hyphens, and the language's patterns
//! under `hyphens: auto`) rank below the breaks between words: a word is
//! only split when it would otherwise leave its line.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use unicode_linebreak::{BreakOpportunity, linebreaks};

use super::{Constraint, Ctx, EPSILON, FragKind, Fragment, Glyph, TextRun, WidthMode};
use crate::boxes::{BoxKind, BoxNode};
use crate::diag;
use crate::dom::NodeId;
use crate::style::*;
use crate::text::font::{FontFace, ShapeOptions, ShapedGlyph};

const OBJECT_REPLACEMENT: char = '\u{fffc}';

#[derive(Clone, Copy, Debug)]
struct IGlyph {
    id: u16,
    /// Byte offsets of the cluster in the context's text.
    cluster: u32,
    cluster_end: u32,
    advance: f32,
    x_offset: f32,
    y_offset: f32,
    /// A word separator that justification may stretch.
    space: bool,
    /// A collapsible space that hangs at the end of a line.
    hangs: bool,
}

/// The hyphen shown where a word is broken across lines, shaped with the
/// face and style of the text it follows.
struct HyphenMark {
    /// Text ranges are relative to `text`.
    glyphs: Vec<Glyph>,
    advance: f32,
    text: Rc<str>,
}

enum ItemKind {
    Text {
        font: Arc<FontFace>,
        /// In logical order whatever the direction of the run, so that word
        /// segmentation and splitting always walk increasing text offsets.
        /// A right-to-left run is mirrored when its line is built.
        glyphs: Vec<IGlyph>,
        /// Present when the text may be hyphenated.
        hyphen: Option<Box<HyphenMark>>,
    },
    /// Start of an inline box: margin, then border plus padding.
    Start {
        margin: f32,
        inset: f32,
    },
    End {
        margin: f32,
        inset: f32,
    },
    /// Child index path from the block container to the box.
    Atomic(Vec<u16>),
    Float(Vec<u16>),
    Abs(Vec<u16>),
}

struct Item {
    kind: ItemKind,
    style: Rc<Style>,
    node: Option<NodeId>,
    /// Bidi embedding level of a text run or an atomic box (UAX #9); zero
    /// when the paragraph needs no bidi resolution.
    level: u8,
}

#[derive(Clone, Copy, Debug)]
enum Piece {
    Glyphs {
        item: u32,
        start: u32,
        end: u32,
    },
    Item(u32),
    /// The hyphen of a word broken here; it follows glyphs of `item`.
    Hyphen {
        item: u32,
    },
}

struct Word {
    pieces: Range<usize>,
    /// Width of glyphs and inline box edges; atomic boxes are added at layout.
    width: f32,
    /// Width of the collapsible spaces ending the word.
    trailing: f32,
    /// A forced line break follows.
    mandatory: bool,
    /// `overflow-wrap` allows breaking inside.
    anywhere: bool,
    /// Widest single glyph, the min-content width when `anywhere` applies.
    widest_glyph: f32,
    /// Widest part between hyphenation opportunities, hyphen included: the
    /// min-content width of a word that can be hyphenated.
    hyphen_min: Option<f32>,
}

/// Bidi resolution of a paragraph that needs it (UAX #9).
struct Bidi {
    /// Embedding level of each byte of the text.
    levels: Vec<u8>,
    /// Paragraph embedding level: odd when lines run right to left.
    base: u8,
}

struct Strut {
    ascent: f32,
    descent: f32,
    line_height: f32,
    x_height: f32,
}

pub struct InlineContent {
    text: String,
    items: Vec<Item>,
    pieces: Vec<Piece>,
    words: Vec<Word>,
    strut: Strut,
    /// Contains page-dependent text: only reusable within one generation.
    dynamic: bool,
    /// Sorted text offsets where a word may be broken with a hyphen: after
    /// soft hyphens and, under `hyphens: auto`, where the language allows.
    hyphen_points: Vec<u32>,
    /// `None` for the common case of left-to-right text in a left-to-right
    /// block, which is laid out without any bidi work.
    bidi: Option<Bidi>,
}

impl InlineContent {
    /// Whether lines run right to left.
    fn rtl(&self) -> bool {
        self.bidi.as_ref().is_some_and(|bidi| bidi.base % 2 == 1)
    }
}

pub struct InlineOut<'a> {
    /// Line boxes followed by floats, positioned relative to the content box.
    pub lines: Vec<Fragment<'a>>,
    /// Height of the lines and of the floats among them.
    pub height: f32,
    /// Height of the lines alone: floats may reach below it.
    pub lines_height: f32,
}

fn used_line_height(style: &Style, face: &FontFace) -> f32 {
    match style.line_height {
        // `normal` is the font's ascent plus descent, without the line gap:
        // this is what Pango reports and therefore what WeasyPrint lays out.
        LineHeight::Normal => (face.ascent + face.descent) * style.font_size,
        LineHeight::Number(n) => n * style.font_size,
        LineHeight::Length(l) => l,
    }
}

fn box_at<'a>(root: &'a BoxNode, path: &[u16]) -> &'a BoxNode {
    path.iter()
        .fold(root, |node, &index| &node.children[index as usize])
}

// ---------------------------------------------------------------------------
// Preparation: text collection, shaping, word segmentation
// ---------------------------------------------------------------------------

enum Raw {
    Text {
        start: usize,
        end: usize,
        style: Rc<Style>,
    },
    Start {
        style: Rc<Style>,
        node: Option<NodeId>,
        /// Text offset just after the bidi controls the box injects, if any.
        after_controls: Option<usize>,
    },
    End {
        style: Rc<Style>,
    },
    Atomic {
        path: Vec<u16>,
        style: Rc<Style>,
        node: Option<NodeId>,
        offset: usize,
    },
    Float {
        path: Vec<u16>,
        style: Rc<Style>,
    },
    Abs {
        path: Vec<u16>,
        style: Rc<Style>,
    },
}

struct Collector<'c, 'a, 'p> {
    ctx: &'c Ctx<'a, 'p>,
    text: String,
    raw: Vec<Raw>,
    /// Where each text box starts in `text`, with the DOM node it renders:
    /// its text node, else (generated content) the innermost inline element.
    sources: Vec<(usize, Option<NodeId>)>,
    /// The innermost enclosing inline box generated by an element.
    inline_owner: Option<NodeId>,
    /// The previous character was a collapsible space (or the line start).
    after_space: bool,
    dynamic: bool,
    /// A box asks for bidi treatment through `direction` or `unicode-bidi`,
    /// whatever the characters are.
    explicit_bidi: bool,
}

/// The control characters that stand for `unicode-bidi` on an inline box
/// when the bidi algorithm runs (CSS Writing Modes 3 §2.2, table "bidi
/// control codes injected").
fn bidi_controls(style: &Style) -> (&'static str, &'static str) {
    let rtl = style.direction == Direction::Rtl;
    match style.unicode_bidi {
        UnicodeBidi::Normal => ("", ""),
        UnicodeBidi::Embed => (if rtl { "\u{202b}" } else { "\u{202a}" }, "\u{202c}"),
        UnicodeBidi::Isolate => (if rtl { "\u{2067}" } else { "\u{2066}" }, "\u{2069}"),
        UnicodeBidi::BidiOverride => (if rtl { "\u{202e}" } else { "\u{202d}" }, "\u{202c}"),
        UnicodeBidi::IsolateOverride => (
            if rtl {
                "\u{2068}\u{202e}"
            } else {
                "\u{2068}\u{202d}"
            },
            "\u{202c}\u{2069}",
        ),
        UnicodeBidi::Plaintext => ("\u{2068}", "\u{2069}"),
    }
}

/// Whether a character can change the visual order of a left-to-right
/// paragraph: a strong right-to-left character or an explicit bidi control.
/// Everything below U+0590 is left-to-right or neutral, which makes the scan
/// of Latin text a byte comparison.
fn triggers_bidi(text: &str) -> bool {
    // U+0590 encodes as 0xD6 0x90: any smaller lead byte is out of range.
    text.as_bytes().iter().any(|byte| *byte >= 0xd6)
        && text.chars().any(|c| {
            matches!(
                c,
                '\u{590}'..='\u{8ff}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{fb1d}'..='\u{fdff}'
                    | '\u{fe70}'..='\u{feff}'
                    | '\u{10800}'..='\u{10fff}'
                    | '\u{1e800}'..='\u{1efff}'
            )
        })
}

impl Collector<'_, '_, '_> {
    fn collect(&mut self, parent: &BoxNode, path: &mut Vec<u16>) {
        for (index, child) in parent.children.iter().enumerate() {
            path.push(index as u16);
            match &child.kind {
                BoxKind::Text(parts) => {
                    if parts
                        .iter()
                        .any(|p| !matches!(p, crate::boxes::TextPart::Lit(_)))
                    {
                        self.dynamic = true;
                    }
                    let text = self.ctx.resolve_text(parts);
                    self.sources
                        .push((self.text.len(), child.node.or(self.inline_owner)));
                    self.push_text(&text, &child.style);
                }
                BoxKind::LineBreak => {
                    self.text.push('\n');
                    self.after_space = true;
                }
                BoxKind::Inline => {
                    let (open, close) = bidi_controls(&child.style);
                    // The controls sit between spans: they steer the bidi
                    // algorithm and line breaking but are never shaped.
                    self.text.push_str(open);
                    if !open.is_empty() || child.style.direction == Direction::Rtl {
                        self.explicit_bidi = true;
                    }
                    self.raw.push(Raw::Start {
                        style: child.style.clone(),
                        node: child.node,
                        after_controls: (!open.is_empty()).then_some(self.text.len()),
                    });
                    let outer = self.inline_owner;
                    self.inline_owner = child.node.or(outer);
                    self.collect(child, path);
                    self.text.push_str(close);
                    self.inline_owner = outer;
                    self.raw.push(Raw::End {
                        style: child.style.clone(),
                    });
                }
                BoxKind::RunningAnchor(_) => {}
                _ if child.is_out_of_flow() => self.raw.push(Raw::Abs {
                    path: path.clone(),
                    style: child.style.clone(),
                }),
                _ if child.is_float() => self.raw.push(Raw::Float {
                    path: path.clone(),
                    style: child.style.clone(),
                }),
                _ => {
                    self.raw.push(Raw::Atomic {
                        path: path.clone(),
                        style: child.style.clone(),
                        node: child.node,
                        offset: self.text.len(),
                    });
                    self.text.push(OBJECT_REPLACEMENT);
                    self.after_space = false;
                }
            }
            path.pop();
        }
    }

    fn push_text(&mut self, source: &str, style: &Rc<Style>) {
        let transformed;
        let source = match style.text_transform {
            TextTransform::None => source,
            TextTransform::Uppercase => {
                transformed = source.to_uppercase();
                &transformed
            }
            TextTransform::Lowercase => {
                transformed = source.to_lowercase();
                &transformed
            }
            TextTransform::Capitalize => {
                let mut out = String::with_capacity(source.len());
                let mut at_word_start = true;
                for c in source.chars() {
                    if at_word_start && c.is_alphabetic() {
                        out.extend(c.to_uppercase());
                    } else {
                        out.push(c);
                    }
                    at_word_start = c.is_whitespace();
                }
                transformed = out;
                &transformed
            }
        };
        let ws = style.white_space;
        let mut start = self.text.len();
        let flush = |this: &mut Self, start: usize| {
            if this.text.len() > start {
                this.raw.push(Raw::Text {
                    start,
                    end: this.text.len(),
                    style: style.clone(),
                });
            }
        };
        for c in source.chars() {
            match c {
                '\n' if ws.preserves_newlines() => {
                    flush(self, start);
                    self.text.push('\n');
                    start = self.text.len();
                    self.after_space = true;
                }
                ' ' | '\t' | '\n' | '\r' | '\x0c' if ws.collapses() => {
                    if !self.after_space {
                        self.text.push(' ');
                        self.after_space = true;
                    }
                }
                '\r' => {}
                '\t' => {
                    self.text.push(' ');
                    self.after_space = false;
                }
                c => {
                    self.text.push(c);
                    self.after_space = false;
                }
            }
        }
        flush(self, start);
    }
}

/// Characters a font may lack without needing a fallback face: the shaper
/// synthesizes them from the space glyph.
fn is_space_like(c: char) -> bool {
    matches!(
        c,
        ' ' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    ) || matches!(
        c,
        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
    ) || matches!(
        // Bidi controls written in the text: invisible, and looking for a
        // fallback face would cut the run they sit in.
        c,
        '\u{61c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn prepare<'a>(ctx: &Ctx<'a, '_>, b: &'a BoxNode) -> Rc<InlineContent> {
    if let Some((generation, content)) = b.inline_cache.borrow().as_ref()
        && (!content.dynamic || *generation == ctx.generation)
    {
        return content.clone();
    }
    let mut collector = Collector {
        ctx,
        text: String::new(),
        raw: Vec::new(),
        sources: Vec::new(),
        inline_owner: None,
        after_space: true,
        dynamic: false,
        explicit_bidi: b.style.direction == Direction::Rtl
            || b.style.unicode_bidi == UnicodeBidi::Plaintext,
    };
    // An override on the block container applies to all of its text.
    if matches!(
        b.style.unicode_bidi,
        UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride
    ) {
        collector.text.push(if b.style.direction == Direction::Rtl {
            '\u{202e}'
        } else {
            '\u{202d}'
        });
        collector.explicit_bidi = true;
    }
    collector.collect(b, &mut Vec::new());
    let Collector {
        text,
        raw,
        sources,
        dynamic,
        explicit_bidi,
        ..
    } = collector;

    // ---- bidi resolution ----
    let bidi = (explicit_bidi || triggers_bidi(&text)).then(|| resolve_bidi(&text, &b.style));

    // ---- break opportunities ----
    let nowrap_at = |offset: usize| -> bool {
        raw.iter().any(|r| match r {
            Raw::Text { start, end, style } => {
                *start < offset && offset <= *end && !style.white_space.wraps()
            }
            _ => false,
        })
    };
    let mut breaks: Vec<(usize, bool)> = linebreaks(&text)
        .filter(|(offset, _)| *offset < text.len())
        .filter_map(|(offset, kind)| match kind {
            BreakOpportunity::Mandatory => Some((offset, true)),
            BreakOpportunity::Allowed => (!nowrap_at(offset)).then_some((offset, false)),
        })
        .collect();

    // ---- hyphenation opportunities ----
    let hyphen_points = hyphenation_points(&text, &raw, &mut breaks);

    // ---- shaping ----
    let levels = bidi.as_ref().map(|bidi| bidi.levels.as_slice());
    let mut items: Vec<Item> = Vec::with_capacity(raw.len());
    // Text offset at which each item sits, for word segmentation.
    let mut offsets: Vec<usize> = Vec::with_capacity(raw.len());
    let mut cursor = 0usize;
    for r in raw {
        match r {
            Raw::Text { start, end, style } => {
                cursor = end;
                let span = Span { start, end, levels };
                shape_span(ctx, &text, span, &style, &mut items, &mut offsets);
            }
            Raw::Start {
                style,
                node,
                after_controls,
            } => {
                let e = super::Edges::of(&style, 0.0);
                // The box starts on its right side when it is right-to-left
                // (CSS 2 §8.6).
                let side = if style.direction == Direction::Rtl {
                    RIGHT
                } else {
                    LEFT
                };
                offsets.push(after_controls.unwrap_or(cursor));
                items.push(Item {
                    kind: ItemKind::Start {
                        margin: e.margin[side],
                        inset: e.border[side] + e.padding[side],
                    },
                    style,
                    node,
                    level: 0,
                });
            }
            Raw::End { style } => {
                let e = super::Edges::of(&style, 0.0);
                let side = if style.direction == Direction::Rtl {
                    LEFT
                } else {
                    RIGHT
                };
                offsets.push(cursor);
                items.push(Item {
                    kind: ItemKind::End {
                        margin: e.margin[side],
                        inset: e.border[side] + e.padding[side],
                    },
                    style,
                    node: None,
                    level: 0,
                });
            }
            Raw::Atomic {
                path,
                style,
                node,
                offset,
            } => {
                cursor = offset + OBJECT_REPLACEMENT.len_utf8();
                offsets.push(offset);
                items.push(Item {
                    kind: ItemKind::Atomic(path),
                    style,
                    node,
                    level: levels.map_or(0, |levels| levels[offset]),
                });
            }
            Raw::Float { path, style } => {
                offsets.push(cursor);
                items.push(Item {
                    kind: ItemKind::Float(path),
                    style,
                    node: None,
                    level: 0,
                });
            }
            Raw::Abs { path, style } => {
                offsets.push(cursor);
                items.push(Item {
                    kind: ItemKind::Abs(path),
                    style,
                    node: None,
                    level: 0,
                });
            }
        }
    }

    // Tagged PDF files each text run under the DOM node it renders: the
    // text box that covers the item's first character.
    for (item, offset) in items.iter_mut().zip(&offsets) {
        if matches!(item.kind, ItemKind::Text { .. }) {
            let covering = sources.partition_point(|(start, _)| start <= offset);
            item.node = covering.checked_sub(1).and_then(|i| sources[i].1);
        }
    }

    // ---- words ----
    let mut pieces: Vec<Piece> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut builder = WordBuilder::default();
    let mut next_break = 0usize;
    // Closes the current word at every break opportunity at or before `offset`.
    let mut break_before =
        |offset: usize, builder: &mut WordBuilder, pieces: &[Piece], words: &mut Vec<Word>| {
            while next_break < breaks.len() && breaks[next_break].0 <= offset {
                let mandatory = breaks[next_break].1;
                next_break += 1;
                if builder.start < pieces.len() || mandatory {
                    words.push(builder.finish(pieces.len(), mandatory));
                }
            }
        };
    for (index, item) in items.iter().enumerate() {
        let index32 = index as u32;
        match &item.kind {
            ItemKind::Text { glyphs, .. } => {
                let anywhere = item.style.overflow_wrap != OverflowWrap::Normal;
                for (g, glyph) in glyphs.iter().enumerate() {
                    break_before(glyph.cluster as usize, &mut builder, &pieces, &mut words);
                    // Extend the word's current glyph piece when it is contiguous.
                    let in_word = pieces.len() > builder.start;
                    match pieces.last_mut() {
                        Some(Piece::Glyphs { item: i, end, .. })
                            if in_word && *i == index32 && *end == g as u32 =>
                        {
                            *end += 1;
                        }
                        _ => pieces.push(Piece::Glyphs {
                            item: index32,
                            start: g as u32,
                            end: g as u32 + 1,
                        }),
                    }
                    builder.add_glyph(glyph, anywhere);
                }
            }
            ItemKind::Start { margin, inset } => {
                break_before(offsets[index], &mut builder, &pieces, &mut words);
                pieces.push(Piece::Item(index32));
                builder.width += margin + inset;
            }
            ItemKind::End { margin, inset } => {
                pieces.push(Piece::Item(index32));
                builder.width += margin + inset;
            }
            ItemKind::Atomic(_) => {
                break_before(offsets[index], &mut builder, &pieces, &mut words);
                pieces.push(Piece::Item(index32));
                builder.trailing = 0.0;
                builder.anywhere = false;
            }
            ItemKind::Float(_) | ItemKind::Abs(_) => pieces.push(Piece::Item(index32)),
        }
    }
    if builder.start < pieces.len() {
        words.push(builder.finish(pieces.len(), false));
    }
    if !hyphen_points.is_empty() {
        for word in &mut words {
            word.hyphen_min = hyphenated_min_width(word, &pieces, &items, &hyphen_points);
        }
    }

    // ---- strut ----
    let strut = match ctx.fonts.resolve(
        &b.style.font_family,
        b.style.font_weight,
        b.style.font_style == FontStyle::Italic,
    ) {
        Ok(chain) => {
            let face = chain.primary();
            Strut {
                ascent: face.ascent * b.style.font_size,
                descent: face.descent * b.style.font_size,
                line_height: used_line_height(&b.style, face),
                x_height: face.x_height * b.style.font_size,
            }
        }
        Err(error) => {
            ctx.fail(error);
            Strut {
                ascent: b.style.font_size * 0.8,
                descent: b.style.font_size * 0.2,
                line_height: b.style.font_size * 1.2,
                x_height: b.style.font_size * 0.5,
            }
        }
    };

    let content = Rc::new(InlineContent {
        text,
        items,
        pieces,
        words,
        strut,
        dynamic,
        hyphen_points,
        bidi,
    });
    *b.inline_cache.borrow_mut() = Some((ctx.generation, content.clone()));
    content
}

/// Runs the Unicode bidirectional algorithm over the text of one inline
/// formatting context, taken as a single bidi paragraph.
fn resolve_bidi(text: &str, style: &Style) -> Bidi {
    use unicode_bidi::{Level, ParagraphBidiInfo};

    let base = match (style.unicode_bidi, style.direction) {
        // `plaintext`: the first strong character decides (rules P2 and P3).
        (UnicodeBidi::Plaintext, _) => None,
        (_, Direction::Ltr) => Some(Level::ltr()),
        (_, Direction::Rtl) => Some(Level::rtl()),
    };
    // A forced line break does not end the bidi paragraph: embeddings opened
    // by an inline box must survive it (CSS Writing Modes 3 §2.4.3). A line
    // feed is a paragraph separator to UAX #9, so it is handed over as a
    // form feed, which has the same length and the whitespace class.
    let replaced;
    let source = if text.contains('\n') {
        replaced = text.replace('\n', "\u{c}");
        replaced.as_str()
    } else {
        text
    };
    let info = ParagraphBidiInfo::new(source, base);
    Bidi {
        levels: info.levels.iter().map(Level::number).collect(),
        base: info.paragraph_level.number(),
    }
}

/// The hyphenation patterns for a language tag (BCP 47): its primary subtag
/// decides, as a two-letter or the usual three-letter code.
fn hyphenation_lang(tag: &str) -> Option<hypher::Lang> {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let code: [u8; 2] = match primary.as_str() {
        "eng" => *b"en",
        "fra" | "fre" => *b"fr",
        "deu" | "ger" => *b"de",
        "spa" => *b"es",
        "ita" => *b"it",
        "por" => *b"pt",
        "nld" | "dut" => *b"nl",
        other => other.as_bytes().try_into().ok()?,
    };
    hypher::Lang::from_iso(code)
}

/// Collects the offsets where words may be broken with a hyphen, and removes
/// from `breaks` the plain break opportunities that soft hyphens stand for.
///
/// Costs two cheap scans when the text has no soft hyphen and no span asks
/// for `hyphens: auto`.
fn hyphenation_points(text: &str, raw: &[Raw], breaks: &mut Vec<(usize, bool)>) -> Vec<u32> {
    let mut points: Vec<u32> = Vec::new();
    let style_at = |offset: usize| -> Option<&Rc<Style>> {
        raw.iter().find_map(|r| match r {
            Raw::Text { start, end, style } if *start <= offset && offset < *end => Some(style),
            _ => None,
        })
    };

    // Soft hyphens. UAX #14 allows a break after U+00AD, but that break shows
    // a hyphen and `hyphens: none` forbids it: it becomes a hyphenation
    // opportunity instead of a word boundary.
    if text.contains('\u{ad}') {
        for (offset, _) in text.match_indices('\u{ad}') {
            let Some(style) = style_at(offset) else {
                continue;
            };
            let after = offset + '\u{ad}'.len_utf8();
            breaks.retain(|(at, mandatory)| *at != after || *mandatory);
            let continues = text[after..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace());
            if style.hyphens != Hyphens::None && style.white_space.wraps() && continues {
                points.push(after as u32);
            }
        }
    }

    // Automatic hyphenation, over maximal stretches of text sharing a
    // language so that a word crossing inline boxes is looked up whole.
    let mut stretch: Option<(usize, usize, hypher::Lang, [u8; 3])> = None;
    let mut flush = |stretch: &mut Option<(usize, usize, hypher::Lang, [u8; 3])>| {
        if let Some((start, end, lang, limits)) = stretch.take() {
            hyphenate_stretch(text, start, end, lang, limits, &mut points);
        }
    };
    for r in raw {
        let Raw::Text { start, end, style } = r else {
            continue;
        };
        if style.hyphens != Hyphens::Auto || !style.white_space.wraps() {
            continue;
        }
        let lang = match style.lang.as_deref() {
            None => {
                diag::warn(
                    "hyphens: auto needs the language of the text: set a `lang` attribute; \
                     no automatic hyphenation was applied",
                );
                continue;
            }
            Some(tag) => match hyphenation_lang(tag) {
                Some(lang) => lang,
                None => {
                    diag::warn(format!(
                        "no hyphenation patterns for language `{tag}`; \
                         hyphens: auto was not applied to it"
                    ));
                    continue;
                }
            },
        };
        let limits = style.hyphenate_limit_chars;
        match &mut stretch {
            Some((_, last_end, last_lang, last_limits))
                if *last_end == *start && *last_lang == lang && *last_limits == limits =>
            {
                *last_end = *end;
            }
            _ => {
                flush(&mut stretch);
                stretch = Some((*start, *end, lang, limits));
            }
        }
    }
    flush(&mut stretch);

    points.sort_unstable();
    points.dedup();
    points
}

/// Adds the hyphenation opportunities of every word of `text[start..end]`.
fn hyphenate_stretch(
    text: &str,
    start: usize,
    end: usize,
    lang: hypher::Lang,
    limits: [u8; 3],
    points: &mut Vec<u32>,
) {
    // `hyphenate-limit-chars: auto` is 5 2 2 (CSS Text 4 §5.3). The patterns
    // of a language are only valid within its own minimums, which therefore
    // bound whatever the style asks for.
    let or_auto = |value: u8, auto: usize| if value == 0 { auto } else { value as usize };
    let (lang_before, lang_after) = lang.bounds();
    let min_word = or_auto(limits[0], 5);
    let min_before = or_auto(limits[1], 2).max(lang_before);
    let min_after = or_auto(limits[2], 2).max(lang_after);

    let stretch = &text[start..end];
    let mut word_start: Option<usize> = None;
    let ends = stretch
        .char_indices()
        .chain(std::iter::once((stretch.len(), ' ')));
    for (offset, c) in ends {
        let in_word = c.is_alphanumeric() || c == '\u{ad}';
        match (word_start, in_word) {
            (None, true) => word_start = Some(offset),
            (Some(from), false) => {
                word_start = None;
                let word = &stretch[from..offset];
                let mut count = 0usize;
                let mut lowercase = false;
                let mut skip = false;
                for c in word.chars() {
                    count += 1;
                    lowercase |= !c.is_uppercase();
                    // Soft hyphens take priority over the patterns within a
                    // word (CSS Text 3 §5.4); numbers and codes are left whole.
                    skip |= c == '\u{ad}' || c.is_numeric();
                }
                // All-capital words are acronyms more often than not.
                if skip || !lowercase || count < min_word.max(min_before + min_after) {
                    continue;
                }
                let mut at = start + from;
                let mut syllables =
                    hypher::hyphenate_bounded(word, lang, min_before, min_after).peekable();
                while let Some(syllable) = syllables.next() {
                    at += syllable.len();
                    if syllables.peek().is_some() {
                        points.push(at as u32);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The min-content width of a word with hyphenation opportunities: its
/// widest part once broken at every one of them, hyphens included.
fn hyphenated_min_width(
    word: &Word,
    pieces: &[Piece],
    items: &[Item],
    points: &[u32],
) -> Option<f32> {
    let mut part = 0.0f32;
    let mut widest = 0.0f32;
    let mut found = false;
    // The text item of the previous glyph, whose hyphen a break would show.
    let mut previous: Option<&ItemKind> = None;
    for piece in &pieces[word.pieces.clone()] {
        match *piece {
            Piece::Glyphs { item, start, end } => {
                let kind = &items[item as usize].kind;
                let ItemKind::Text { glyphs, .. } = kind else {
                    continue;
                };
                for index in start as usize..end as usize {
                    let glyph = &glyphs[index];
                    let starts_cluster = index == 0 || glyphs[index - 1].cluster != glyph.cluster;
                    if starts_cluster
                        && let Some(before) = previous
                        && points.binary_search(&glyph.cluster).is_ok()
                    {
                        widest = widest.max(part + hyphen_advance(before));
                        part = 0.0;
                        found = true;
                    }
                    part += glyph.advance;
                    previous = Some(kind);
                }
            }
            Piece::Item(index) => {
                if let ItemKind::Start { margin, inset } | ItemKind::End { margin, inset } =
                    items[index as usize].kind
                {
                    part += margin + inset;
                }
            }
            Piece::Hyphen { .. } => {}
        }
    }
    found.then(|| widest.max(part - word.trailing))
}

fn hyphen_advance(kind: &ItemKind) -> f32 {
    match kind {
        ItemKind::Text {
            hyphen: Some(mark), ..
        } => mark.advance,
        _ => 0.0,
    }
}

#[derive(Default)]
struct WordBuilder {
    start: usize,
    width: f32,
    trailing: f32,
    anywhere: bool,
    has_glyphs: bool,
    widest_glyph: f32,
}

impl WordBuilder {
    fn add_glyph(&mut self, glyph: &IGlyph, anywhere: bool) {
        self.width += glyph.advance;
        if glyph.hangs {
            self.trailing += glyph.advance;
        } else {
            self.trailing = 0.0;
        }
        self.anywhere = if self.has_glyphs {
            self.anywhere && anywhere
        } else {
            anywhere
        };
        self.has_glyphs = true;
        self.widest_glyph = self.widest_glyph.max(glyph.advance);
    }

    fn finish(&mut self, end: usize, mandatory: bool) -> Word {
        let word = Word {
            pieces: self.start..end,
            width: self.width,
            trailing: self.trailing,
            mandatory,
            anywhere: self.anywhere && self.has_glyphs,
            widest_glyph: self.widest_glyph,
            hyphen_min: None,
        };
        *self = WordBuilder {
            start: end,
            ..WordBuilder::default()
        };
        word
    }
}

/// A styled stretch of the context's text, with the bidi levels of the
/// whole text when the paragraph is bidirectional.
#[derive(Clone, Copy)]
struct Span<'t> {
    start: usize,
    end: usize,
    levels: Option<&'t [u8]>,
}

/// A run of one face, and in bidirectional text of one level and script.
struct FaceRun {
    start: usize,
    end: usize,
    face: Arc<FontFace>,
    level: u8,
    script: Option<unicode_script::Script>,
}

/// The script a character shapes with; `None` for characters that take the
/// script of their neighbours (punctuation, spaces, combining marks).
fn shaping_script(c: char) -> Option<unicode_script::Script> {
    use unicode_script::{Script, UnicodeScript};
    match c.script() {
        Script::Common | Script::Inherited | Script::Unknown => None,
        script => Some(script),
    }
}

/// The hyphen for text of the given style and face. `hyphenate-character:
/// auto` is U+2010 HYPHEN, which is what WeasyPrint draws, or the ASCII
/// hyphen-minus when the face lacks it.
fn hyphen_mark(
    ctx: &Ctx<'_, '_>,
    face: &FontFace,
    style: &Style,
    options: ShapeOptions,
) -> Option<Box<HyphenMark>> {
    let text: Rc<str> = match &style.hyphenate_character {
        Some(text) => text.clone(),
        None if face.has_glyph('\u{2010}') => Rc::from("\u{2010}"),
        None if face.has_glyph('-') => Rc::from("-"),
        None => return None,
    };
    let shaped = ctx.fonts.shape(
        face,
        &text,
        ShapeOptions {
            rtl: false,
            ..options
        },
    );
    let size = style.font_size;
    let mut glyphs: Vec<Glyph> = Vec::with_capacity(shaped.len());
    let mut advance = 0.0f32;
    for (index, g) in shaped.iter().enumerate() {
        let text_end = shaped[index + 1..]
            .iter()
            .map(|next| next.cluster)
            .find(|cluster| *cluster > g.cluster)
            .unwrap_or(text.len() as u32);
        let mut width = g.advance * size;
        if index + 1 == shaped.len() {
            width += style.letter_spacing;
        }
        advance += width;
        glyphs.push(Glyph {
            id: g.id,
            advance: width,
            x_offset: g.x_offset * size,
            y_offset: g.y_offset * size,
            text_start: g.cluster,
            text_end,
        });
    }
    Some(Box::new(HyphenMark {
        glyphs,
        advance,
        text,
    }))
}

/// Shapes one styled span, splitting it by font coverage and, in
/// bidirectional text, by embedding level and script.
fn shape_span(
    ctx: &Ctx<'_, '_>,
    text: &str,
    span: Span<'_>,
    style: &Rc<Style>,
    items: &mut Vec<Item>,
    offsets: &mut Vec<usize>,
) {
    let Span { start, end, levels } = span;
    let chain = match ctx.fonts.resolve(
        &style.font_family,
        style.font_weight,
        style.font_style == FontStyle::Italic,
    ) {
        Ok(chain) => chain,
        Err(error) => {
            ctx.fail(error);
            return;
        }
    };
    let span = &text[start..end];
    let primary = chain.primary();

    // Split into runs of one face each.
    let mut runs: Vec<FaceRun> = Vec::new();
    for (offset, c) in span.char_indices() {
        let face = if primary.has_glyph(c) {
            primary.clone()
        } else if is_space_like(c) || c.is_control() {
            // Neutral characters continue the current run.
            runs.last()
                .map_or_else(|| primary.clone(), |last| last.face.clone())
        } else {
            ctx.fonts.face_for_char(&chain, c)
        };
        let char_end = offset + c.len_utf8();
        // The shaper works on one direction and one script at a time. Plain
        // left-to-right paragraphs keep whole-span runs: the shaper's own
        // guess has always served them, and their output must not move.
        let level = levels.map_or(0, |levels| levels[start + offset]);
        let script = levels.and_then(|_| shaping_script(c));
        match runs.last_mut() {
            Some(last)
                if last.face.id == face.id
                    && last.level == level
                    && (script.is_none() || last.script.is_none() || script == last.script) =>
            {
                last.end = char_end;
                last.script = last.script.or(script);
            }
            _ => runs.push(FaceRun {
                start: offset,
                end: char_end,
                face,
                level,
                script,
            }),
        }
    }

    let size = style.font_size;
    let hyphenates = match style.hyphens {
        Hyphens::Auto => style.white_space.wraps(),
        Hyphens::Manual => span.contains('\u{ad}'),
        Hyphens::None => false,
    };
    for run in runs {
        let (run_start, run_end, face) = (run.start, run.end, run.face);
        let options = ShapeOptions {
            ligatures: style.letter_spacing == 0.0,
            tabular_nums: style.tabular_nums,
            rtl: run.level % 2 == 1,
        };
        let run_text = &span[run_start..run_end];
        let visual = ctx.fonts.shape(&face, run_text, options);
        let logical: Vec<ShapedGlyph>;
        let shaped: &[ShapedGlyph] = if options.rtl {
            // Back to logical order; the line builder mirrors the run again.
            logical = visual.iter().rev().copied().collect();
            &logical
        } else {
            &visual
        };
        let base = (start + run_start) as u32;
        let limit = (start + run_end) as u32;
        let mut glyphs: Vec<IGlyph> = Vec::with_capacity(shaped.len());
        for (index, g) in shaped.iter().enumerate() {
            let cluster = base + g.cluster;
            // The cluster ends where the next distinct cluster starts.
            let cluster_end = shaped[index + 1..]
                .iter()
                .map(|n| base + n.cluster)
                .find(|c| *c > cluster)
                .unwrap_or(limit);
            let last_of_cluster = shaped.get(index + 1).is_none_or(|n| n.cluster != g.cluster);
            let c = text[cluster as usize..].chars().next().unwrap_or(' ');
            let space = c == ' ' || c == '\u{a0}';
            let mut advance = g.advance * size;
            if last_of_cluster {
                advance += style.letter_spacing;
                if space {
                    advance += style.word_spacing;
                }
            }
            glyphs.push(IGlyph {
                id: g.id,
                cluster,
                cluster_end,
                advance,
                x_offset: g.x_offset * size,
                y_offset: g.y_offset * size,
                space,
                hangs: c == ' ' && style.white_space != WhiteSpace::Pre,
            });
        }
        let hyphen = if hyphenates {
            hyphen_mark(ctx, &face, style, options)
        } else {
            None
        };
        offsets.push(start + run_start);
        items.push(Item {
            kind: ItemKind::Text {
                font: face,
                glyphs,
                hyphen,
            },
            style: style.clone(),
            node: None,
            level: run.level,
        });
    }
}

// ---------------------------------------------------------------------------
// Intrinsic sizes
// ---------------------------------------------------------------------------

/// Min-content and max-content widths of an inline formatting context.
pub fn intrinsic<'a>(ctx: &Ctx<'a, '_>, b: &'a BoxNode) -> (f32, f32) {
    let content = prepare(ctx, b);
    let mut min = 0.0f32;
    let mut max = 0.0f32;
    let mut line = 0.0f32;
    let mut line_trailing = 0.0f32;
    for word in &content.words {
        let (mut atomic_min, mut atomic_max) = (0.0f32, 0.0f32);
        for piece in &content.pieces[word.pieces.clone()] {
            if let Piece::Item(i) = piece
                && let ItemKind::Atomic(path) | ItemKind::Float(path) =
                    &content.items[*i as usize].kind
            {
                let (lo, hi) = ctx.intrinsic_outer(box_at(b, path));
                atomic_min += lo;
                atomic_max += hi;
            }
        }
        let word_min = if word.anywhere {
            word.widest_glyph
        } else if let Some(hyphenated) = word.hyphen_min {
            hyphenated
        } else {
            word.width - word.trailing
        };
        min = min.max(word_min + atomic_min);
        line += word.width + atomic_max;
        line_trailing = word.trailing;
        if word.mandatory {
            max = max.max(line - line_trailing);
            line = 0.0;
            line_trailing = 0.0;
        }
    }
    max = max.max(line - line_trailing);
    (min, max.max(min))
}

// ---------------------------------------------------------------------------
// Line layout
// ---------------------------------------------------------------------------

struct AtomicLaid<'a> {
    frag: Fragment<'a>,
    margin: [f32; 4],
    /// Baseline from the top margin edge.
    baseline: f32,
}

struct FloatRect {
    left: bool,
    top: f32,
    bottom: f32,
    width: f32,
}

struct OpenBox {
    item: u32,
    /// Left border edge on the current line.
    x0: f32,
    /// Whether the box starts on this line (and so paints its left edge).
    starts_here: bool,
    /// Insertion index among the line's fragments.
    insert_at: usize,
    /// Baseline shift, positive downward, including ancestors'.
    shift: f32,
}

/// A fragment placed horizontally on a line, awaiting vertical placement.
struct Placed<'a> {
    frag: Fragment<'a>,
    /// Extent above and below the baseline that the fragment needs.
    ascent: f32,
    descent: f32,
    /// Top of the fragment relative to the baseline.
    top: f32,
    align: VAlign,
}

/// Emits the decoration fragment of an inline box for the current line.
fn close_box<'a>(
    ctx: &Ctx<'a, '_>,
    content: &InlineContent,
    open: OpenBox,
    x_end: f32,
    ends_here: bool,
    placed: &mut Vec<Placed<'a>>,
) {
    let bounds = (open.x0, x_end);
    let edges = (open.starts_here, ends_here);
    if let Some(fragment) = box_fragment(ctx, content, open.item, open.shift, bounds, edges) {
        let insert_at = open.insert_at.min(placed.len());
        placed.insert(insert_at, fragment);
    }
}

/// The decoration fragment of the inline box of `item` between the two
/// `bounds`, when it has anything to paint or to locate. `edges` tells
/// whether the fragment carries the left and the right edge of the box.
fn box_fragment<'a>(
    ctx: &Ctx<'a, '_>,
    content: &InlineContent,
    item: u32,
    shift: f32,
    bounds: (f32, f32),
    edges: (bool, bool),
) -> Option<Placed<'a>> {
    let item = &content.items[item as usize];
    let style = &item.style;
    if !(style.has_decoration() || item.node.is_some()) {
        return None;
    }
    let chain = ctx
        .fonts
        .resolve(
            &style.font_family,
            style.font_weight,
            style.font_style == FontStyle::Italic,
        )
        .ok()?;
    let face = chain.primary();
    let e = super::Edges::of(style, 0.0);
    let ascent = face.ascent * style.font_size;
    let descent = face.descent * style.font_size;
    let mut frag = Fragment::new(
        FragKind::InlineBox {
            starts: edges.0,
            ends: edges.1,
        },
        style.clone(),
        (bounds.1 - bounds.0).max(0.0),
        ascent + descent + e.inset_y(),
    );
    frag.x = bounds.0;
    frag.node = item.node;
    frag.brk.monolithic = true;
    let top = shift - ascent - e.border[TOP] - e.padding[TOP];
    Some(Placed {
        frag,
        ascent: 0.0,
        descent: 0.0,
        top,
        align: VAlign::Baseline,
    })
}

struct LineState<'c, 'a, 'p> {
    ctx: &'c Ctx<'a, 'p>,
    root: &'a BoxNode,
    content: &'c InlineContent,
    width: f32,
    cb_height: Option<f32>,
    atomics: Vec<Option<AtomicLaid<'a>>>,
    floats: Vec<FloatRect>,
    float_frags: Vec<Fragment<'a>>,
    /// Inline boxes open at the start of the next line.
    open: Vec<(u32, f32)>,
}

pub fn layout<'a>(
    ctx: &Ctx<'a, '_>,
    b: &'a BoxNode,
    width: f32,
    cb_height: Option<f32>,
) -> InlineOut<'a> {
    let content = prepare(ctx, b);
    let mut state = LineState {
        ctx,
        root: b,
        content: &content,
        width,
        cb_height,
        atomics: (0..content.items.len()).map(|_| None).collect(),
        floats: Vec::new(),
        float_frags: Vec::new(),
        open: Vec::new(),
    };
    let style = &b.style;
    let mut lines: Vec<Fragment<'a>> = Vec::new();
    let mut y = 0.0f32;
    let mut word_index = 0usize;
    let mut carry: Vec<Piece> = Vec::new();
    // The word a carried remainder belongs to ended with a forced break.
    let mut carry_mandatory = false;
    // The word a carried remainder belongs to may break anywhere.
    let mut carry_anywhere = true;
    let mut first_line = true;
    let rtl = content.rtl();

    while word_index < content.words.len() || !carry.is_empty() {
        let indent = if first_line {
            style.text_indent.or_zero(width)
        } else {
            0.0
        };
        let (mut inset_left, mut inset_right) = state.float_insets(y, content.strut.line_height);
        let mut available = width - inset_left - inset_right - indent;

        let mut line: Vec<Piece> = std::mem::take(&mut carry);
        let mut x = state.pieces_width(&line);
        let mut trailing = 0.0f32;
        let mut mandatory = false;
        let mut has_content = !line.is_empty();
        let mut full = false;

        // The remainder of a word broken on the previous line may itself
        // overflow: hyphenate it again, or break it anywhere if it may be.
        if has_content && x > available + EPSILON {
            let split = match state.hyphen_split(&line, available.max(0.0), !carry_anywhere) {
                Some(split) => Some(split),
                None if carry_anywhere => Some(state.split_pieces(&line, available.max(0.0))),
                None => None,
            };
            if let Some((head, tail)) = split
                && !tail.is_empty()
            {
                line = head;
                carry = tail;
                full = true;
            }
        }
        if has_content && !full && carry_mandatory {
            mandatory = true;
            carry_mandatory = false;
            full = true;
        }

        while !full && word_index < content.words.len() {
            let word = &content.words[word_index];
            let word_pieces = &content.pieces[word.pieces.clone()];
            let word_width = word.width + state.atomic_width(word_pieces);
            let fits = x + word_width - word.trailing <= available + EPSILON;
            // A word that does not fit goes to the next line, unless a
            // hyphenation opportunity lets its beginning fill this one: such
            // breaks rank below the spaces between words and are only
            // looked for here.
            let mut hyphenated = None;
            if !fits && has_content {
                hyphenated = state.hyphen_split(word_pieces, available - x, false);
                if hyphenated.is_none() {
                    break;
                }
            }
            // Floats in this word take their place before the word is committed.
            for piece in word_pieces {
                if let Piece::Item(i) = piece
                    && matches!(content.items[*i as usize].kind, ItemKind::Float(_))
                {
                    state.place_float(*i, y);
                    let insets = state.float_insets(y, content.strut.line_height);
                    inset_left = insets.0;
                    inset_right = insets.1;
                    available = width - inset_left - inset_right - indent;
                }
            }
            if !fits && hyphenated.is_none() {
                // Alone on its line and still too wide: the word is cut at
                // the last opportunity that fits, or at the first one when it
                // cannot break anywhere and would overflow all the same.
                hyphenated = state.hyphen_split(word_pieces, available - x, !word.anywhere);
            }
            if let Some((head, tail)) = hyphenated {
                line.extend(head);
                word_index += 1;
                carry = tail;
                carry_mandatory = word.mandatory;
                carry_anywhere = word.anywhere;
                has_content = true;
                break;
            }
            if !fits && word.anywhere {
                // Emergency break: keep what fits, carry the rest.
                let (head, tail) = state.split_pieces(word_pieces, (available - x).max(0.0));
                line.extend(head);
                word_index += 1;
                if tail.is_empty() {
                    mandatory = word.mandatory;
                } else {
                    carry = tail;
                    carry_mandatory = word.mandatory;
                    carry_anywhere = true;
                }
                has_content = true;
                trailing = 0.0;
                break;
            }
            line.extend_from_slice(word_pieces);
            x += word_width;
            trailing = word.trailing;
            has_content = has_content || word_pieces.iter().any(|p| state.is_content(p));
            word_index += 1;
            if word.mandatory {
                mandatory = true;
                break;
            }
        }
        let _ = trailing;

        let last = word_index >= content.words.len() && carry.is_empty();
        let justify = style.text_align == TextAlign::Justify && !last && !mandatory;
        // The indent sits at the start of the line: on the right when lines
        // run right to left.
        let x_start = inset_left + if rtl { 0.0 } else { indent };
        let mut frag = state.build_line(line, x_start, available, justify, style.text_align);
        if !has_content && !mandatory {
            // A line holding only out-of-flow boxes takes no space.
            for child in &mut frag.children {
                child.y = 0.0;
            }
            frag.h = 0.0;
            frag.kind = FragKind::Line { baseline: 0.0 };
        }
        frag.y = y;
        y += frag.h;
        lines.push(frag);
        first_line = false;
    }

    let mut height = y;
    for float in &state.floats {
        height = height.max(float.bottom);
    }
    lines.append(&mut state.float_frags);
    InlineOut {
        lines,
        height,
        lines_height: y,
    }
}

impl<'a> LineState<'_, 'a, '_> {
    fn item(&self, index: u32) -> &Item {
        &self.content.items[index as usize]
    }

    fn glyphs(&self, item: u32) -> &[IGlyph] {
        match &self.item(item).kind {
            ItemKind::Text { glyphs, .. } => glyphs,
            _ => &[],
        }
    }

    fn is_content(&self, piece: &Piece) -> bool {
        match piece {
            Piece::Glyphs { .. } | Piece::Hyphen { .. } => true,
            Piece::Item(i) => matches!(self.item(*i).kind, ItemKind::Atomic(_)),
        }
    }

    /// Splits `pieces` at a hyphenation opportunity: the last one whose
    /// head fits in `room` with its hyphen, or with `force` the first one
    /// when none fits. The head ends with the hyphen.
    fn hyphen_split(
        &mut self,
        pieces: &[Piece],
        room: f32,
        force: bool,
    ) -> Option<(Vec<Piece>, Vec<Piece>)> {
        let content = self.content;
        let points = &content.hyphen_points;
        if points.is_empty() {
            return None;
        }
        let mut x = 0.0f32;
        // Piece index, glyph index, and the item whose hyphen is shown.
        let mut best: Option<(usize, u32, u32)> = None;
        let mut previous: Option<u32> = None;
        'scan: for (index, piece) in pieces.iter().enumerate() {
            match *piece {
                Piece::Glyphs { item, start, end } => {
                    let ItemKind::Text { glyphs, .. } = &content.items[item as usize].kind else {
                        continue;
                    };
                    for at in start..end {
                        let glyph = &glyphs[at as usize];
                        let starts_cluster =
                            at == 0 || glyphs[at as usize - 1].cluster != glyph.cluster;
                        if starts_cluster
                            && let Some(before) = previous
                            && points.binary_search(&glyph.cluster).is_ok()
                        {
                            let width = x + hyphen_advance(&content.items[before as usize].kind);
                            let fits = width <= room + EPSILON;
                            if fits || (force && best.is_none()) {
                                best = Some((index, at, before));
                            }
                            if !fits {
                                break 'scan;
                            }
                        }
                        x += glyph.advance;
                        previous = Some(item);
                    }
                }
                Piece::Item(_) => x += self.pieces_width(std::slice::from_ref(piece)),
                Piece::Hyphen { .. } => {}
            }
        }
        let (index, at, before) = best?;
        let Piece::Glyphs { item, start, end } = pieces[index] else {
            return None;
        };
        let mut head: Vec<Piece> = pieces[..index].to_vec();
        if at > start {
            head.push(Piece::Glyphs {
                item,
                start,
                end: at,
            });
        }
        // The hyphen follows the last glyph, inside any inline box that
        // closes between that glyph and the break.
        let after_glyphs = head
            .iter()
            .rposition(|p| matches!(p, Piece::Glyphs { .. }))
            .map_or(head.len(), |last| last + 1);
        head.insert(after_glyphs, Piece::Hyphen { item: before });
        let mut tail = vec![Piece::Glyphs {
            item,
            start: at,
            end,
        }];
        tail.extend_from_slice(&pieces[index + 1..]);
        Some((head, tail))
    }

    /// Lays out (once) the atomic boxes among `pieces` and returns their total outer width.
    fn atomic_width(&mut self, pieces: &[Piece]) -> f32 {
        let mut total = 0.0;
        for piece in pieces {
            let Piece::Item(i) = piece else { continue };
            let ItemKind::Atomic(path) = &self.content.items[*i as usize].kind else {
                continue;
            };
            if self.atomics[*i as usize].is_none() {
                let node = box_at(self.root, path);
                let laid = self.ctx.layout_box(
                    node,
                    Constraint {
                        cb_width: self.width,
                        cb_height: self.cb_height,
                        width: WidthMode::FitContent,
                        height: None,
                    },
                );
                let m = laid.edges.margin;
                // Inline blocks align on their last line; everything else on the bottom margin edge.
                let baseline = match node.kind {
                    BoxKind::Block if node.style.overflow == Overflow::Visible => laid
                        .frag
                        .last_baseline()
                        .map(|bl| m[TOP] + bl)
                        .unwrap_or(m[TOP] + laid.frag.h + m[BOTTOM]),
                    _ => m[TOP] + laid.frag.h + m[BOTTOM],
                };
                self.atomics[*i as usize] = Some(AtomicLaid {
                    frag: laid.frag,
                    margin: m,
                    baseline,
                });
            }
            let a = self.atomics[*i as usize].as_ref().expect("laid out above");
            total += a.margin[LEFT] + a.frag.w + a.margin[RIGHT];
        }
        total
    }

    fn pieces_width(&mut self, pieces: &[Piece]) -> f32 {
        let mut total = self.atomic_width(pieces);
        for piece in pieces {
            match piece {
                Piece::Glyphs { item, start, end } => {
                    total += self.glyphs(*item)[*start as usize..*end as usize]
                        .iter()
                        .map(|g| g.advance)
                        .sum::<f32>();
                }
                Piece::Item(i) => match self.item(*i).kind {
                    ItemKind::Start { margin, inset } | ItemKind::End { margin, inset } => {
                        total += margin + inset
                    }
                    _ => {}
                },
                Piece::Hyphen { item } => total += hyphen_advance(&self.item(*item).kind),
            }
        }
        total
    }

    /// Splits pieces so the head fits in `available`, always keeping one cluster.
    fn split_pieces(&mut self, pieces: &[Piece], available: f32) -> (Vec<Piece>, Vec<Piece>) {
        let mut head = Vec::new();
        let mut tail = Vec::new();
        let mut x = 0.0f32;
        let mut taken = 0usize;
        let mut full = false;
        for piece in pieces {
            if full {
                tail.push(*piece);
                continue;
            }
            match piece {
                Piece::Glyphs { item, start, end } => {
                    let glyphs = self.glyphs(*item);
                    let mut cut = *start;
                    while cut < *end {
                        // Keep clusters whole.
                        let cluster = glyphs[cut as usize].cluster;
                        let mut next = cut + 1;
                        let mut advance = glyphs[cut as usize].advance;
                        while next < *end && glyphs[next as usize].cluster == cluster {
                            advance += glyphs[next as usize].advance;
                            next += 1;
                        }
                        if taken > 0 && x + advance > available + EPSILON {
                            break;
                        }
                        x += advance;
                        taken += 1;
                        cut = next;
                    }
                    if cut > *start {
                        head.push(Piece::Glyphs {
                            item: *item,
                            start: *start,
                            end: cut,
                        });
                    }
                    if cut < *end {
                        tail.push(Piece::Glyphs {
                            item: *item,
                            start: cut,
                            end: *end,
                        });
                        full = true;
                    }
                }
                Piece::Item(i) => {
                    if let ItemKind::Start { margin, inset } | ItemKind::End { margin, inset } =
                        self.item(*i).kind
                    {
                        x += margin + inset;
                    }
                    head.push(*piece);
                }
                Piece::Hyphen { .. } => head.push(*piece),
            }
        }
        (head, tail)
    }

    /// Horizontal space taken by floats on each side at the given vertical band.
    fn float_insets(&self, y: f32, height: f32) -> (f32, f32) {
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for float in &self.floats {
            if float.top < y + height.max(EPSILON) && float.bottom > y + EPSILON {
                if float.left {
                    left += float.width;
                } else {
                    right += float.width;
                }
            }
        }
        (left, right)
    }

    fn place_float(&mut self, item: u32, y: f32) {
        let ItemKind::Float(path) = &self.content.items[item as usize].kind else {
            return;
        };
        let node = box_at(self.root, path);
        let laid = self.ctx.layout_box(
            node,
            Constraint {
                cb_width: self.width,
                cb_height: self.cb_height,
                width: WidthMode::FitContent,
                height: None,
            },
        );
        let m = laid.edges.margin;
        let outer_w = m[LEFT] + laid.frag.w + m[RIGHT];
        let (inset_left, inset_right) = self.float_insets(y, laid.frag.h);
        let left = node.style.float == Float::Left;
        let mut frag = laid.frag;
        frag.x = if left {
            inset_left + m[LEFT]
        } else {
            self.width - inset_right - outer_w + m[LEFT]
        };
        frag.y = y + m[TOP];
        frag.brk.out_of_flow = true;
        frag.brk.monolithic = true;
        self.floats.push(FloatRect {
            left,
            top: y,
            bottom: y + m[TOP] + frag.h + m[BOTTOM],
            width: outer_w,
        });
        self.float_frags.push(frag);
    }

    /// Builds one line box from its pieces.
    fn build_line(
        &mut self,
        mut pieces: Vec<Piece>,
        x_start: f32,
        available: f32,
        justify: bool,
        align: TextAlign,
    ) -> Fragment<'a> {
        let content = self.content;

        // 1. Drop the collapsible spaces hanging at the end of the line.
        let mut index = pieces.len();
        'trim: while index > 0 {
            index -= 1;
            match pieces[index] {
                Piece::Glyphs { item, start, end } => {
                    let glyphs = self.glyphs(item);
                    let mut new_end = end;
                    while new_end > start && glyphs[new_end as usize - 1].hangs {
                        new_end -= 1;
                    }
                    if new_end == start {
                        pieces.remove(index);
                        continue;
                    }
                    pieces[index] = Piece::Glyphs {
                        item,
                        start,
                        end: new_end,
                    };
                    break 'trim;
                }
                Piece::Item(i) => match self.item(i).kind {
                    ItemKind::End { .. } | ItemKind::Abs(_) | ItemKind::Float(_) => {}
                    _ => break 'trim,
                },
                Piece::Hyphen { .. } => break 'trim,
            }
        }

        // Words of one text item that follow each other form a single run:
        // one fragment and one text operator instead of one per word.
        let mut merged: Vec<Piece> = Vec::with_capacity(pieces.len());
        for piece in pieces {
            match (merged.last_mut(), piece) {
                (
                    Some(Piece::Glyphs {
                        item: last_item,
                        end: last_end,
                        ..
                    }),
                    Piece::Glyphs { item, start, end },
                ) if *last_item == item && *last_end == start => *last_end = end,
                _ => merged.push(piece),
            }
        }
        let pieces = merged;

        // 2. Natural width and justification opportunities.
        let natural = self.pieces_width(&pieces);
        let mut spaces = 0usize;
        for piece in &pieces {
            if let Piece::Glyphs { item, start, end } = piece {
                spaces += self.glyphs(*item)[*start as usize..*end as usize]
                    .iter()
                    .filter(|g| g.space)
                    .count();
            }
        }
        let free = available - natural;
        let extra_per_space = if justify && spaces > 0 && free > 0.0 {
            free / spaces as f32
        } else {
            0.0
        };
        let rtl = content.rtl();
        let offset = if extra_per_space > 0.0 {
            0.0
        } else if free <= 0.0 {
            // An overflowing line sticks out at its end: on the left when
            // lines run right to left.
            if rtl { free } else { 0.0 }
        } else {
            match align {
                TextAlign::Left => 0.0,
                TextAlign::Right => free,
                TextAlign::Center => free / 2.0,
                // A line that cannot be justified is aligned to the start.
                TextAlign::Start | TextAlign::Justify => {
                    if rtl {
                        free
                    } else {
                        0.0
                    }
                }
                TextAlign::End => {
                    if rtl {
                        0.0
                    } else {
                        free
                    }
                }
            }
        };

        // 3. Horizontal placement. Vertical positions are stored relative to
        //    the baseline and fixed up once the line metrics are known.
        let strut = &content.strut;
        let mut line_ascent =
            strut.ascent + (strut.line_height - strut.ascent - strut.descent) / 2.0;
        let mut line_descent = strut.line_height - line_ascent;
        let x_origin = x_start + offset;
        let placed = if content.bidi.is_some() {
            self.place_reordered(&pieces, x_origin, extra_per_space, line_ascent)
        } else {
            self.place_in_order(&pieces, x_origin, extra_per_space, line_ascent)
        };

        // 4. Line metrics and vertical placement.
        for p in &placed {
            if !matches!(p.align, VAlign::Top | VAlign::Bottom) {
                line_ascent = line_ascent.max(p.ascent);
                line_descent = line_descent.max(p.descent);
            }
        }
        // Boxes aligned to the line's top or bottom only stretch it if they are taller.
        for p in &placed {
            if matches!(p.frag.kind, FragKind::Placeholder(_)) {
                continue;
            }
            let outer = p.frag.h;
            match p.align {
                VAlign::Top if outer > line_ascent + line_descent => {
                    line_descent = outer - line_ascent
                }
                VAlign::Bottom if outer > line_ascent + line_descent => {
                    line_ascent = outer - line_descent
                }
                _ => {}
            }
        }
        let line_height = line_ascent + line_descent;
        let mut line = Fragment::new(
            FragKind::Line {
                baseline: line_ascent,
            },
            self.root.style.clone(),
            self.width,
            line_height,
        );
        line.brk.monolithic = true;
        line.children = placed
            .into_iter()
            .map(|p| {
                let mut frag = p.frag;
                frag.y = match p.align {
                    VAlign::Top => 0.0,
                    VAlign::Bottom => line_height - frag.h,
                    _ => line_ascent + p.top,
                };
                frag
            })
            .collect();
        line
    }

    /// The fragment of a run of glyphs of one text item, at the origin, with
    /// the hyphen of a word broken after it when `hyphen` is set.
    fn text_leaf(
        &self,
        item: u32,
        start: u32,
        end: u32,
        hyphen: bool,
        extra_per_space: f32,
    ) -> Option<TextLeaf<'a>> {
        let content = self.content;
        let it = &content.items[item as usize];
        let ItemKind::Text {
            font,
            glyphs,
            hyphen: mark,
        } = &it.kind
        else {
            return None;
        };
        let slice = &glyphs[start as usize..end as usize];
        let first = slice.first()?;
        let text_start = first.cluster;
        let text_end = slice
            .iter()
            .map(|g| g.cluster_end)
            .max()
            .unwrap_or(text_start);
        let mut run_glyphs = Vec::with_capacity(slice.len());
        let mut run_width = 0.0f32;
        for g in slice {
            let advance = g.advance + if g.space { extra_per_space } else { 0.0 };
            run_glyphs.push(Glyph {
                id: g.id,
                advance,
                x_offset: g.x_offset,
                y_offset: g.y_offset,
                text_start: g.cluster - text_start,
                text_end: g.cluster_end.max(g.cluster) - text_start,
            });
            run_width += advance;
        }
        let mut text = content.text[text_start as usize..text_end as usize].to_string();
        if hyphen && let Some(mark) = mark {
            // The hyphen is part of the run: it is selectable, and it maps to
            // the character drawn rather than to a soft hyphen.
            let base = text.len() as u32;
            for g in &mark.glyphs {
                run_glyphs.push(Glyph {
                    text_start: base + g.text_start,
                    text_end: base + g.text_end,
                    ..*g
                });
            }
            run_width += mark.advance;
            text.push_str(&mark.text);
        }
        if it.level % 2 == 1 {
            // Glyphs are kept in logical order; a right-to-left run is
            // painted from its last character (and its hyphen) leftmost.
            run_glyphs.reverse();
        }
        let style = &it.style;
        let ascent = font.ascent * style.font_size;
        let descent = font.descent * style.font_size;
        let line_height = used_line_height(style, font);
        let mut frag = Fragment::new(
            FragKind::Text(Box::new(TextRun {
                font: font.clone(),
                size: style.font_size,
                color: style.color,
                glyphs: run_glyphs,
                text,
                baseline: ascent,
                underline: style.underline,
                line_through: style.line_through,
            })),
            style.clone(),
            run_width,
            ascent + descent,
        );
        // Tagged PDF files the run under the DOM node it renders.
        frag.node = it.node;
        frag.brk.monolithic = true;
        Some(TextLeaf {
            frag,
            ascent,
            descent,
            half_leading: (line_height - ascent - descent) / 2.0,
        })
    }

    /// The laid out atomic box of item `i`, aligned on the baseline shifted
    /// by `shift`. Returns it with its left margin and its outer width; the
    /// caller sets its horizontal position.
    fn atomic_leaf(&mut self, i: u32, shift: f32) -> Option<(Placed<'a>, f32, f32)> {
        let content = self.content;
        let strut = &content.strut;
        let it = &content.items[i as usize];
        let atomic = self.atomics[i as usize].take()?;
        let m = atomic.margin;
        let outer_h = m[TOP] + atomic.frag.h + m[BOTTOM];
        let align = it.style.vertical_align;
        let (ascent, descent) = match align {
            VAlign::Middle => {
                let center = strut.x_height / 2.0;
                (outer_h / 2.0 + center, outer_h / 2.0 - center)
            }
            VAlign::Top | VAlign::Bottom => (0.0, 0.0),
            VAlign::TextTop => (strut.ascent, outer_h - strut.ascent),
            VAlign::TextBottom => (outer_h - strut.descent, strut.descent),
            VAlign::Sub => (
                atomic.baseline - it.style.font_size * 0.2,
                outer_h - atomic.baseline + it.style.font_size * 0.2,
            ),
            VAlign::Super => (
                atomic.baseline + it.style.font_size * 0.4,
                outer_h - atomic.baseline - it.style.font_size * 0.4,
            ),
            VAlign::Length(l) => (atomic.baseline + l, outer_h - atomic.baseline - l),
            VAlign::Baseline => (atomic.baseline - shift, outer_h - atomic.baseline + shift),
        };
        let mut frag = atomic.frag;
        frag.brk.monolithic = true;
        let outer_w = m[LEFT] + frag.w + m[RIGHT];
        Some((
            Placed {
                // `top` positions the border box: skip the top margin.
                top: -ascent + m[TOP],
                frag,
                ascent,
                descent,
                align,
            },
            m[LEFT],
            outer_w,
        ))
    }

    /// The static position of an absolutely positioned box.
    fn placeholder(&self, path: &[u16], x: f32, line_ascent: f32) -> Placed<'a> {
        let node = box_at(self.root, path);
        let mut frag = Fragment::new(FragKind::Placeholder(node), node.style.clone(), 0.0, 0.0);
        frag.x = x;
        frag.brk.out_of_flow = true;
        Placed {
            frag,
            ascent: 0.0,
            descent: 0.0,
            top: -line_ascent,
            align: VAlign::Top,
        }
    }

    /// Places the pieces of a line from left to right in logical order: the
    /// whole story for a paragraph without right-to-left text.
    fn place_in_order(
        &mut self,
        pieces: &[Piece],
        x_origin: f32,
        extra_per_space: f32,
        line_ascent: f32,
    ) -> Vec<Placed<'a>> {
        let content = self.content;
        let ctx = self.ctx;
        let mut placed: Vec<Placed<'a>> = Vec::new();
        let mut x = x_origin;
        let mut stack: Vec<OpenBox> = Vec::new();
        for (item, shift) in std::mem::take(&mut self.open) {
            stack.push(OpenBox {
                item,
                x0: x,
                starts_here: false,
                insert_at: 0,
                shift,
            });
        }

        for (index, piece) in pieces.iter().enumerate() {
            match *piece {
                Piece::Glyphs { item, start, end } => {
                    let hyphen = matches!(
                        pieces.get(index + 1),
                        Some(Piece::Hyphen { item: of }) if *of == item
                    );
                    let Some(leaf) = self.text_leaf(item, start, end, hyphen, extra_per_space)
                    else {
                        continue;
                    };
                    let shift = stack.last().map_or(0.0, |o| o.shift);
                    let mut frag = leaf.frag;
                    // `opacity` on an inline box cannot be painted as a
                    // group (its text and its decoration are separate
                    // fragments of the line): it is folded into the color
                    // of the text the box contains.
                    if let FragKind::Text(run) = &mut frag.kind {
                        for open in &stack {
                            run.color.a *= content.items[open.item as usize].style.opacity;
                        }
                    }
                    frag.x = x;
                    x += frag.w;
                    placed.push(Placed {
                        frag,
                        ascent: leaf.ascent + leaf.half_leading - shift,
                        descent: leaf.descent + leaf.half_leading + shift,
                        top: shift - leaf.ascent,
                        align: VAlign::Baseline,
                    });
                }
                // Drawn with the glyphs it follows.
                Piece::Hyphen { .. } => {}
                Piece::Item(i) => {
                    let it = &content.items[i as usize];
                    match &it.kind {
                        ItemKind::Start { margin, inset } => {
                            let parent_shift = stack.last().map_or(0.0, |o| o.shift);
                            let shift = parent_shift + baseline_shift(&it.style);
                            x += margin;
                            stack.push(OpenBox {
                                item: i,
                                x0: x,
                                starts_here: true,
                                insert_at: placed.len(),
                                shift,
                            });
                            x += inset;
                        }
                        ItemKind::End { margin, inset } => {
                            x += inset;
                            if let Some(open) = stack.pop() {
                                close_box(ctx, content, open, x, true, &mut placed);
                            }
                            x += margin;
                        }
                        ItemKind::Atomic(_) => {
                            let shift = stack.last().map_or(0.0, |o| o.shift);
                            let Some((mut atomic, margin_left, outer_w)) =
                                self.atomic_leaf(i, shift)
                            else {
                                continue;
                            };
                            atomic.frag.x = x + margin_left;
                            x += outer_w;
                            placed.push(atomic);
                        }
                        ItemKind::Abs(path) => placed.push(self.placeholder(path, x, line_ascent)),
                        ItemKind::Float(_) | ItemKind::Text { .. } => {}
                    }
                }
            }
        }
        // Boxes still open continue on the next line.
        let mut still_open = Vec::with_capacity(stack.len());
        for open in &stack {
            still_open.push((open.item, open.shift));
        }
        while let Some(open) = stack.pop() {
            close_box(ctx, content, open, x, false, &mut placed);
        }
        self.open = still_open;
        placed
    }

    /// Places the pieces of a line of bidirectional text: in visual order
    /// (UAX #9 rule L2), inline boxes being cut into as many fragments as
    /// the reordering scatters their content into.
    fn place_reordered(
        &mut self,
        pieces: &[Piece],
        x_origin: f32,
        extra_per_space: f32,
        line_ascent: f32,
    ) -> Vec<Placed<'a>> {
        let content = self.content;
        let ctx = self.ctx;
        let base = content.bidi.as_ref().map_or(0, |bidi| bidi.base);

        // 1. Logical walk: the leaves (runs, atomic boxes) with the inline
        //    boxes each one sits in.
        let mut boxes: Vec<LineBox> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        for (item, shift) in std::mem::take(&mut self.open) {
            stack.push(boxes.len());
            boxes.push(LineBox::new(item, shift, false));
        }
        let mut leaves: Vec<Leaf> = Vec::new();
        let leaf = |kind: LeafKind, level: u8, stack: &[usize], boxes: &mut [LineBox]| {
            for index in stack {
                boxes[*index].filled = true;
            }
            Leaf {
                kind,
                level,
                shift: stack.last().map_or(0.0, |index| boxes[*index].shift),
                boxes: stack.to_vec(),
                left: Vec::new(),
                right: Vec::new(),
                x0: 0.0,
                x1: 0.0,
            }
        };
        for (index, piece) in pieces.iter().enumerate() {
            match *piece {
                Piece::Glyphs { item, start, end } => {
                    let hyphen = matches!(
                        pieces.get(index + 1),
                        Some(Piece::Hyphen { item: of }) if *of == item
                    );
                    let kind = LeafKind::Text {
                        item,
                        start,
                        end,
                        hyphen,
                    };
                    let level = content.items[item as usize].level;
                    leaves.push(leaf(kind, level, &stack, &mut boxes));
                }
                Piece::Hyphen { .. } => {}
                Piece::Item(i) => {
                    let it = &content.items[i as usize];
                    match &it.kind {
                        ItemKind::Start { .. } => {
                            let parent_shift = stack.last().map_or(0.0, |b| boxes[*b].shift);
                            let shift = parent_shift + baseline_shift(&it.style);
                            stack.push(boxes.len());
                            boxes.push(LineBox::new(i, shift, true));
                        }
                        ItemKind::End { .. } => {
                            if let Some(&top) = stack.last() {
                                if !boxes[top].filled {
                                    // An empty box still shows its edges.
                                    leaves.push(leaf(LeafKind::Empty, base, &stack, &mut boxes));
                                }
                                boxes[top].ends = true;
                                stack.pop();
                            }
                        }
                        ItemKind::Atomic(_) => {
                            leaves.push(leaf(LeafKind::Atomic(i), it.level, &stack, &mut boxes))
                        }
                        ItemKind::Abs(_) => {
                            leaves.push(leaf(LeafKind::Abs(i), base, &stack, &mut boxes))
                        }
                        ItemKind::Float(_) | ItemKind::Text { .. } => {}
                    }
                }
            }
        }
        // A box that starts just before a forced break shows its edge here.
        if stack.iter().any(|b| boxes[*b].starts && !boxes[*b].filled) {
            leaves.push(leaf(LeafKind::Empty, base, &stack, &mut boxes));
        }
        // Boxes still open continue on the next line.
        self.open = stack
            .iter()
            .map(|b| (boxes[*b].item, boxes[*b].shift))
            .collect();

        // 2. Visual order of the leaves, and their rank in it.
        let levels: Vec<u8> = leaves.iter().map(|leaf| leaf.level).collect();
        let order = visual_order(&levels);
        let mut rank = vec![0usize; leaves.len()];
        for (position, leaf) in order.iter().enumerate() {
            rank[*leaf] = position;
        }

        // 3. Box edges. A left-to-right box has its left edge on its
        //    leftmost fragment of the line it starts on and its right edge on
        //    the rightmost fragment of the line it ends on; a right-to-left
        //    box is the mirror image (CSS 2 §8.6).
        for (index, line_box) in boxes.iter().enumerate() {
            let mut leftmost: Option<usize> = None;
            let mut rightmost: Option<usize> = None;
            for (at, leaf) in leaves.iter().enumerate() {
                if leaf.boxes.contains(&index) {
                    if leftmost.is_none_or(|other| rank[at] < rank[other]) {
                        leftmost = Some(at);
                    }
                    if rightmost.is_none_or(|other| rank[at] > rank[other]) {
                        rightmost = Some(at);
                    }
                }
            }
            let (Some(leftmost), Some(rightmost)) = (leftmost, rightmost) else {
                continue;
            };
            let rtl = content.items[line_box.item as usize].style.direction == Direction::Rtl;
            // Boxes are numbered outermost first, which is the order their
            // edges take from the outside in.
            if (line_box.starts && !rtl) || (line_box.ends && rtl) {
                leaves[leftmost].left.push(index);
            }
            if (line_box.ends && !rtl) || (line_box.starts && rtl) {
                leaves[rightmost].right.push(index);
            }
        }

        // 4. Placement from left to right.
        let edge = |index: usize, side: usize| -> (f32, f32) {
            let style = &content.items[boxes[index].item as usize].style;
            let e = super::Edges::of(style, 0.0);
            (e.margin[side], e.border[side] + e.padding[side])
        };
        let mut left_edge: Vec<Option<(usize, f32)>> = vec![None; boxes.len()];
        let mut right_edge: Vec<Option<(usize, f32)>> = vec![None; boxes.len()];
        let mut placed: Vec<(usize, Placed<'a>)> = Vec::with_capacity(leaves.len());
        let mut x = x_origin;
        for (position, at) in order.iter().enumerate() {
            let leaf = &mut leaves[*at];
            leaf.x0 = x;
            for index in &leaf.left {
                let (margin, inset) = edge(*index, LEFT);
                x += margin;
                left_edge[*index] = Some((position, x));
                x += inset;
            }
            let shift = leaf.shift;
            match leaf.kind {
                LeafKind::Text {
                    item,
                    start,
                    end,
                    hyphen,
                } => {
                    if let Some(text) = self.text_leaf(item, start, end, hyphen, extra_per_space) {
                        let mut frag = text.frag;
                        // Inline `opacity` is folded into the text color,
                        // as in `place_in_order`.
                        if let FragKind::Text(run) = &mut frag.kind {
                            for index in &leaf.boxes {
                                run.color.a *=
                                    content.items[boxes[*index].item as usize].style.opacity;
                            }
                        }
                        frag.x = x;
                        x += frag.w;
                        let leaf = Placed {
                            frag,
                            ascent: text.ascent + text.half_leading - shift,
                            descent: text.descent + text.half_leading + shift,
                            top: shift - text.ascent,
                            align: VAlign::Baseline,
                        };
                        placed.push((*at, leaf));
                    }
                }
                LeafKind::Atomic(i) => {
                    if let Some((mut atomic, margin_left, outer_w)) = self.atomic_leaf(i, shift) {
                        atomic.frag.x = x + margin_left;
                        x += outer_w;
                        placed.push((*at, atomic));
                    }
                }
                LeafKind::Abs(i) => {
                    if let ItemKind::Abs(path) = &content.items[i as usize].kind {
                        placed.push((*at, self.placeholder(path, x, line_ascent)));
                    }
                }
                LeafKind::Empty => {}
            }
            for index in leaf.right.iter().rev() {
                let (margin, inset) = edge(*index, RIGHT);
                x += inset;
                right_edge[*index] = Some((position, x));
                x += margin;
            }
            leaf.x1 = x;
        }

        // 5. Box fragments: one per stretch of visually adjacent leaves of
        //    the box, painted beneath the content.
        let mut out: Vec<Placed<'a>> = Vec::new();
        for (index, line_box) in boxes.iter().enumerate() {
            let mut position = 0usize;
            while position < order.len() {
                if !leaves[order[position]].boxes.contains(&index) {
                    position += 1;
                    continue;
                }
                let first = position;
                while position + 1 < order.len()
                    && leaves[order[position + 1]].boxes.contains(&index)
                {
                    position += 1;
                }
                let last = position;
                position += 1;
                let (has_left, x0) = match left_edge[index] {
                    Some((at, edge)) if at == first => (true, edge),
                    _ => (false, leaves[order[first]].x0),
                };
                let (has_right, x1) = match right_edge[index] {
                    Some((at, edge)) if at == last => (true, edge),
                    _ => (false, leaves[order[last]].x1),
                };
                let bounds = (x0, x1);
                let edges = (has_left, has_right);
                out.extend(box_fragment(
                    ctx,
                    content,
                    line_box.item,
                    line_box.shift,
                    bounds,
                    edges,
                ));
            }
        }
        // Content goes out in logical order: where things are painted does
        // not depend on it, and text extracted from the page reads in order.
        placed.sort_by_key(|(logical, _)| *logical);
        out.extend(placed.into_iter().map(|(_, leaf)| leaf));
        out
    }
}

/// How far an inline box moves its baseline down from its parent's.
fn baseline_shift(style: &Style) -> f32 {
    match style.vertical_align {
        VAlign::Sub => style.font_size * 0.2,
        VAlign::Super => -style.font_size * 0.4,
        VAlign::Length(l) => -l,
        _ => 0.0,
    }
}

/// The order in which to paint items of the given embedding levels from
/// left to right: UAX #9 rule L2, reversing every run of levels at or above
/// each level from the highest down to the lowest odd one.
fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    let Some(lowest_odd) = levels.iter().copied().filter(|l| l % 2 == 1).min() else {
        return order;
    };
    for level in (lowest_odd..=highest).rev() {
        let mut at = 0usize;
        while at < order.len() {
            if levels[order[at]] < level {
                at += 1;
                continue;
            }
            let from = at;
            while at < order.len() && levels[order[at]] >= level {
                at += 1;
            }
            order[from..at].reverse();
        }
    }
    order
}

/// An inline box on the line being built.
struct LineBox {
    item: u32,
    /// Baseline shift, positive downward, including ancestors'.
    shift: f32,
    /// The box starts, ends on this line.
    starts: bool,
    ends: bool,
    /// Something of the box is on this line.
    filled: bool,
}

impl LineBox {
    fn new(item: u32, shift: f32, starts: bool) -> LineBox {
        LineBox {
            item,
            shift,
            starts,
            ends: false,
            filled: false,
        }
    }
}

enum LeafKind {
    Text {
        item: u32,
        start: u32,
        end: u32,
        hyphen: bool,
    },
    Atomic(u32),
    Abs(u32),
    /// Stands for the content of an empty inline box.
    Empty,
}

/// Something that takes a place of its own in the visual order of a line.
struct Leaf {
    kind: LeafKind,
    level: u8,
    shift: f32,
    /// The inline boxes around the leaf, outermost first.
    boxes: Vec<usize>,
    /// The boxes whose left and right edges sit next to the leaf, outermost
    /// first.
    left: Vec<usize>,
    right: Vec<usize>,
    /// Extent of the leaf with those edges.
    x0: f32,
    x1: f32,
}

/// A run of glyphs ready to be placed on a line.
struct TextLeaf<'a> {
    frag: Fragment<'a>,
    ascent: f32,
    descent: f32,
    half_leading: f32,
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;

    use super::*;
    use crate::boxes::TextPart;
    use crate::layout::PageValues;
    use crate::text::font::{FontSet, FontStore};

    /// Lays out `text` as the content of a block of the given style, in
    /// 10pt DejaVu Sans, and hands the fragments of the first line to `check`.
    fn first_line(text: &str, style: Style, check: impl FnOnce(&[Fragment<'_>])) {
        let store = FontStore::default();
        let mut fonts = FontSet::new(&store);
        let font = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/DejaVuSans.ttf");
        fonts.declare("Test", None, None, &font).unwrap();
        let style = Rc::new(Style {
            font_family: Rc::new(vec!["Test".to_string()]),
            font_size: 10.0,
            ..style
        });
        let parts = vec![TextPart::Lit(text.to_string())];
        let child = BoxNode::new(style.clone(), BoxKind::Text(parts), Vec::new(), None);
        let block = BoxNode::new(style, BoxKind::Block, vec![child], None);
        let ctx = Ctx {
            fonts: &fonts,
            generation: 1,
            values: PageValues::default(),
            error: RefCell::new(None),
            page_flow: Default::default(),
        };
        let out = layout(&ctx, &block, 500.0, None);
        assert!(ctx.error.borrow().is_none());
        check(&out.lines[0].children);
    }

    fn run<'f>(frag: &'f Fragment<'_>) -> &'f TextRun {
        match &frag.kind {
            FragKind::Text(run) => run,
            _ => panic!("not a text run"),
        }
    }

    /// Where each glyph of a run starts in the run's text, left to right.
    fn text_starts(frag: &Fragment<'_>) -> Vec<u32> {
        run(frag).glyphs.iter().map(|g| g.text_start).collect()
    }

    #[test]
    fn plain_text_needs_no_bidi_resolution() {
        assert!(!triggers_bidi("Résumé — 12 € “quoted”\u{202f}!"));
        assert!(triggers_bidi("abc \u{5d0}"));
        assert!(triggers_bidi("abc \u{627}"));
        assert!(triggers_bidi("abc \u{202e}def"));
        first_line("left to right", Style::default(), |line| {
            assert_eq!(line.len(), 1);
            assert_eq!(text_starts(&line[0])[..3], [0, 1, 2]);
        });
    }

    #[test]
    fn right_to_left_runs_are_mirrored_in_place() {
        // Logical: "ab ", three Hebrew letters, " cd". The Hebrew run keeps
        // its place between the two Latin runs and reads leftwards.
        first_line("ab \u{5d0}\u{5d1}\u{5d2} cd", Style::default(), |line| {
            let texts: Vec<&str> = line.iter().map(|f| run(f).text.as_str()).collect();
            assert_eq!(texts, ["ab ", "\u{5d0}\u{5d1}\u{5d2}", " cd"]);
            assert!(line[0].x < line[1].x && line[1].x < line[2].x);
            assert_eq!(text_starts(&line[1]), [4, 2, 0]);
            assert_eq!(text_starts(&line[0]), [0, 1, 2]);
        });
    }

    #[test]
    fn a_right_to_left_paragraph_orders_its_runs_from_the_right() {
        let style = Style {
            direction: Direction::Rtl,
            ..Style::default()
        };
        // Logical: Hebrew, " ab ", Hebrew. The fragments come out in logical
        // order but are placed from the right edge of the 500pt line.
        first_line("\u{5d0}\u{5d1} ab \u{5d2}\u{5d3}", style, |line| {
            let texts: Vec<&str> = line.iter().map(|f| run(f).text.as_str()).collect();
            assert_eq!(texts, ["\u{5d0}\u{5d1} ", "ab", " \u{5d2}\u{5d3}"]);
            assert!(line[0].x > line[1].x && line[1].x > line[2].x);
            assert!((line[0].x + line[0].w - 500.0).abs() < 0.01);
            // The space after the first word sits on its left.
            assert_eq!(text_starts(&line[0]), [4, 2, 0]);
        });
    }

    #[test]
    fn an_override_reverses_even_latin_text() {
        let style = Style {
            direction: Direction::Rtl,
            unicode_bidi: UnicodeBidi::BidiOverride,
            ..Style::default()
        };
        first_line("abc", style, |line| {
            assert_eq!(run(&line[0]).text, "abc");
            assert_eq!(text_starts(&line[0]), [2, 1, 0]);
        });
    }

    #[test]
    fn visual_order_follows_rule_l2() {
        assert_eq!(visual_order(&[0, 0, 0]), [0, 1, 2]);
        assert_eq!(visual_order(&[0, 1, 1, 0]), [0, 2, 1, 3]);
        // A number (level 2) inside right-to-left text keeps its direction.
        assert_eq!(visual_order(&[1, 2, 2, 1]), [3, 1, 2, 0]);
        assert_eq!(visual_order(&[1, 1, 0]), [1, 0, 2]);
        assert_eq!(visual_order(&[]), Vec::<usize>::new());
    }

    #[test]
    fn language_tags_select_hyphenation_patterns() {
        assert_eq!(hyphenation_lang("fr"), Some(hypher::Lang::French));
        assert_eq!(hyphenation_lang("fr-CA"), Some(hypher::Lang::French));
        assert_eq!(hyphenation_lang("EN_us"), Some(hypher::Lang::English));
        assert_eq!(hyphenation_lang("deu"), Some(hypher::Lang::German));
        assert_eq!(hyphenation_lang("tlh"), None);
        assert_eq!(hyphenation_lang(""), None);
        assert_eq!(hyphenation_lang("français"), None);
    }

    #[test]
    fn hyphenation_points_respect_the_limits() {
        let points = |text: &str, limits: [u8; 3]| {
            let mut out = Vec::new();
            hyphenate_stretch(text, 0, text.len(), hypher::Lang::English, limits, &mut out);
            out
        };
        // ex-ten-sive, with the two characters English requires before and
        // the three it requires after a break.
        assert_eq!(points("extensive", [0; 3]), [2, 5]);
        assert_eq!(points("extensive", [0, 3, 0]), [5]);
        assert_eq!(points("extensive", [10, 0, 0]), Vec::<u32>::new());
        assert_eq!(points("EXTENSIVE", [0; 3]), Vec::<u32>::new());
        assert_eq!(points("extensive2", [0; 3]), Vec::<u32>::new());
        // Offsets are relative to the whole text, word by word.
        assert_eq!(points("an extensive", [0; 3]), [5, 8]);
    }
}
