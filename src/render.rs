//! The render pipeline: HTML in, PDF out.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use krilla::SerializeSettings;
use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::configure::PdfVersion;
use krilla::destination::{Destination, XyzDestination};
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::metadata::Metadata;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule};

use crate::boxes::{self, BoxKind, BoxNode, BoxTree};
use crate::conformance::{self, DateTime, PdfVariant};
use crate::css::cascade::{PageStyle, Stylist};
use crate::css::syntax::Tok;
use crate::diag;
use crate::dom::{Dom, NodeId};
use crate::effects;
use crate::error::{Error, Result};
use crate::layout::multicol::{self, PageFlow, RowKey, RowSpace};
use crate::layout::{Ctx, EPSILON, Edges, FragKind, Fragment, Margin, PageValues};
use crate::pages::{self, Assembler, Bookmark, Collected, MarginSpec, Mark, PageSlot, Placed};
use crate::paginate;
use crate::paint::{Painter, Slice};
use crate::resources::{ResourcePolicy, Resources};
use crate::style::*;
use crate::tagging::{self, Layer, TagTrace, Tagger};
use crate::text::font::{FontSet, FontStore};

/// Layout is repeated until page-number references and the page breaks of
/// multi-column containers stop moving, at most this many times. Each
/// container that breaks because it landed low on its page moves the ones
/// below it, which then need another pass: a newsletter of six articles
/// takes five.
const MAX_LAYOUT_PASSES: u32 = 6;

#[derive(Clone, Debug)]
pub struct Options {
    /// Directory that relative URLs resolve against.
    pub base_dir: Option<PathBuf>,
    pub policy: ResourcePolicy,
    /// Fail the render when a stylesheet, font or image cannot be loaded.
    /// When false, the problem is reported as a warning and the resource is skipped.
    pub strict_resources: bool,
    /// Record where text and identified elements landed, in [`Output::trace`].
    pub trace: bool,
    /// The PDF standards the output claims: a PDF/A level, PDF/UA-1, or
    /// both. The render fails with [`Error::Conformance`] rather than return
    /// a file that breaks the standard it claims.
    pub pdf_variant: PdfVariant,
    /// Write a tagged PDF (logical structure tree, artifacts) without
    /// claiming a standard. Implied by the variants that require tagging.
    pub tagged: bool,
    /// Creation date written to the metadata. The renderer never reads the
    /// clock, to keep its output reproducible: without this the date comes
    /// from `<meta name="dcterms.created">` (or `date`), else there is none.
    /// PDF/A requires one.
    pub creation_date: Option<DateTime>,
    /// Whether page content streams are deflated. See [`Compression`].
    pub compression: Compression,
    /// Fail with [`Error::TooManyPages`] when the document needs more pages
    /// than this. Pagination stops at the limit, before any page is painted,
    /// so a runaway document (a box millions of points tall) fails in
    /// milliseconds instead of running to the built-in cap of 100 000 pages.
    /// `None`, the default, keeps that cap.
    pub max_pages: Option<NonZeroU32>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            base_dir: None,
            policy: ResourcePolicy::default(),
            strict_resources: true,
            trace: false,
            pdf_variant: PdfVariant::PDF,
            tagged: false,
            creation_date: None,
            compression: Compression::Default,
            max_pages: None,
        }
    }
}

/// Compression of the page content streams (the drawing operators of each
/// page), a speed/size trade-off.
///
/// Deflating them is the largest single cost of the paint stage: on a
/// 14-page report, [`Compression::None`] cuts the warm render time by about
/// a third and makes the file about 2.3 times larger. Fonts, images and
/// colour profiles are compressed either way. The PDF backend does not
/// expose a compression level, so there is no intermediate setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    /// Deflate content streams: the smallest files.
    #[default]
    Default,
    /// Store content streams uncompressed: the fastest renders, for output
    /// that is compressed again downstream or short-lived.
    None,
}

impl std::str::FromStr for Compression {
    type Err = String;

    fn from_str(name: &str) -> std::result::Result<Compression, String> {
        match name {
            "default" => Ok(Compression::Default),
            "none" => Ok(Compression::None),
            _ => Err(format!(
                "unknown compression `{name}`: expected `default` or `none`"
            )),
        }
    }
}

/// A run of text as laid out. Coordinates are in points from the page's
/// top-left corner, before any `transform` of the elements around the text.
#[derive(Clone, Debug, PartialEq)]
pub struct TextTrace {
    pub text: String,
    pub x: f32,
    /// Position of the baseline.
    pub baseline: f32,
    pub width: f32,
    pub font_size: f32,
}

/// The border box of an element carrying an `id` attribute. An element split
/// across pages appears once per page it occupies.
///
/// This is layout geometry: a `transform` on the element or on an ancestor
/// moves what is painted, not this box. See [`EffectTrace::transform`].
#[derive(Clone, Debug, PartialEq)]
pub struct BoxTrace {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The paint-time effects of an element carrying an `id` attribute:
/// `transform`, `opacity`, `overflow` clipping and `box-shadow`. Elements
/// without any of them have no entry; one split across pages has an entry
/// per page.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectTrace {
    pub id: String,
    /// The element's `transform` as the matrix `[a, b, c, d, e, f]` of CSS
    /// `matrix()`, in page coordinates: a point `(x, y)` of the layout is
    /// painted at `(a·x + c·y + e, b·x + d·y + f)`. The transform origin is
    /// folded in; transforms of ancestors are not.
    pub transform: Option<[f32; 6]>,
    /// Opacity the element and its descendants are composited with, as a group.
    pub opacity: f32,
    /// The area descendants are clipped to.
    pub clip: Option<ClipTrace>,
    /// Shadows in the order of the `box-shadow` list.
    pub shadows: Vec<ShadowTrace>,
}

/// The padding box an element clips its content to, or the part of it on
/// this page when the element is split.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipTrace {
    /// Left and right bounds; `None` when the x axis is not clipped.
    pub x: Option<(f32, f32)>,
    /// Top and bottom bounds; `None` when the y axis is not clipped.
    pub y: Option<(f32, f32)>,
    /// Corner radii `(horizontal, vertical)` from the top-left, clockwise.
    pub radii: [(f32, f32); 4],
}

/// The shape a shadow is cast from, before blurring: the border box moved
/// by the offsets and grown by the spread distance, or the padding box
/// shrunk by it for an `inset` shadow. For an element split across pages it
/// is the shape of the whole element.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowTrace {
    pub inset: bool,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Corner radii `(horizontal, vertical)` from the top-left, clockwise.
    pub radii: [(f32, f32); 4],
    pub blur: f32,
}

/// What one page contains, for assertions that should not parse the PDF.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageTrace {
    pub width: f32,
    pub height: f32,
    /// Value of the CSS `page` counter on this page.
    pub number: i32,
    pub texts: Vec<TextTrace>,
    pub boxes: Vec<BoxTrace>,
    pub effects: Vec<EffectTrace>,
}

impl PageTrace {
    /// The page's text, runs joined by single spaces in paint order.
    pub fn text(&self) -> String {
        self.texts
            .iter()
            .map(|t| t.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The first text run containing `needle`.
    pub fn find(&self, needle: &str) -> Option<&TextTrace> {
        self.texts.iter().find(|t| t.text.contains(needle))
    }

    /// The box of the element with the given id.
    pub fn element(&self, id: &str) -> Option<&BoxTrace> {
        self.boxes.iter().find(|b| b.id == id)
    }

    /// The paint-time effects of the element with the given id.
    pub fn effect(&self, id: &str) -> Option<&EffectTrace> {
        self.effects.iter().find(|e| e.id == id)
    }
}

/// Wall-clock time spent in each stage of a render.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// HTML parsing, stylesheet parsing and font loading.
    pub parse: Duration,
    /// Cascade and box tree construction (includes image decoding).
    pub style: Duration,
    /// Layout and pagination, all passes.
    pub layout: Duration,
    /// Painting and PDF serialization.
    pub paint: Duration,
    pub total: Duration,
}

#[derive(Debug)]
pub struct Output {
    pub pdf: Vec<u8>,
    pub page_count: usize,
    /// Number of layout passes that were needed.
    pub layout_passes: u32,
    /// Everything that was ignored or approximated, deduplicated.
    pub warnings: Vec<String>,
    pub timings: Timings,
    /// Per-page layout report, when [`Options::trace`] is set.
    pub trace: Option<Vec<PageTrace>>,
    /// The structure tree of a tagged PDF in reading order (the children of
    /// the document root), when [`Options::trace`] is set.
    pub structure: Option<Vec<TagTrace>>,
}

/// A reusable renderer. Parsed fonts are cached across renders, so keep one
/// instance per worker rather than creating one per document.
#[derive(Default)]
pub struct Renderer {
    /// Shared with each render's resources, for the fonts of SVG text.
    fonts: Arc<FontStore>,
}

struct Section<'a> {
    boxes: &'a [BoxNode],
    page_name: Option<Rc<str>>,
}

struct PagePlan<'f, 'a> {
    section: usize,
    /// The page's window over its galley, with what it repeats and carries.
    flow: paginate::Page<'f, 'a>,
    style: Rc<PageStyle>,
    /// Value of the `page` counter.
    number: i32,
}

type PageStyleCache = RefCell<HashMap<(Option<Rc<str>>, bool, bool), Rc<PageStyle>>>;

fn page_style(
    stylist: &Stylist,
    cache: &PageStyleCache,
    name: &Option<Rc<str>>,
    index: usize,
) -> Rc<PageStyle> {
    let key = (name.clone(), index == 0, index.is_multiple_of(2));
    cache
        .borrow_mut()
        .entry(key)
        .or_insert_with(|| {
            Rc::new(stylist.page_style(name.as_deref(), index == 0, index.is_multiple_of(2)))
        })
        .clone()
}

impl Renderer {
    pub fn new() -> Renderer {
        Renderer::default()
    }

    /// Whether this renderer has scanned the installed fonts, which it does
    /// only when a document needs a font it does not declare. Diagnostic,
    /// for tests and for measuring cold starts.
    #[doc(hidden)]
    pub fn system_fonts_scanned(&self) -> bool {
        self.fonts.system_fonts_scanned()
    }

    /// Renders an HTML document to PDF.
    pub fn render(&self, html: &str, options: &Options) -> Result<Output> {
        diag::reset();
        crate::css::math::reset();
        let started = Instant::now();
        let mut timings = Timings::default();

        // ---- parse ----
        let dom = Dom::parse(html);
        let variant = options.pdf_variant;
        // Fail before any work if the standards cannot be combined.
        let configuration = variant.configuration()?;
        let tagging = options.tagged || variant.requires_tagging();
        let resources = Resources::new(
            options.base_dir.clone(),
            options.policy.clone(),
            options.strict_resources,
        )
        .with_image_interpolation(variant.archival.is_none());
        let mut stylist = Stylist::new();
        load_stylesheets(&dom, &resources, &mut stylist, options.strict_resources)?;
        let mut fonts = FontSet::new(&self.fonts);
        declare_fonts(&stylist, &resources, &mut fonts, options.strict_resources)?;
        // Images are decoded from here on: SVG text needs the declared fonts.
        let resources = resources.with_svg_fonts(fonts.svg_fonts(self.fonts.clone()));
        timings.parse = started.elapsed();

        // ---- style ----
        let stage = Instant::now();
        let tree = boxes::build(&dom, &stylist, &resources);
        resources.check()?;
        timings.style = stage.elapsed();

        let Some(tree) = tree else {
            if !variant.is_plain() {
                return Err(Error::Conformance {
                    variant: variant.to_string(),
                    violations: vec!["the document is empty".to_string()],
                });
            }
            return blank_document(&stylist, started, timings);
        };

        // ---- layout ----
        let stage = Instant::now();
        let (body, sections) = split_sections(&tree);
        let style_cache: PageStyleCache = RefCell::new(HashMap::new());
        let ids = element_ids(&dom);

        let mut targets: Option<HashMap<String, i32>> = None;
        let mut total_pages: Option<i32> = None;
        let mut passes = 0u32;
        let max_pages = options.max_pages.map(|max| max.get() as usize);
        // Room left on the page for multi-column containers taller than a
        // page, as the previous pass measured it.
        let mut column_space: Option<HashMap<RowKey, RowSpace>> = None;
        // Pages of different content widths (a `:first` cover without
        // margins, `:left`/`:right` or named pages of another size): each
        // top-level box is laid out at the width of the page it starts on,
        // as the previous pass paginated it. Documents whose pages all share
        // one width keep a single pass.
        let widths_vary = sections.iter().any(|section| {
            let nominal = page_style(&stylist, &style_cache, &section.page_name, 1).content_width();
            [0, 2].iter().any(|&index| {
                let page = page_style(&stylist, &style_cache, &section.page_name, index);
                (page.content_width() - nominal).abs() > EPSILON
            })
        });
        let mut page_widths: Vec<Option<Vec<f32>>> = vec![None; sections.len()];
        let mut widths_pending = false;
        let galleys = loop {
            passes += 1;
            let ctx = Ctx {
                fonts: &fonts,
                generation: passes,
                values: PageValues {
                    page: None,
                    pages: total_pages,
                    targets: targets.as_ref(),
                },
                error: RefCell::new(None),
                page_flow: PageFlow {
                    space: column_space.clone(),
                    ..PageFlow::default()
                },
            };
            let galleys: Vec<Fragment<'_>> = sections
                .iter()
                .zip(&page_widths)
                .map(|(section, widths)| {
                    let page = page_style(&stylist, &style_cache, &section.page_name, 1);
                    layout_section(
                        &ctx,
                        &tree.root,
                        body,
                        section.boxes,
                        &page,
                        widths.as_deref(),
                    )
                })
                .collect();
            if let Some(error) = ctx.error.borrow_mut().take() {
                return Err(error);
            }
            // Columns taller than a page need to know where pagination puts
            // them, and so do columns laid out whole that may land too low.
            let tall_columns = ctx.page_flow.tall.take();
            let whole_columns = ctx.page_flow.fitting.take();
            let dynamic = tree.has_dynamic_flow_text;
            let settled =
                !dynamic && tall_columns.is_empty() && whole_columns.is_empty() && !widths_vary;
            if settled || passes >= MAX_LAYOUT_PASSES {
                if dynamic {
                    diag::warn("page references did not stabilize; the last layout pass was kept");
                }
                if widths_pending {
                    diag::warn(
                        "the pages of different widths content lands on did not stabilize; the last layout pass was kept",
                    );
                }
                if !tall_columns.is_empty() {
                    diag::warn(
                        "multi-column page breaks did not stabilize; the last layout pass was kept",
                    );
                }
                break galleys;
            }
            // Only the final pagination reports what does not fit: this one
            // measures a layout that may be redone.
            // It stops at the page limit without failing: only the final
            // pagination decides whether the document needs more pages.
            let (plan, _) = diag::discarding(|| {
                plan_pages(&galleys, &sections, &stylist, &style_cache, max_pages)
            });
            let resolved = resolve_targets(&galleys, &plan, &ids);
            let count = Some(plan.len() as i32);
            let whole_nodes: HashSet<NodeId> =
                whole_columns.keys().map(|(node, _)| *node).collect();
            let space = column_spaces(&galleys, &plan, &tall_columns, &whole_nodes);
            let references_settled =
                !dynamic || (targets.as_ref() == Some(&resolved) && total_pages == count);
            // A run laid out whole is redone when the room pagination gives
            // it would lay it out differently (it no longer fits, mostly).
            let rewrap = whole_columns.iter().any(|(key, fitting)| {
                space
                    .get(key)
                    .is_some_and(|room| fitting.changes_with(room.first))
            });
            // Runs taller than a page settle when their room stops changing;
            // the room of runs laid out whole only matters through `rewrap`.
            let tall_space = |spaces: &HashMap<RowKey, RowSpace>| -> HashMap<RowKey, RowSpace> {
                spaces
                    .iter()
                    .filter(|(key, _)| tall_columns.contains(&key.0))
                    .map(|(key, room)| (*key, *room))
                    .collect()
            };
            let columns_settled = !rewrap
                && (tall_columns.is_empty()
                    || column_space.as_ref().map(tall_space) == Some(tall_space(&space)));
            let widths = if widths_vary {
                start_page_widths(
                    &galleys,
                    &sections,
                    &tree.root,
                    body.is_some(),
                    &plan,
                    &stylist,
                    &style_cache,
                )
            } else {
                page_widths.clone()
            };
            widths_pending = widths != page_widths;
            if references_settled && columns_settled && !widths_pending {
                break galleys;
            }
            drop(plan);
            targets = Some(resolved);
            total_pages = count;
            if !tall_columns.is_empty() || rewrap {
                column_space = Some(space);
            }
            page_widths = widths;
        };

        let (plan, exceeded) = plan_pages(&galleys, &sections, &stylist, &style_cache, max_pages);
        if let Some(limit) = options.max_pages.filter(|_| exceeded) {
            return Err(Error::TooManyPages { limit: limit.get() });
        }
        let page_count = plan.len();
        let link_nodes = link_nodes(&dom);
        let mut placed: Vec<Vec<Placed<'_, '_>>> = (0..page_count).map(|_| Vec::new()).collect();
        let mut collected = Collected::new(page_count);
        for (section_index, galley) in galleys.iter().enumerate() {
            let slots: Vec<PageSlot> = plan
                .iter()
                .enumerate()
                .filter(|(_, p)| p.section == section_index)
                .map(|(index, p)| PageSlot {
                    index,
                    window: p.flow.window,
                    origin: (p.style.margin[LEFT], p.style.margin[TOP]),
                    split: &p.flow.split,
                    footer: p.flow.footer.as_ref().map(|f| (f.table, f.height)),
                })
                .collect();
            let mut assembler = Assembler::new(
                &slots,
                &mut placed,
                &mut collected,
                &tree.strings,
                &link_nodes,
                options.trace,
            );
            for (local, slot) in slots.iter().enumerate() {
                if let Some(header) = &plan[slot.index].flow.header {
                    assembler.place_header(header, local);
                }
            }
            assembler.assign(galley, 0.0, 0.0);
            // Footers go last: they paint over the table slice they end.
            for (local, slot) in slots.iter().enumerate() {
                if let Some(footer) = &plan[slot.index].flow.footer {
                    assembler.place_footer(footer, local);
                }
            }
        }

        // Page-level boxes: margin boxes first need their box nodes, which
        // must outlive the fragments laid out from them.
        let final_targets = resolve_targets(&galleys, &plan, &ids);
        let mut named_strings: HashMap<String, String> = HashMap::new();
        let mut running_by_name: HashMap<String, usize> = HashMap::new();
        let mut margin_specs: Vec<Vec<MarginSpec>> = Vec::with_capacity(page_count);
        for (index, page) in plan.iter().enumerate() {
            // `string()` shows the first assignment on the page, else the last one before it.
            let mut page_strings = named_strings.clone();
            let mut seen: HashSet<&str> = HashSet::new();
            for (name, value) in &collected.strings[index] {
                if seen.insert(name.as_str()) {
                    page_strings.insert(name.clone(), value.clone());
                }
                named_strings.insert(name.clone(), value.clone());
            }
            let mut page_running = running_by_name.clone();
            let mut seen: HashSet<&str> = HashSet::new();
            for &running_index in &collected.running[index] {
                let name = tree.running[running_index].name.as_str();
                if seen.insert(name) {
                    page_running.insert(name.to_string(), running_index);
                }
                running_by_name.insert(name.to_string(), running_index);
            }
            let specs = page
                .style
                .margin_boxes
                .iter()
                .filter_map(|(kind, style)| {
                    pages::margin_content(style, &page_strings, &page_running)
                        .map(|content| pages::margin_spec(*kind, style, content))
                })
                .collect();
            margin_specs.push(specs);
        }

        let fixed_is_dynamic = tree.fixed.iter().any(pages::has_dynamic_text);
        let mut margin_frags: Vec<Vec<Fragment<'_>>> = Vec::with_capacity(page_count);
        // Fixed boxes are laid out once per page geometry unless their text is page-dependent.
        let mut fixed_layouts: Vec<Vec<Fragment<'_>>> = Vec::new();
        let mut fixed_for_page: Vec<usize> = Vec::with_capacity(page_count);
        let mut fixed_by_geometry: HashMap<(u32, u32), usize> = HashMap::new();
        for (index, page) in plan.iter().enumerate() {
            let ctx = Ctx {
                fonts: &fonts,
                generation: passes + 1 + index as u32,
                values: PageValues {
                    page: Some(page.number),
                    pages: Some(page_count as i32),
                    targets: Some(&final_targets),
                },
                error: RefCell::new(None),
                page_flow: PageFlow::default(),
            };
            margin_frags.push(pages::layout_margin_boxes(
                &ctx,
                &page.style,
                &margin_specs[index],
                &tree.running,
            ));
            let (cw, ch) = (page.style.content_width(), page.style.content_height());
            let key = (cw.to_bits(), ch.to_bits());
            let cached = if fixed_is_dynamic {
                None
            } else {
                fixed_by_geometry.get(&key).copied()
            };
            let layout_index = match cached {
                Some(existing) => existing,
                None => {
                    fixed_layouts.push(
                        tree.fixed
                            .iter()
                            .map(|node| ctx.layout_absolute(node, cw, ch, 0.0, 0.0))
                            .collect(),
                    );
                    fixed_by_geometry.insert(key, fixed_layouts.len() - 1);
                    fixed_layouts.len() - 1
                }
            };
            fixed_for_page.push(layout_index);
            if let Some(error) = ctx.error.borrow_mut().take() {
                return Err(error);
            }
        }
        timings.layout = stage.elapsed();

        // ---- paint ----
        let stage = Instant::now();
        // The default path is left untouched so that its output stays
        // byte-identical; standards and tagging go through explicit settings.
        let compress = options.compression == Compression::Default;
        let mut document = if variant.is_plain() && !tagging && compress {
            krilla::Document::new()
        } else {
            krilla::Document::new_with(SerializeSettings {
                configuration,
                enable_tagging: tagging,
                compress_content_streams: compress,
                ..SerializeSettings::default()
            })
        };
        // Without tagging, a standard still wants its violations located.
        let mut tagger = (tagging || !variant.is_plain()).then(|| {
            let mut tagger = Tagger::new(
                tagging,
                configuration.version() >= PdfVersion::Pdf17,
                !variant.is_plain(),
                options.trace,
            );
            for galley in &galleys {
                tagger.scan(&dom, galley);
            }
            tagger
        });
        let mut trace: Option<Vec<PageTrace>> = options.trace.then(Vec::new);
        for (index, page) in plan.iter().enumerate() {
            let style = &page.style;
            if let Some(pages) = &mut trace {
                let mut report = PageTrace {
                    width: style.width,
                    height: style.height,
                    number: page.number,
                    ..PageTrace::default()
                };
                for item in placed[index].iter().filter(|i| i.mark == Mark::Paint) {
                    trace_fragment(&dom, item.frag, item.x, item.y, item.slice, &mut report);
                }
                for frag in &fixed_layouts[fixed_for_page[index]] {
                    trace_tree(
                        &dom,
                        frag,
                        style.margin[LEFT] + frag.x,
                        style.margin[TOP] + frag.y,
                        &mut report,
                    );
                }
                for frag in &margin_frags[index] {
                    trace_tree(&dom, frag, frag.x, frag.y, &mut report);
                }
                pages.push(report);
            }
            let settings = PageSettings::from_wh(style.width, style.height).ok_or_else(|| {
                Error::Pdf(format!(
                    "invalid page size {}x{}",
                    style.width, style.height
                ))
            })?;
            let mut pdf_page = document.start_page_with(settings);
            {
                let mut surface = pdf_page.surface();
                if let Some(tagger) = &mut tagger {
                    tagger.begin_page(index);
                }
                if tree.canvas_background.is_visible() {
                    let marked = tagger.as_mut().is_some_and(|tagger| {
                        tagger.start_background(&mut surface, style.width, style.height)
                    });
                    fill_rect(
                        &mut surface,
                        0.0,
                        0.0,
                        style.width,
                        style.height,
                        tree.canvas_background,
                    );
                    if marked && let Some(tagger) = &tagger {
                        tagger.end(&mut surface);
                    }
                }
                let mut painter = Painter::new(&mut surface, &resources, tagger.as_mut());
                for item in &placed[index] {
                    match item.mark {
                        Mark::Paint => painter.fragment(item.frag, item.x, item.y, item.slice),
                        Mark::Enter => painter.enter(item.frag, item.x, item.y),
                        Mark::Clip => painter.clip(item.frag, item.x, item.y, item.slice),
                        Mark::Leave => painter.leave(),
                    }
                }
                painter.layer(Layer::Fixed);
                for frag in &fixed_layouts[fixed_for_page[index]] {
                    painter.tree(
                        frag,
                        style.margin[LEFT] + frag.x,
                        style.margin[TOP] + frag.y,
                    );
                }
                for frag in &margin_frags[index] {
                    // A margin box lying in the top or bottom page margin is
                    // a running header or footer.
                    painter.layer(if frag.y + frag.h <= style.margin[TOP] + EPSILON {
                        Layer::Header
                    } else if frag.y >= style.height - style.margin[BOTTOM] - EPSILON {
                        Layer::Footer
                    } else {
                        Layer::Margin
                    });
                    painter.tree(frag, frag.x, frag.y);
                }
                surface.finish();
            }
            for link in collected.links.iter().filter(|l| l.page == index) {
                let Some(target) = link_target(&dom, link.node, &ids, &collected) else {
                    continue;
                };
                let (x, y, w, h) = link.rect;
                let Some(rect) = Rect::from_xywh(x, y, w, h) else {
                    continue;
                };
                let annotation = LinkAnnotation::new(rect, target);
                // Tagged: the annotation belongs to the `Link` element of
                // its `<a>` and says what it links to. A link in an
                // `aria-hidden` subtree has no element to belong to.
                let tagged = tagger
                    .as_mut()
                    .is_some_and(|tagger| tagger.marks() && !tagger.hides(&dom, link.node));
                match tagger.as_mut().filter(|_| tagged) {
                    Some(tagger) => {
                        let alt = tagging::link_text(&dom, link.node);
                        let id = pdf_page.add_tagged_annotation(
                            Annotation::new_link(annotation, Some(alt))
                                .with_location(conformance::location(link.node)),
                        );
                        tagger.link(link.node, id, index);
                    }
                    None => pdf_page.add_annotation(Annotation::new_link(annotation, None)),
                }
            }
            pdf_page.finish();
        }

        let meta = document_meta(&dom);
        let mut metadata = Metadata::new()
            .creator(
                meta.generator
                    .unwrap_or_else(|| format!("reasyprint {}", env!("CARGO_PKG_VERSION"))),
            )
            .producer(format!("reasyprint {} (krilla)", env!("CARGO_PKG_VERSION")));
        if let Some(title) = &tree.title {
            metadata = metadata.title(title.clone());
        }
        if let Some(lang) = &tree.lang {
            metadata = metadata.language(lang.clone());
        }
        if !meta.authors.is_empty() {
            metadata = metadata.authors(meta.authors);
        }
        if let Some(description) = meta.description {
            metadata = metadata.description(description);
        }
        if !meta.keywords.is_empty() {
            metadata = metadata.keywords(meta.keywords);
        }
        if let Some(date) = options.creation_date.or(meta.created) {
            metadata = metadata.creation_date(date.to_krilla());
        }
        document.set_metadata(metadata);
        // The backend drops an empty outline unless the standard wants one.
        if !collected.bookmarks.is_empty() || !variant.is_plain() {
            document.set_outline(build_outline(&dom, &collected.bookmarks));
        }
        // What the backend's validators do not check but the standards require.
        let mut violations = Vec::new();
        let mut structure = None;
        if let Some(tagger) = tagger.filter(Tagger::marks) {
            let (tag_tree, report) = tagger.finish(&dom, tree.lang.as_deref());
            document.set_tag_tree(tag_tree);
            if variant.ua1 {
                violations.extend(conformance::heading_violations(&report));
            }
            structure = options.trace.then_some(report);
        }
        if variant.needs_language_check() && tree.lang.is_none() {
            violations.push(
                "the document language is unknown: add a lang attribute to <html>".to_string(),
            );
        }
        let pdf = match document.finish() {
            Ok(pdf) if violations.is_empty() => pdf,
            Ok(_) => {
                return Err(Error::Conformance {
                    variant: variant.to_string(),
                    violations,
                });
            }
            Err(error) => {
                let font_name = |font: &krilla::text::Font| {
                    galleys
                        .iter()
                        .chain(margin_frags.iter().flatten())
                        .chain(fixed_layouts.iter().flatten())
                        .find_map(|frag| font_display_name(frag, font))
                };
                return Err(conformance::failure(
                    error,
                    variant,
                    Some(&dom),
                    &font_name,
                    violations,
                ));
            }
        };
        resources.check()?;
        timings.paint = stage.elapsed();
        timings.total = started.elapsed();

        Ok(Output {
            pdf,
            page_count,
            layout_passes: passes,
            warnings: diag::take(),
            timings,
            trace,
            structure,
        })
    }
}

/// Document information taken from `<meta name=…>` elements, with the names
/// WeasyPrint reads.
#[derive(Default)]
struct DocumentMeta {
    authors: Vec<String>,
    description: Option<String>,
    keywords: Vec<String>,
    generator: Option<String>,
    created: Option<DateTime>,
}

fn document_meta(dom: &Dom) -> DocumentMeta {
    let mut meta = DocumentMeta::default();
    for node in 0..dom.nodes.len() {
        let Some(el) = dom.element(node).filter(|el| !el.svg && el.tag == "meta") else {
            continue;
        };
        let (Some(name), Some(content)) = (el.attr("name"), el.attr("content")) else {
            continue;
        };
        let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
        if content.is_empty() {
            continue;
        }
        match name.trim().to_ascii_lowercase().as_str() {
            "author" => meta.authors.push(content),
            "description" => meta.description = meta.description.or(Some(content)),
            "keywords" => meta.keywords.extend(
                content
                    .split(',')
                    .map(|keyword| keyword.trim().to_string())
                    .filter(|keyword| !keyword.is_empty()),
            ),
            "generator" => meta.generator = meta.generator.or(Some(content)),
            "dcterms.created" | "date" if meta.created.is_none() => match content.parse() {
                Ok(date) => meta.created = Some(date),
                Err(error) => diag::warn(format!("ignoring <meta name=\"{name}\">: {error}")),
            },
            _ => {}
        }
    }
    meta
}

/// The name of the face behind a backend font, found among painted text.
fn font_display_name(frag: &Fragment<'_>, font: &krilla::text::Font) -> Option<String> {
    if let FragKind::Text(run) = &frag.kind
        && run.font.krilla == *font
    {
        return run.font.display_name();
    }
    frag.children
        .iter()
        .find_map(|child| font_display_name(child, font))
}

fn trace_fragment(
    dom: &Dom,
    frag: &Fragment<'_>,
    x: f32,
    y: f32,
    slice: Slice,
    page: &mut PageTrace,
) {
    let height = slice.height;
    match &frag.kind {
        FragKind::Text(run) if run.size > 0.0 => page.texts.push(TextTrace {
            text: run.text.clone(),
            x,
            baseline: y + run.baseline,
            width: frag.w,
            font_size: run.size,
        }),
        FragKind::Box
        | FragKind::Table { .. }
        | FragKind::RowGroup
        | FragKind::Row
        | FragKind::InlineBox { .. } => {
            let id = frag
                .node
                .and_then(|node| dom.element(node))
                .and_then(|el| el.id.as_ref());
            if let Some(id) = id {
                page.boxes.push(BoxTrace {
                    id: id.clone(),
                    x,
                    y,
                    width: frag.w,
                    height,
                });
                if let Some(effect) = trace_effects(id, frag, x, y, &slice) {
                    page.effects.push(effect);
                }
            }
        }
        _ => {}
    }
}

/// The effects the painter applies to a fragment, from the same geometry.
fn trace_effects(
    id: &str,
    frag: &Fragment<'_>,
    x: f32,
    y: f32,
    slice: &Slice,
) -> Option<EffectTrace> {
    let style = &frag.style;
    let group = effects::has_group(frag);
    let clip = effects::has_clip(frag);
    let shadows = !matches!(frag.kind, FragKind::InlineBox { .. }) && style.box_shadow.is_some();
    if !(group || clip || shadows) {
        return None;
    }
    Some(EffectTrace {
        id: id.to_string(),
        transform: effects::is_transformed(frag)
            .then(|| effects::transform_matrix(style, x, y, frag.w, frag.h))
            .flatten(),
        opacity: if group { style.opacity } else { 1.0 },
        clip: clip.then(|| {
            let clip = effects::content_clip(style, x, y, frag.w, frag.h, slice);
            ClipTrace {
                x: clip.x,
                y: clip.y,
                radii: clip.radii,
            }
        }),
        shadows: if shadows {
            effects::shadow_shapes(style, x, y - slice.offset, frag.w, frag.h)
                .into_iter()
                .map(|shadow| ShadowTrace {
                    inset: shadow.inset,
                    x: shadow.x,
                    y: shadow.y,
                    width: shadow.w,
                    height: shadow.h,
                    radii: shadow.radii,
                    blur: shadow.blur,
                })
                .collect()
        } else {
            Vec::new()
        },
    })
}

fn trace_tree(dom: &Dom, frag: &Fragment<'_>, x: f32, y: f32, page: &mut PageTrace) {
    trace_fragment(dom, frag, x, y, Slice::whole(frag.h), page);
    for child in &frag.children {
        trace_tree(dom, child, x + child.x, y + child.y, page);
    }
}

/// A document without a root element renders as one blank page.
fn blank_document(stylist: &Stylist, started: Instant, mut timings: Timings) -> Result<Output> {
    let style = stylist.page_style(None, true, true);
    let mut document = krilla::Document::new();
    let settings = PageSettings::from_wh(style.width, style.height)
        .ok_or_else(|| Error::Pdf("invalid page size".into()))?;
    document.start_page_with(settings).finish();
    let pdf = document
        .finish()
        .map_err(|e| Error::Pdf(format!("{e:?}")))?;
    timings.total = started.elapsed();
    Ok(Output {
        pdf,
        page_count: 1,
        layout_passes: 0,
        warnings: diag::take(),
        timings,
        trace: None,
        structure: None,
    })
}

fn fill_rect(
    surface: &mut krilla::surface::Surface<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Color,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    if let Some(path) = pb.finish() {
        surface.set_stroke(None);
        surface.set_fill(Some(Fill {
            paint: krilla::color::rgb::Color::new(color.r, color.g, color.b).into(),
            opacity: krilla::num::NormalizedF32::new(color.a.clamp(0.0, 1.0))
                .unwrap_or(krilla::num::NormalizedF32::ONE),
            rule: FillRule::NonZero,
        }));
        surface.draw_path(&path);
    }
}

// ---------------------------------------------------------------------------
// Inputs: stylesheets and fonts
// ---------------------------------------------------------------------------

fn load_stylesheets(
    dom: &Dom,
    resources: &Resources,
    stylist: &mut Stylist,
    strict: bool,
) -> Result<()> {
    for node in 0..dom.nodes.len() {
        let Some(el) = dom.element(node) else {
            continue;
        };
        if el.svg {
            continue;
        }
        match el.tag.as_str() {
            "style" => {
                let media = el.attr("media").unwrap_or("").to_ascii_lowercase();
                if media.is_empty() || media.contains("print") || media.contains("all") {
                    stylist.add_author_sheet(&dom.text_content(node));
                }
            }
            "link" => {
                let is_stylesheet = el.attr("rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|r| r.eq_ignore_ascii_case("stylesheet"))
                });
                let Some(href) = el.attr("href").filter(|_| is_stylesheet) else {
                    continue;
                };
                match resources.read(href) {
                    Ok(bytes) => stylist.add_author_sheet(&String::from_utf8_lossy(&bytes)),
                    Err(error) if strict => return Err(error),
                    Err(error) => diag::warn(format!("stylesheet skipped: {error}")),
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn declare_fonts(
    stylist: &Stylist,
    resources: &Resources,
    fonts: &mut FontSet<'_>,
    strict: bool,
) -> Result<()> {
    for face in &stylist.font_faces {
        let value = |name: &str| {
            face.iter()
                .rev()
                .find(|d| d.name == name)
                .map(|d| d.value.as_slice())
        };
        let family = value("font-family").and_then(|tokens| {
            let words: Vec<&str> = tokens
                .iter()
                .filter_map(|t| match t {
                    Tok::Str(s) | Tok::Ident(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect();
            (!words.is_empty()).then(|| words.join(" "))
        });
        let Some(family) = family else {
            diag::warn("@font-face without font-family was ignored");
            continue;
        };
        let sources = value("src").map(font_sources).unwrap_or_default();
        if sources.is_empty() {
            diag::warn(format!(
                "@font-face `{family}` has no usable source \
                 (TrueType, OpenType, WOFF or WOFF2 file required)"
            ));
            continue;
        }
        let weight = value("font-weight").and_then(|tokens| {
            tokens.iter().find_map(|t| match t {
                Tok::Number(n) => Some(*n as u16),
                Tok::Ident(s) if s.eq_ignore_ascii_case("bold") => Some(700),
                Tok::Ident(s) if s.eq_ignore_ascii_case("normal") => Some(400),
                _ => None,
            })
        });
        let italic = value("font-style").map(|tokens| {
            tokens
                .iter()
                .any(|t| t.is_ident("italic") || t.is_ident("oblique"))
        });
        // The sources are alternatives in order of preference: the first
        // one that loads is the font (CSS Fonts 4, section 4.3).
        let mut failures = Vec::new();
        let mut loaded = false;
        for source in sources {
            let declared = resources
                .resolve_path(source)
                .and_then(|path| fonts.declare(&family, weight, italic, &path));
            match declared {
                Ok(()) => {
                    loaded = true;
                    break;
                }
                Err(error) => failures.push(error),
            }
        }
        // A source that fails before another one loads is the fallback its
        // author planned for: reported, but the document is still faithful.
        let mut failures = failures.into_iter();
        if strict
            && !loaded
            && let Some(error) = failures.next()
        {
            return Err(error);
        }
        for error in failures {
            diag::warn(format!("font skipped: {error}"));
        }
    }
    Ok(())
}

/// The `url()` alternatives of an `@font-face` `src` descriptor, in order,
/// without those whose `format()` hint names a format that cannot be read.
fn font_sources(tokens: &[Tok]) -> Vec<&str> {
    crate::css::syntax::split_commas(tokens)
        .into_iter()
        .filter_map(|entry| {
            let url = entry.iter().find_map(|tok| match tok {
                Tok::Url(url) => Some(url.as_str()),
                _ => None,
            })?;
            let hint = entry.iter().find_map(|tok| match tok {
                Tok::Function(name, args) if name == "format" => {
                    args.iter().find_map(|arg| match arg {
                        Tok::Str(format) | Tok::Ident(format) => Some(format.to_ascii_lowercase()),
                        _ => None,
                    })
                }
                _ => None,
            });
            let readable = match hint.as_deref() {
                Some(format) => matches!(
                    format,
                    "truetype"
                        | "opentype"
                        | "collection"
                        | "woff"
                        | "woff2"
                        | "truetype-variations"
                        | "opentype-variations"
                        | "woff-variations"
                        | "woff2-variations"
                ),
                // Without a hint the file's content decides once it is
                // read; only the extension can rule out the legacy formats.
                None => {
                    let path = url.split(['?', '#']).next().unwrap_or(url);
                    let path = path.to_ascii_lowercase();
                    !(path.ends_with(".eot") || path.ends_with(".svg"))
                }
            };
            readable.then_some(url)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Sections and their layout
// ---------------------------------------------------------------------------

/// Splits the flow at changes of the `page` property: each run of top-level
/// boxes sharing a page name is laid out against that page's geometry.
fn split_sections(tree: &BoxTree) -> (Option<&BoxNode>, Vec<Section<'_>>) {
    let root = &tree.root;
    let mut in_flow = root.children.iter().filter(|c| !c.is_out_of_flow());
    let body = match (in_flow.next(), in_flow.next()) {
        (Some(only), None)
            if matches!(only.kind, BoxKind::Block) && !only.has_inline_children() =>
        {
            Some(only)
        }
        _ => None,
    };
    let container = body.unwrap_or(root);
    if container.has_inline_children() {
        // Inline content directly under the root: one section, laid out as a whole.
        return (
            None,
            vec![Section {
                boxes: std::slice::from_ref(root),
                page_name: None,
            }],
        );
    }
    let boxes = &container.children;
    let mut sections: Vec<Section<'_>> = Vec::new();
    let mut start = 0usize;
    let mut current: Option<Option<Rc<str>>> = None;
    for (index, child) in boxes.iter().enumerate() {
        // Anchors and positioned boxes travel with their neighbours.
        if child.is_out_of_flow() || matches!(child.kind, BoxKind::RunningAnchor(_)) {
            continue;
        }
        let name = child.style.page.clone();
        match &current {
            None => current = Some(name),
            Some(existing) if *existing != name => {
                sections.push(Section {
                    boxes: &boxes[start..index],
                    page_name: existing.clone(),
                });
                start = index;
                current = Some(name);
            }
            Some(_) => {}
        }
    }
    sections.push(Section {
        boxes: &boxes[start..],
        page_name: current.flatten(),
    });
    (body, sections)
}

/// Lays out one section as a galley: the root and body boxes wrap the
/// section's share of the flow.
///
/// `page_widths`, when given, holds the content width of the page each of
/// `boxes` starts on: a box is laid out at its page's width (CSS Paged
/// Media: the page area is the containing block of the content on it), the
/// root's and body's horizontal margins, borders and padding taken off as
/// on the section's own page.
fn layout_section<'a>(
    ctx: &Ctx<'a, '_>,
    root: &'a BoxNode,
    body: Option<&'a BoxNode>,
    boxes: &'a [BoxNode],
    page: &PageStyle,
    page_widths: Option<&[f32]>,
) -> Fragment<'a> {
    let page_w = page.content_width();
    ctx.page_flow.page_height.set(Some(page.content_height()));
    let anonymous = Rc::new(Style::anonymous(&root.style, Display::Block));
    let mut galley = Fragment::new(FragKind::Box, anonymous, page_w, 0.0);

    // A box wrapping `content` laid out in its content box.
    let wrap = |node: &'a BoxNode,
                cb_width: f32,
                collapse: bool,
                build: &dyn Fn(f32, bool, bool) -> crate::layout::BlockFlow<'a>| {
        if multicol::applies(&node.style) {
            diag::warn(
                "multi-column layout on the root or body element is not supported; set it on a block inside the body",
            );
        }
        let edges = Edges::of(&node.style, cb_width);
        let content_w = (cb_width - edges.margin_x() - edges.inset_x()).max(0.0);
        let collapse_top = collapse && edges.border[TOP] == 0.0 && edges.padding[TOP] == 0.0;
        let collapse_bottom =
            collapse && edges.border[BOTTOM] == 0.0 && edges.padding[BOTTOM] == 0.0;
        let flow = build(content_w, collapse_top, collapse_bottom);
        let top = Margin::of(edges.margin[TOP])
            .merge(flow.top.unwrap_or_default())
            .value();
        let bottom = Margin::of(edges.margin[BOTTOM])
            .merge(flow.bottom.unwrap_or_default())
            .value();
        let mut frag = Fragment::new(
            FragKind::Box,
            node.style.clone(),
            content_w + edges.inset_x(),
            flow.height + edges.inset_y(),
        );
        frag.node = node.node;
        frag.children = flow.children;
        for child in &mut frag.children {
            child.x += edges.content_left();
            child.y += edges.content_top();
        }
        // A positioned root or body is the containing block of its absolutely
        // positioned descendants. The page-level pass stops at positioned
        // boxes, so they must be resolved here, as `layout_box` does for
        // every other element.
        if node.style.is_positioned() {
            ctx.resolve_positioned(&mut frag, &edges);
        }
        frag.x = edges.margin[LEFT];
        frag.y = top;
        let outer_height = top + frag.h + bottom.max(0.0);
        (frag, outer_height)
    };

    if boxes.len() == 1 && std::ptr::eq(&boxes[0], root) {
        // Whole-root layout (inline content directly under the root).
        let edges = Edges::of(&root.style, page_w);
        let laid = ctx.layout_box(
            root,
            crate::layout::Constraint {
                cb_width: page_w,
                cb_height: None,
                width: crate::layout::WidthMode::Exact((page_w - edges.margin_x()).max(0.0)),
                height: None,
            },
        );
        let mut frag = laid.frag;
        frag.x = edges.margin[LEFT];
        frag.y = edges.margin[TOP].max(0.0);
        galley.h = frag.y + frag.h + edges.margin[BOTTOM].max(0.0);
        galley.children.push(frag);
    } else {
        let (root_frag, height) = wrap(root, page_w, false, &|root_content_w, _, _| {
            let build_flow = |content_w: f32, collapse_top: bool, collapse_bottom: bool| {
                let widths: Option<Vec<f32>> = page_widths.map(|widths| {
                    widths
                        .iter()
                        .map(|w| (content_w + w - page_w).max(0.0))
                        .collect()
                });
                ctx.layout_block_children_at(
                    boxes,
                    content_w,
                    widths.as_deref(),
                    None,
                    collapse_top,
                    collapse_bottom,
                    body.unwrap_or(root).style.direction == crate::style::Direction::Rtl,
                )
            };
            match body {
                Some(body) => {
                    let (body_frag, body_height) = wrap(body, root_content_w, true, &build_flow);
                    crate::layout::BlockFlow::single(body_frag, body_height)
                }
                None => build_flow(root_content_w, false, false),
            }
        });
        galley.h = height;
        galley.children.push(root_frag);
    }
    ctx.resolve_positioned_in_page(&mut galley, page_w, page.content_height());
    galley.update_extents();
    galley
}

/// For each section, the content width of the page each of its top-level
/// boxes starts on in `plan`, or `None` when they all start on pages of the
/// section's own width (and for a section laid out as a whole root).
fn start_page_widths(
    galleys: &[Fragment<'_>],
    sections: &[Section<'_>],
    root_box: &BoxNode,
    has_body: bool,
    plan: &[PagePlan<'_, '_>],
    stylist: &Stylist,
    cache: &PageStyleCache,
) -> Vec<Option<Vec<f32>>> {
    galleys
        .iter()
        .zip(sections)
        .enumerate()
        .map(|(index, (galley, section))| {
            let nominal = page_style(stylist, cache, &section.page_name, 1).content_width();
            let pages: Vec<&PagePlan<'_, '_>> =
                plan.iter().filter(|page| page.section == index).collect();
            if section.boxes.len() == 1 && std::ptr::eq(&section.boxes[0], root_box) {
                return None;
            }
            // The galley holds the root, which holds the body (if any), which
            // holds one fragment per top-level box, in order. A root laid out
            // as a whole (inline content under it) has no such boxes.
            let root = galley.children.first()?;
            let (parent, top) = if has_body {
                let body = root.children.first()?;
                (body, root.y + body.y)
            } else {
                (root, root.y)
            };
            if parent.children.len() != section.boxes.len() || pages.is_empty() {
                return None;
            }
            let widths: Vec<f32> = parent
                .children
                .iter()
                .map(|child| {
                    let y = top + child.y;
                    let page = pages
                        .iter()
                        .find(|page| y < page.flow.window.end - EPSILON)
                        .or(pages.last())
                        .expect("pages is not empty");
                    page.style.content_width()
                })
                .collect();
            widths
                .iter()
                .any(|w| (w - nominal).abs() > EPSILON)
                .then_some(widths)
        })
        .collect()
}

/// The pages of every section, in order. With `max_pages`, pagination stops
/// as soon as the document is known to need more pages than that, and the
/// second value is true.
fn plan_pages<'f, 'a>(
    galleys: &'f [Fragment<'a>],
    sections: &[Section<'_>],
    stylist: &Stylist,
    cache: &PageStyleCache,
    max_pages: Option<usize>,
) -> (Vec<PagePlan<'f, 'a>>, bool) {
    let mut plan: Vec<PagePlan<'f, 'a>> = Vec::new();
    let mut exceeded = false;
    for (section_index, (galley, section)) in galleys.iter().zip(sections).enumerate() {
        if exceeded {
            break;
        }
        let base = plan.len();
        // The pages this section may take before the document has more than
        // `max_pages`; it always takes at least one.
        let left = max_pages.map(|max| max.saturating_sub(base).max(1));
        let (windows, cut_short) = paginate::paginate_limited(
            galley,
            |local| page_style(stylist, cache, &section.page_name, base + local).content_height(),
            left,
        );
        exceeded = cut_short || max_pages.is_some_and(|max| base + windows.len() > max);
        for (local, flow) in windows.into_iter().enumerate() {
            plan.push(PagePlan {
                section: section_index,
                flow,
                style: page_style(stylist, cache, &section.page_name, base + local),
                number: 0,
            });
        }
    }
    // The page counter advances on every page; `counter-reset: page n` in a
    // page context then pins it for that page.
    let mut counter = 0;
    for page in &mut plan {
        counter += 1;
        for (name, value) in page.style.style.counter_reset.iter() {
            if name == "page" {
                counter = *value;
            }
        }
        page.number = counter;
    }
    (plan, exceeded)
}

fn element_ids(dom: &Dom) -> HashMap<String, NodeId> {
    let mut ids = HashMap::new();
    for node in 0..dom.nodes.len() {
        if let Some(id) = dom.element(node).and_then(|el| el.id.as_ref()) {
            ids.entry(id.clone()).or_insert(node);
        }
    }
    ids
}

fn link_nodes(dom: &Dom) -> HashSet<NodeId> {
    (0..dom.nodes.len())
        .filter(|&node| {
            dom.element(node)
                .is_some_and(|el| !el.svg && el.tag == "a" && el.attr("href").is_some())
        })
        .collect()
}

/// Maps anchor ids to the page counter value of the page they land on.
fn resolve_targets(
    galleys: &[Fragment<'_>],
    plan: &[PagePlan<'_, '_>],
    ids: &HashMap<String, NodeId>,
) -> HashMap<String, i32> {
    let wanted: HashMap<NodeId, &str> = ids.iter().map(|(id, node)| (*node, id.as_str())).collect();
    let mut out = HashMap::new();
    fn visit(
        frag: &Fragment<'_>,
        y: f32,
        finder: &mut paginate::PageFinder<'_, '_, '_>,
        numbers: &[i32],
        wanted: &HashMap<NodeId, &str>,
        out: &mut HashMap<String, i32>,
    ) {
        let scope = finder.enter(frag);
        if let Some(id) = frag.node.and_then(|node| wanted.get(&node))
            && !out.contains_key(*id)
            && let Some(number) = numbers.get(finder.page_of(y))
        {
            out.insert((*id).to_string(), *number);
        }
        let lift = finder.descend(frag);
        for child in &frag.children {
            visit(child, y + child.y - lift, finder, numbers, wanted, out);
        }
        finder.leave(scope);
    }
    for (section, galley) in galleys.iter().enumerate() {
        let pages = plan.iter().filter(|p| p.section == section);
        let numbers: Vec<i32> = pages.clone().map(|p| p.number).collect();
        let mut finder = paginate::PageFinder::new(pages.map(|p| &p.flow));
        visit(galley, 0.0, &mut finder, &numbers, &wanted, &mut out);
    }
    out
}

/// Measures, for each run of columns that can break across pages, the room
/// between its top and the bottom of the page it starts on and, for a run
/// nested in side-by-side boxes, the room on the pages that follow.
fn column_spaces(
    galleys: &[Fragment<'_>],
    plan: &[PagePlan<'_, '_>],
    tall: &HashSet<NodeId>,
    whole: &HashSet<NodeId>,
) -> HashMap<RowKey, RowSpace> {
    let mut out = HashMap::new();
    if tall.is_empty() && whole.is_empty() {
        return out;
    }
    let footer = |page: &PagePlan<'_, '_>| page.flow.footer.as_ref().map_or(0.0, |f| f.height);
    let mut rows = Vec::new();
    for (section, galley) in galleys.iter().enumerate() {
        rows.clear();
        multicol::first_rows(galley, 0.0, false, (tall, whole), &mut rows);
        let pages = || plan.iter().filter(|p| p.section == section);
        // A box carried to the next page resumes under the table header
        // that page repeats, and above the footer it repeats: the room on
        // the smallest page bounds every later row.
        let smallest = pages()
            .map(|p| p.style.content_height() - p.flow.window.inset - footer(p))
            .fold(f32::INFINITY, f32::min);
        for row in &rows {
            let mut page = pages()
                .take_while(|p| p.flow.window.start <= row.y + EPSILON)
                .last();
            // A run laid out whole that did not fit where it lands starts the
            // next page: its room is what the page before left, unless that
            // page ended at a forced break.
            if whole.contains(&row.key.0)
                && let Some(carried_from) = pages().find(|p| {
                    let window = &p.flow.window;
                    !window.forced_end
                        && window.start < row.y - EPSILON
                        && (window.end - row.y).abs() <= EPSILON
                })
            {
                page = Some(carried_from);
            }
            if let Some(page) = page {
                let window = &page.flow.window;
                let mut bottom = window.start + page.style.content_height() - window.inset;
                let mut later = None;
                if row.nested {
                    bottom -= footer(page);
                    later = smallest.is_finite().then_some(smallest.max(1.0));
                }
                out.entry(row.key).or_insert(RowSpace {
                    first: (bottom - row.y).max(0.0),
                    later,
                });
            }
        }
    }
    out
}

fn link_target(
    dom: &Dom,
    node: NodeId,
    ids: &HashMap<String, NodeId>,
    collected: &Collected,
) -> Option<Target> {
    let href = dom.element(node)?.attr("href")?.trim();
    if let Some(id) = href.strip_prefix('#') {
        let target = ids.get(id)?;
        let (page, x, y) = *collected.positions.get(target)?;
        return Some(Target::Destination(Destination::Xyz(XyzDestination::new(
            page,
            Point::from_xy(x, y),
        ))));
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
    {
        return Some(Target::Action(Action::Link(LinkAction::new(
            href.to_string(),
        ))));
    }
    None
}

fn build_outline(dom: &Dom, bookmarks: &[Bookmark]) -> Outline {
    fn children(
        dom: &Dom,
        bookmarks: &[Bookmark],
        index: &mut usize,
        parent_level: u8,
    ) -> Vec<OutlineNode> {
        let mut nodes = Vec::new();
        while *index < bookmarks.len() && bookmarks[*index].level > parent_level {
            let bookmark = &bookmarks[*index];
            *index += 1;
            let title = dom
                .text_content(bookmark.node)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let mut node = OutlineNode::new(
                title,
                XyzDestination::new(bookmark.page, Point::from_xy(0.0, bookmark.y)),
            );
            for child in children(dom, bookmarks, index, bookmark.level) {
                node.push_child(child);
            }
            nodes.push(node);
        }
        nodes
    }
    let mut outline = Outline::new();
    let mut index = 0;
    for node in children(dom, bookmarks, &mut index, 0) {
        outline.push_child(node);
    }
    outline
}
