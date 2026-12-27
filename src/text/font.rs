//! Font loading, CSS font matching and shaping.
//!
//! Faces are parsed once and shared: a [`FontStore`] outlives individual
//! renders so that a warm renderer never re-reads or re-parses a font file.
//! System fonts are only scanned when a document actually needs one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::woff::{self, Container};
use crate::diag;
use crate::error::Error;

type RbFace<'a> = rustybuzz::Face<'a>;

self_cell::self_cell!(
    /// Font bytes together with the shaping face borrowing from them.
    struct FaceCell {
        owner: Arc<Vec<u8>>,
        #[covariant]
        dependent: RbFace,
    }
);

/// OpenType features that depend on the style of the text being shaped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShapeOptions {
    /// Off when letter-spacing applies, as CSS Text requires.
    pub ligatures: bool,
    pub tabular_nums: bool,
    /// Shape a right-to-left run (an odd bidi embedding level).
    pub rtl: bool,
}

/// One glyph out of the shaper; advances and offsets are in em units.
#[derive(Clone, Copy, Debug)]
pub struct ShapedGlyph {
    pub id: u16,
    /// Byte offset of the glyph's cluster in the shaped text.
    pub cluster: u32,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
}

pub struct FontFace {
    cell: FaceCell,
    pub krilla: krilla::text::Font,
    /// Unique per loaded face; usable as a cache key.
    pub id: u32,
    pub weight: u16,
    pub italic: bool,
    /// Metrics in em units; `descent` is positive below the baseline.
    pub ascent: f32,
    pub descent: f32,
    pub x_height: f32,
    pub underline_position: f32,
    pub underline_thickness: f32,
    pub strikeout_position: f32,
    upem: f32,
    /// Index of the face in its font file (a collection holds several).
    index: u32,
    /// Shaping plans by the properties they are compiled for. Compiling a
    /// plan walks the font's GSUB/GPOS feature lists, which costs as much as
    /// shaping a short run; a face only ever needs a handful of plans.
    plans: Mutex<HashMap<PlanKey, Arc<rustybuzz::ShapePlan>>>,
}

/// What a shaping plan depends on: the direction and features come from
/// [`ShapeOptions`], the script from the text. The language is never set.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PlanKey {
    options: ShapeOptions,
    script: Option<rustybuzz::Script>,
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontFace")
            .field("id", &self.id)
            .field("weight", &self.weight)
            .field("italic", &self.italic)
            .finish()
    }
}

impl FontFace {
    fn new(data: Arc<Vec<u8>>, index: u32, id: u32) -> Option<FontFace> {
        // Validate before building the self-referential cell.
        rustybuzz::Face::from_slice(&data, index)?;
        let krilla = krilla::text::Font::new(data.clone().into(), index)?;
        let cell = FaceCell::new(data, |bytes| {
            rustybuzz::Face::from_slice(bytes, index).expect("font validated above")
        });
        let face = cell.borrow_dependent();
        let upem = face.units_per_em() as f32;
        let em = |v: i16| f32::from(v) / upem;
        let ascent = em(face.ascender());
        let descent = -em(face.descender());
        let underline = face.underline_metrics();
        let strikeout = face.strikeout_metrics();
        Some(FontFace {
            id,
            weight: face.weight().to_number(),
            italic: face.is_italic(),
            ascent,
            descent,
            // Older OS/2 tables carry no x-height: measure the glyph instead.
            x_height: face
                .x_height()
                .filter(|h| *h > 0)
                .or_else(|| {
                    let glyph = face.glyph_index('x')?;
                    face.glyph_bounding_box(glyph).map(|bbox| bbox.y_max)
                })
                .map_or(0.5, em),
            underline_position: underline.map_or(-0.1, |m| em(m.position)),
            underline_thickness: underline.map_or(0.05, |m| em(m.thickness)).max(0.02),
            strikeout_position: strikeout.map_or(0.25, |m| em(m.position)),
            upem,
            index,
            krilla,
            cell,
            plans: Mutex::new(HashMap::new()),
        })
    }

    /// The font file's bytes (plain sfnt, WOFF already unwrapped).
    pub fn data(&self) -> &Arc<Vec<u8>> {
        self.cell.borrow_owner()
    }

    fn face(&self) -> &rustybuzz::Face<'_> {
        self.cell.borrow_dependent()
    }

    /// The full name from the `name` table (else the family name), for
    /// diagnostics that must tell the user which font is at fault.
    pub fn display_name(&self) -> Option<String> {
        use rustybuzz::ttf_parser::name_id;
        let names = self.face().names();
        [name_id::FULL_NAME, name_id::FAMILY]
            .into_iter()
            .find_map(|wanted| {
                names
                    .into_iter()
                    .filter(|name| name.name_id == wanted)
                    .find_map(|name| name.to_string())
            })
    }

    pub fn has_glyph(&self, c: char) -> bool {
        self.face().glyph_index(c).is_some()
    }

    /// Shapes a run of one direction. The script is guessed from the text,
    /// so a run must not mix scripts that shape differently. Glyphs come
    /// back in visual order: for a right-to-left run the first glyph is the
    /// last character, mirrored characters are already swapped, and
    /// clusters decrease.
    fn plan(&self, key: PlanKey) -> Arc<rustybuzz::ShapePlan> {
        // A poisoned lock only means another render panicked; the plans are still valid.
        let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        plans
            .entry(key)
            .or_insert_with(|| {
                let feature = |tag: &[u8; 4], value: u32| {
                    rustybuzz::Feature::new(rustybuzz::ttf_parser::Tag::from_bytes(tag), value, ..)
                };
                let mut features = Vec::new();
                if !key.options.ligatures {
                    features.push(feature(b"liga", 0));
                    features.push(feature(b"clig", 0));
                }
                if key.options.tabular_nums {
                    features.push(feature(b"tnum", 1));
                }
                let direction = if key.options.rtl {
                    rustybuzz::Direction::RightToLeft
                } else {
                    rustybuzz::Direction::LeftToRight
                };
                Arc::new(rustybuzz::ShapePlan::new(
                    self.face(),
                    direction,
                    key.script,
                    None,
                    &features,
                ))
            })
            .clone()
    }

    pub fn shape(&self, text: &str, options: ShapeOptions) -> Vec<ShapedGlyph> {
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.set_direction(if options.rtl {
            rustybuzz::Direction::RightToLeft
        } else {
            rustybuzz::Direction::LeftToRight
        });
        // What `rustybuzz::shape` does, with the plan compiled once per key.
        buffer.guess_segment_properties();
        // The buffer reports a script it could not guess (only neutral
        // characters) as `UNKNOWN`; the shaper plans that case with none.
        let script = Some(buffer.script()).filter(|s| *s != rustybuzz::script::UNKNOWN);
        let plan = self.plan(PlanKey { options, script });
        let output = rustybuzz::shape_with_plan(self.face(), &plan, buffer);
        output
            .glyph_infos()
            .iter()
            .zip(output.glyph_positions())
            .map(|(info, pos)| ShapedGlyph {
                id: info.glyph_id as u16,
                cluster: info.cluster,
                advance: pos.x_advance as f32 / self.upem,
                x_offset: pos.x_offset as f32 / self.upem,
                y_offset: pos.y_offset as f32 / self.upem,
            })
            .collect()
    }
}

#[derive(Default)]
struct StoreInner {
    by_path: HashMap<PathBuf, Arc<FontFace>>,
    system: Option<fontdb::Database>,
    system_faces: HashMap<fontdb::ID, Option<Arc<FontFace>>>,
    /// The system fonts as SVG text sees them, shared by every render.
    svg_base: Option<Arc<fontdb::Database>>,
    next_id: u32,
}

/// The installed fonts, with the CSS generic families pointed at installed
/// families. Scanning them takes a few hundred milliseconds on a desktop
/// system: the store does it once.
fn scan_system_fonts() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    resolve_generic_families(&mut db);
    db
}

/// Process-wide cache of parsed fonts. Cheap to share between renders.
#[derive(Default)]
pub struct FontStore {
    inner: Mutex<StoreInner>,
}

impl FontStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, StoreInner> {
        // A poisoned lock only means another render panicked; the cache is still valid.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Loads (or returns the cached) face for a font file.
    pub fn load_file(&self, path: &Path) -> Result<Arc<FontFace>, Error> {
        if let Some(face) = self.lock().by_path.get(path) {
            return Ok(face.clone());
        }
        let data = std::fs::read(path).map_err(|source| Error::Resource {
            url: path.display().to_string(),
            reason: source.to_string(),
        })?;
        // WOFF and WOFF2 are unwrapped once, here: the cached face holds
        // plain sfnt bytes like any other.
        let container = Container::detect(&data);
        let data = woff::into_sfnt(data).map_err(|reason| Error::Resource {
            url: path.display().to_string(),
            reason: format!("invalid {} font: {reason}", container.name()),
        })?;
        let mut inner = self.lock();
        let id = inner.next_id;
        let face = FontFace::new(Arc::new(data), 0, id).ok_or_else(|| Error::Font {
            path: path.display().to_string(),
        })?;
        inner.next_id += 1;
        let face = Arc::new(face);
        inner.by_path.insert(path.to_path_buf(), face.clone());
        Ok(face)
    }

    /// Finds a system font for a family name or CSS generic family.
    fn system_face(&self, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>> {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let db = inner.system.get_or_insert_with(scan_system_fonts);
        let family = match family {
            "serif" => fontdb::Family::Serif,
            "sans-serif" | "system-ui" | "ui-sans-serif" => fontdb::Family::SansSerif,
            "monospace" | "ui-monospace" => fontdb::Family::Monospace,
            "cursive" => fontdb::Family::Cursive,
            "fantasy" => fontdb::Family::Fantasy,
            name => fontdb::Family::Name(name),
        };
        let id = db.query(&fontdb::Query {
            families: &[family],
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            style: if italic {
                fontdb::Style::Italic
            } else {
                fontdb::Style::Normal
            },
        })?;
        if let Some(cached) = inner.system_faces.get(&id) {
            return cached.clone();
        }
        let next_id = inner.next_id;
        let face = db
            .with_face_data(id, |data, index| {
                FontFace::new(Arc::new(data.to_vec()), index, next_id)
            })
            .flatten()
            .map(Arc::new);
        if face.is_some() {
            inner.next_id += 1;
        }
        inner.system_faces.insert(id, face.clone());
        face
    }

    /// Whether this store has scanned the installed fonts. Diagnostic: the
    /// scan costs tens to hundreds of milliseconds on a desktop system, and
    /// a document set entirely in its `@font-face` fonts should not need it.
    pub fn system_fonts_scanned(&self) -> bool {
        self.lock().system.is_some()
    }

    /// The system fonts for SVG text, built on first use and then shared
    /// by every render of this store.
    fn svg_base(&self) -> Arc<fontdb::Database> {
        let mut inner = self.lock();
        if let Some(base) = &inner.svg_base {
            return base.clone();
        }
        let base = Arc::new(inner.system.get_or_insert_with(scan_system_fonts).clone());
        inner.svg_base = Some(base.clone());
        base
    }
}

/// The fonts SVG `<text>` is set in: the system fonts of the store and the
/// document's `@font-face` faces, under their CSS family names, so that a
/// chart labelled `font-family="Report Sans"` uses the face the document
/// declares and not whatever system font happens to match.
pub struct SvgFonts {
    store: Arc<FontStore>,
    declared: Vec<(String, u16, bool, Arc<FontFace>)>,
}

impl SvgFonts {
    /// The font database for this document's SVG text. Without `@font-face`
    /// rules it is the store's, shared and never rebuilt; otherwise a copy
    /// with the declared faces added.
    pub fn database(&self) -> Arc<fontdb::Database> {
        let base = self.store.svg_base();
        if self.declared.is_empty() {
            return base;
        }
        let mut db = (*base).clone();
        self.add_declared(&mut db);
        Arc::new(db)
    }

    /// The document's `@font-face` faces alone, without scanning the system
    /// fonts, or `None` when the document declares none. SVG text tries
    /// this database first and falls back to [`SvgFonts::database`] when a
    /// family or a character is missing from it.
    pub fn declared_database(&self) -> Option<Arc<fontdb::Database>> {
        if self.declared.is_empty() {
            return None;
        }
        let mut db = fontdb::Database::new();
        self.add_declared(&mut db);
        Some(Arc::new(db))
    }

    /// Adds the declared faces to `db` under their CSS family names, with
    /// the weight and style of their rules.
    fn add_declared(&self, db: &mut fontdb::Database) {
        for (family, weight, italic, face) in &self.declared {
            let source = fontdb::Source::Binary(face.data().clone());
            for id in db.load_font_source(source) {
                let Some(info) = db.face(id).cloned() else {
                    continue;
                };
                db.remove_face(id);
                if info.index != face.index {
                    continue;
                }
                // The descriptors of the rule, not the file's own names and
                // style, decide what the face matches, as in CSS. Family
                // names are case-insensitive in CSS but not in the database.
                let language = fontdb::Language::English_UnitedStates;
                let mut families = vec![(family.clone(), language)];
                let lowercase = family.to_lowercase();
                if lowercase != *family {
                    families.push((lowercase, language));
                }
                db.push_face_info(fontdb::FaceInfo {
                    id: fontdb::ID::dummy(),
                    families,
                    weight: fontdb::Weight(*weight),
                    style: if *italic {
                        fontdb::Style::Italic
                    } else {
                        fontdb::Style::Normal
                    },
                    ..info
                });
            }
        }
    }
}

/// Points each CSS generic family at a family that is actually installed.
///
/// fontdb maps the generics to Times New Roman, Arial and Courier New, or,
/// where fontconfig is configured, to the *first* family its aliases
/// prefer, whether or not it is installed (on Ubuntu, `sans-serif` becomes
/// Noto Sans even when only DejaVu is present). Either way a Linux image
/// with only DejaVu or Liberation fonts resolved no generic family at all
/// and every render without `@font-face` failed with `NoFonts`. The family
/// fontdb chose is kept when it is installed, so machines where it already
/// resolved (macOS, Windows) render exactly as before.
fn resolve_generic_families(db: &mut fontdb::Database) {
    const SERIF: &[&str] = &[
        "Times New Roman",
        "Times",
        "Liberation Serif",
        "DejaVu Serif",
        "Noto Serif",
        "FreeSerif",
    ];
    const SANS_SERIF: &[&str] = &[
        "Arial",
        "Helvetica",
        "Liberation Sans",
        "DejaVu Sans",
        "Noto Sans",
        "FreeSans",
    ];
    const MONOSPACE: &[&str] = &[
        "Courier New",
        "Courier",
        "Menlo",
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "FreeMono",
    ];

    fn installed(db: &fontdb::Database, name: &str) -> bool {
        db.faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name))
    }

    fn pick(db: &fontdb::Database, current: &str, candidates: &[&str]) -> Option<String> {
        if installed(db, current) {
            return None;
        }
        candidates
            .iter()
            .find(|name| installed(db, name))
            .map(|name| name.to_string())
    }

    let generic = |family| db.family_name(&family).to_owned();
    let serif = generic(fontdb::Family::Serif);
    let sans_serif = generic(fontdb::Family::SansSerif);
    let monospace = generic(fontdb::Family::Monospace);
    if let Some(name) = pick(db, &serif, SERIF) {
        db.set_serif_family(name);
    }
    if let Some(name) = pick(db, &sans_serif, SANS_SERIF) {
        db.set_sans_serif_family(name);
    }
    if let Some(name) = pick(db, &monospace, MONOSPACE) {
        db.set_monospace_family(name);
    }
}

/// System families tried, in order, for characters no declared font covers.
const FALLBACK_FAMILIES: [&str; 8] = [
    "sans-serif",
    "Arial Unicode MS",
    "Noto Sans",
    "DejaVu Sans",
    "Apple Symbols",
    "Noto Sans Symbols",
    "Segoe UI Symbol",
    "serif",
];

struct DeclaredFace {
    family: String,
    /// The family as the rule wrote it; `family` is lowercased for matching.
    name: String,
    weight: u16,
    italic: bool,
    face: Arc<FontFace>,
}

/// The fonts usable for one style: a primary face and ordered fallbacks.
#[derive(Debug)]
pub struct FontChain {
    pub faces: Vec<Arc<FontFace>>,
    /// Families after the first match that no `@font-face` rule declares.
    /// They can only come from system fonts, which are costly to scan, so
    /// they are looked up when a character actually needs them.
    deferred: Vec<String>,
    weight: u16,
    italic: bool,
}

impl FontChain {
    pub fn primary(&self) -> &Arc<FontFace> {
        &self.faces[0]
    }
}

/// A resolved style: family list, weight, italic.
type ChainKey = (Vec<String>, u16, bool);

/// The fonts of one document: its `@font-face` rules over the shared store.
pub struct FontSet<'a> {
    store: &'a FontStore,
    declared: Vec<DeclaredFace>,
    chains: RefCell<HashMap<ChainKey, Rc<FontChain>>>,
    char_fallback: RefCell<HashMap<char, Option<Arc<FontFace>>>>,
    /// Shaped runs of this document by face and options, then by text.
    shaped: RefCell<ShapeCache>,
}

type ShapeCache = HashMap<(u32, ShapeOptions), HashMap<Box<str>, Rc<[ShapedGlyph]>>>;

impl<'a> FontSet<'a> {
    pub fn new(store: &'a FontStore) -> FontSet<'a> {
        FontSet {
            store,
            declared: Vec::new(),
            chains: RefCell::new(HashMap::new()),
            char_fallback: RefCell::new(HashMap::new()),
            shaped: RefCell::new(HashMap::new()),
        }
    }

    /// [`FontFace::shape`], remembered for the rest of the render. The same
    /// runs come back many times in a document: table headers repeated on
    /// each page, running headers and footers, content laid out again by a
    /// second pass or measured before being laid out. Shaping is a pure
    /// function of the face, the options and the text, so the cache cannot
    /// change the output; it lives as long as the document's `FontSet`.
    pub fn shape(&self, face: &FontFace, text: &str, options: ShapeOptions) -> Rc<[ShapedGlyph]> {
        let mut shaped = self.shaped.borrow_mut();
        let runs = shaped.entry((face.id, options)).or_default();
        if let Some(glyphs) = runs.get(text) {
            return glyphs.clone();
        }
        let glyphs: Rc<[ShapedGlyph]> = face.shape(text, options).into();
        runs.insert(text.into(), glyphs.clone());
        glyphs
    }

    /// The fonts for this document's SVG text, given the store it was
    /// created with (shared, so that the system fonts are scanned once).
    pub fn svg_fonts(&self, store: Arc<FontStore>) -> SvgFonts {
        debug_assert!(std::ptr::eq(&*store, self.store));
        SvgFonts {
            store,
            declared: self
                .declared
                .iter()
                .map(|d| (d.name.clone(), d.weight, d.italic, d.face.clone()))
                .collect(),
        }
    }

    /// Registers an `@font-face` source under its CSS family name.
    pub fn declare(
        &mut self,
        family: &str,
        weight: Option<u16>,
        italic: Option<bool>,
        path: &Path,
    ) -> Result<(), Error> {
        let face = self.store.load_file(path)?;
        self.declared.push(DeclaredFace {
            family: family.to_lowercase(),
            name: family.to_string(),
            weight: weight.unwrap_or(400),
            italic: italic.unwrap_or(false),
            face,
        });
        Ok(())
    }

    /// Resolves a `font-family` list to a chain of faces.
    pub fn resolve(
        &self,
        families: &[String],
        weight: u16,
        italic: bool,
    ) -> Result<Rc<FontChain>, Error> {
        let key = (families.to_vec(), weight, italic);
        if let Some(chain) = self.chains.borrow().get(&key) {
            return Ok(chain.clone());
        }
        let mut faces: Vec<Arc<FontFace>> = Vec::new();
        let mut deferred: Vec<String> = Vec::new();
        for family in families {
            if let Some(face) = self.match_declared(family, weight, italic) {
                if !faces.iter().any(|f| f.id == face.id) {
                    faces.push(face);
                }
            } else if faces.is_empty() {
                // Nothing usable yet: this family has to come from the system.
                match self.store.system_face(family, weight, italic) {
                    Some(face) => faces.push(face),
                    None => diag::warn(format!("font family `{family}` not found")),
                }
            } else {
                deferred.push(family.clone());
            }
        }
        if faces.is_empty() {
            let last_resort = self
                .declared
                .first()
                .map(|d| d.face.clone())
                .or_else(|| self.store.system_face("sans-serif", weight, italic))
                .or_else(|| self.store.system_face("serif", weight, italic))
                .ok_or(Error::NoFonts)?;
            faces.push(last_resort);
        }
        // An italic request without an italic face keeps the upright face:
        // like WeasyPrint, no oblique is synthesized.
        let chain = Rc::new(FontChain {
            faces,
            deferred,
            weight,
            italic,
        });
        self.chains.borrow_mut().insert(key, chain.clone());
        Ok(chain)
    }

    /// CSS Fonts font matching over the declared faces of one family.
    fn match_declared(&self, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>> {
        let candidates: Vec<&DeclaredFace> = self
            .declared
            .iter()
            .filter(|d| d.family == family)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let styled: Vec<&DeclaredFace> = candidates
            .iter()
            .copied()
            .filter(|d| d.italic == italic)
            .collect();
        let pool = if styled.is_empty() {
            candidates
        } else {
            styled
        };
        pool.into_iter()
            .min_by_key(|d| weight_rank(weight, d.weight))
            .map(|d| d.face.clone())
    }

    /// Picks the face in `chain` able to render `c`, falling back to system fonts.
    pub fn face_for_char(&self, chain: &FontChain, c: char) -> Arc<FontFace> {
        if let Some(face) = chain.faces.iter().find(|f| f.has_glyph(c)) {
            return face.clone();
        }
        if let Some(cached) = self.char_fallback.borrow().get(&c) {
            return cached.clone().unwrap_or_else(|| chain.primary().clone());
        }
        let found = chain
            .deferred
            .iter()
            .map(String::as_str)
            .chain(FALLBACK_FAMILIES)
            .filter_map(|family| self.store.system_face(family, chain.weight, chain.italic))
            .find(|face| face.has_glyph(c));
        if found.is_none() {
            diag::warn(format!("no font provides a glyph for U+{:04X}", c as u32));
        }
        self.char_fallback.borrow_mut().insert(c, found.clone());
        found.unwrap_or_else(|| chain.primary().clone())
    }
}

/// Ranks a candidate weight for a desired one, following the CSS Fonts
/// matching order; lower is better.
fn weight_rank(desired: u16, candidate: u16) -> (u8, u16) {
    let (d, c) = (desired, candidate);
    if (400..=500).contains(&d) {
        if c >= d && c <= 500 {
            (0, c - d)
        } else if c < d {
            (1, d - c)
        } else {
            (2, c - d)
        }
    } else if d < 400 {
        if c <= d { (0, d - c) } else { (1, c - d) }
    } else if c >= d {
        (0, c - d)
    } else {
        (1, d - c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_font() -> Option<PathBuf> {
        [
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
    }

    #[test]
    fn shapes_text_and_caches_faces() {
        let Some(path) = system_font() else {
            eprintln!("skipped: no known system font on this machine");
            return;
        };
        let store = FontStore::default();
        let a = store.load_file(&path).unwrap();
        let b = store.load_file(&path).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        let options = ShapeOptions {
            ligatures: true,
            tabular_nums: false,
            rtl: false,
        };
        let glyphs = a.shape("AV fi", options);
        assert!(glyphs.len() >= 4);
        assert!(glyphs.iter().all(|g| g.advance >= 0.0));
        assert_eq!(glyphs[0].cluster, 0);
        assert!(a.ascent > 0.5 && a.descent > 0.1);
    }

    /// The face the integration tests render with: it covers Hebrew and Arabic.
    fn bundled_face() -> Arc<FontFace> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/DejaVuSans.ttf");
        FontStore::default().load_file(&path).unwrap()
    }

    fn shape_rtl(face: &FontFace, text: &str) -> Vec<ShapedGlyph> {
        let options = ShapeOptions {
            ligatures: true,
            tabular_nums: false,
            rtl: true,
        };
        face.shape(text, options)
    }

    #[test]
    fn right_to_left_runs_come_back_in_visual_order() {
        let face = bundled_face();
        // Hebrew has no joining: one glyph per letter, last letter first.
        let glyphs = shape_rtl(&face, "שלום");
        assert_eq!(glyphs.len(), 4);
        let clusters: Vec<u32> = glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(clusters, [6, 4, 2, 0]);
    }

    #[test]
    fn arabic_letters_join() {
        let face = bundled_face();
        // Three times the letter beh: initial, medial and final forms, all
        // different from the isolated form the letter has on its own.
        let isolated = shape_rtl(&face, "ب")[0].id;
        let joined: Vec<u16> = shape_rtl(&face, "ببب").iter().map(|g| g.id).collect();
        assert_eq!(joined.len(), 3);
        assert!(joined.iter().all(|id| *id != isolated), "{joined:?}");
        assert_ne!(joined[0], joined[1]);
        assert_ne!(joined[1], joined[2]);
        // Lam followed by alef is one ligature glyph.
        assert_eq!(shape_rtl(&face, "لا").len(), 1);
    }

    #[test]
    fn right_to_left_runs_mirror_paired_punctuation() {
        let face = bundled_face();
        let options = ShapeOptions {
            ligatures: true,
            tabular_nums: false,
            rtl: false,
        };
        let open = face.shape("(", options)[0].id;
        let close = face.shape(")", options)[0].id;
        // "(" opens the phrase logically, so it is drawn as ")" on its right.
        let glyphs = shape_rtl(&face, "(א)");
        assert_eq!(glyphs.len(), 3);
        assert_eq!(
            glyphs[0].id, open,
            "the logical closer, leftmost, looks like `(`"
        );
        assert_eq!(glyphs[2].id, close);
    }

    #[test]
    fn matches_declared_weights() {
        let Some(path) = system_font() else {
            return;
        };
        let store = FontStore::default();
        let mut set = FontSet::new(&store);
        set.declare("Brand", Some(400), None, &path).unwrap();
        set.declare("Brand", Some(700), None, &path).unwrap();
        let chain = set.resolve(&["brand".into()], 600, true).unwrap();
        assert_eq!(chain.faces.len(), 1);
    }

    #[test]
    fn weight_matching_order() {
        let pick = |desired: u16, available: &[u16]| {
            *available
                .iter()
                .min_by_key(|c| weight_rank(desired, **c))
                .unwrap()
        };
        assert_eq!(pick(400, &[300, 500, 700]), 500);
        assert_eq!(pick(500, &[400, 700]), 400);
        assert_eq!(pick(600, &[400, 500, 700]), 700);
        assert_eq!(pick(700, &[400, 500]), 500);
        assert_eq!(pick(300, &[100, 400]), 100);
        assert_eq!(pick(400, &[400, 500]), 400);
    }

    #[test]
    fn missing_file_is_a_resource_error() {
        let store = FontStore::default();
        let err = store
            .load_file(Path::new("/nonexistent/font.otf"))
            .unwrap_err();
        assert!(matches!(err, Error::Resource { .. }));
    }

    fn database_with(fonts: &[&str]) -> fontdb::Database {
        let mut db = fontdb::Database::new();
        for font in fonts {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(font);
            db.load_font_file(&path).expect("test font loads");
        }
        db
    }

    fn query(db: &fontdb::Database, family: fontdb::Family<'_>) -> Option<fontdb::ID> {
        db.query(&fontdb::Query {
            families: &[family],
            ..fontdb::Query::default()
        })
    }

    #[test]
    fn generic_families_resolve_to_an_installed_family() {
        // A Linux image with DejaVu only: neither Arial nor Times New Roman.
        let mut db = database_with(&["tests/fonts/DejaVuSans.ttf"]);
        db.set_sans_serif_family("Noto Sans");
        assert!(query(&db, fontdb::Family::SansSerif).is_none());
        resolve_generic_families(&mut db);
        assert_eq!(db.family_name(&fontdb::Family::SansSerif), "DejaVu Sans");
        assert!(query(&db, fontdb::Family::SansSerif).is_some());
    }

    #[test]
    fn an_installed_generic_family_is_kept() {
        let mut db = database_with(&["tests/fonts/DejaVuSans.ttf"]);
        db.set_sans_serif_family("DejaVu Sans");
        db.set_serif_family("Some Serif");
        resolve_generic_families(&mut db);
        assert_eq!(db.family_name(&fontdb::Family::SansSerif), "DejaVu Sans");
        // No serif candidate is installed: the configured name is left alone.
        assert_eq!(db.family_name(&fontdb::Family::Serif), "Some Serif");
    }

    /// A store whose "system" fonts are the bundled DejaVu Sans, so that
    /// tests do not depend on (or pay for scanning) the machine's fonts.
    fn store_with_test_system_fonts() -> Arc<FontStore> {
        let store = Arc::new(FontStore::default());
        store.lock().system = Some(database_with(&["tests/fonts/DejaVuSans.ttf"]));
        store
    }

    #[test]
    fn the_svg_font_database_is_built_once_per_store() {
        let store = store_with_test_system_fonts();
        let first = store.svg_base();
        let second = store.svg_base();
        assert!(Arc::ptr_eq(&first, &second), "the base was built again");
        // A document without @font-face shares it as is.
        let fonts = FontSet::new(&store).svg_fonts(store.clone());
        assert!(Arc::ptr_eq(&fonts.database(), &first));
    }

    #[test]
    fn declared_faces_reach_svg_under_their_css_family_and_descriptors() {
        let store = store_with_test_system_fonts();
        let mut set = FontSet::new(&store);
        let font = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/DejaVuSans.ttf");
        set.declare("Report Sans", Some(700), None, &font).unwrap();
        let db = set.svg_fonts(store.clone()).database();
        let id = db
            .query(&fontdb::Query {
                families: &[fontdb::Family::Name("Report Sans")],
                weight: fontdb::Weight(700),
                ..fontdb::Query::default()
            })
            .expect("the declared family is known to SVG text");
        assert_eq!(db.face(id).unwrap().weight, fontdb::Weight(700));
        // The store's own database is left untouched.
        let base = store.svg_base();
        assert!(query(&base, fontdb::Family::Name("Report Sans")).is_none());
    }
}
