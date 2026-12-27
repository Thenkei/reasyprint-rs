//! Resource loading: URL resolution, the fetch policy, and decoded images.
//!
//! Network access is deliberately absent. Documents are rendered from local
//! files and `data:` URIs only, and file access can be confined to a set of
//! root directories, which is the posture a document service wants when the
//! HTML embeds untrusted values.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diag;
use crate::error::Error;
use crate::style::PX;
use crate::text::font::SvgFonts;

/// Which resources a document may load.
#[derive(Clone, Debug, Default)]
pub struct ResourcePolicy {
    /// When non-empty, local files must live under one of these directories.
    pub allowed_roots: Vec<PathBuf>,
}

pub enum ImageData {
    Raster {
        image: krilla::image::Image,
    },
    /// Boxed: a parsed SVG tree is far larger than an image handle.
    Svg {
        tree: Box<usvg::Tree>,
    },
}

impl ImageData {
    /// Intrinsic size in points (CSS pixels at 96 dpi).
    pub fn size(&self) -> (f32, f32) {
        match self {
            ImageData::Raster { image } => {
                let (w, h) = image.size();
                (w as f32 * PX, h as f32 * PX)
            }
            ImageData::Svg { tree } => (tree.size().width() * PX, tree.size().height() * PX),
        }
    }
}

pub struct Resources {
    base_dir: Option<PathBuf>,
    policy: ResourcePolicy,
    /// Treat a missing or undecodable image as a render failure.
    strict: bool,
    /// First failure met while `strict`; reported by [`Resources::check`].
    failure: RefCell<Option<Error>>,
    images: RefCell<HashMap<String, Option<Rc<ImageData>>>>,
    /// Where SVG text finds its fonts, and the database built from them on
    /// the first SVG with text.
    svg_font_source: Option<SvgFonts>,
    /// The declared faces alone (`Some(None)` once known to be none).
    svg_declared: RefCell<Option<Option<Arc<fontdb::Database>>>>,
    svg_fonts: RefCell<Option<Arc<fontdb::Database>>>,
    /// Ask viewers to smooth raster images when scaling them up.
    interpolate: bool,
}

impl Resources {
    pub fn new(base_dir: Option<PathBuf>, policy: ResourcePolicy, strict: bool) -> Resources {
        Resources {
            base_dir,
            policy,
            strict,
            failure: RefCell::new(None),
            images: RefCell::new(HashMap::new()),
            svg_font_source: None,
            svg_declared: RefCell::new(None),
            svg_fonts: RefCell::new(None),
            interpolate: true,
        }
    }

    /// Sets the fonts SVG `<text>` is set in: the renderer's system fonts
    /// and the document's `@font-face` faces. Without it, SVG text scans the
    /// system fonts itself, once per `Resources`.
    pub fn with_svg_fonts(mut self, fonts: SvgFonts) -> Resources {
        self.svg_font_source = Some(fonts);
        self
    }

    /// Sets whether raster images carry the PDF `Interpolate` flag (on by
    /// default). PDF/A forbids it: an archived page must not depend on a
    /// viewer's smoothing.
    pub fn with_image_interpolation(mut self, interpolate: bool) -> Resources {
        self.interpolate = interpolate;
        self
    }

    /// Maps a URL to a local path, enforcing the policy.
    pub fn resolve_path(&self, url: &str) -> Result<PathBuf, Error> {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let raw = if let Some(rest) = lower.strip_prefix("file://") {
            let rest = &trimmed[trimmed.len() - rest.len()..];
            // `file:///abs/path` and `file://localhost/abs/path`.
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            PathBuf::from(percent_decode(rest))
        } else if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
        {
            return Err(Error::Forbidden {
                url: url.to_string(),
                reason: "network resources are not fetched; embed the resource or reference a local file".into(),
            });
        } else {
            let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
            let decoded = PathBuf::from(percent_decode(without_fragment));
            if decoded.is_absolute() {
                decoded
            } else {
                match &self.base_dir {
                    Some(base) => base.join(decoded),
                    None => {
                        return Err(Error::Resource {
                            url: url.to_string(),
                            reason: "relative URL without a base URL".into(),
                        });
                    }
                }
            }
        };
        let path = normalize(&raw);
        if !self.policy.allowed_roots.is_empty()
            && !self
                .policy
                .allowed_roots
                .iter()
                .any(|root| path.starts_with(normalize(root)))
        {
            return Err(Error::Forbidden {
                url: url.to_string(),
                reason: "path is outside the allowed resource roots".into(),
            });
        }
        Ok(path)
    }

    /// Reads a resource: a `data:` URI or a local file.
    pub fn read(&self, url: &str) -> Result<Vec<u8>, Error> {
        if url.trim_start().to_ascii_lowercase().starts_with("data:") {
            return decode_data_uri(url.trim()).ok_or_else(|| Error::Resource {
                url: abbreviate(url),
                reason: "malformed data: URI".into(),
            });
        }
        let path = self.resolve_path(url)?;
        std::fs::read(&path).map_err(|source| Error::Resource {
            url: url.to_string(),
            reason: source.to_string(),
        })
    }

    /// Returns the first image failure recorded in strict mode.
    pub fn check(&self) -> Result<(), Error> {
        match self.failure.borrow_mut().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Loads and decodes an image, caching the result for this render. A
    /// failure skips the image; it is a warning, or in strict mode an error
    /// surfaced by [`Resources::check`].
    pub fn image(&self, url: &str) -> Option<Rc<ImageData>> {
        if let Some(cached) = self.images.borrow().get(url) {
            return cached.clone();
        }
        let loaded = match self.read(url).and_then(|bytes| self.decode(&bytes, url)) {
            Ok(image) => Some(Rc::new(image)),
            Err(error) => {
                if self.strict {
                    self.failure.borrow_mut().get_or_insert(error);
                } else {
                    diag::warn(format!("image skipped: {error}"));
                }
                None
            }
        };
        self.images
            .borrow_mut()
            .insert(url.to_string(), loaded.clone());
        loaded
    }

    /// Parses inline SVG markup. Its text inherits the font of the HTML
    /// element around it, as CSS has it for inline SVG: `families` is that
    /// element's `font-family` list and `size` its font size in points.
    pub fn svg_from_str(&self, xml: &str, families: &[String], size: f32) -> Option<Rc<ImageData>> {
        match self.parse_svg(xml.as_bytes(), Some((families, size))) {
            Ok(tree) => Some(Rc::new(ImageData::Svg {
                tree: Box::new(tree),
            })),
            Err(reason) => {
                diag::warn(format!("inline SVG skipped: {reason}"));
                None
            }
        }
    }

    fn decode(&self, bytes: &[u8], url: &str) -> Result<ImageData, Error> {
        let fail = |reason: String| Error::Image {
            url: abbreviate(url),
            reason,
        };
        let data: krilla::Data = bytes.to_vec().into();
        if bytes.starts_with(&[0xff, 0xd8]) {
            krilla::image::Image::from_jpeg(data, self.interpolate)
                .map(|image| ImageData::Raster { image })
                .map_err(fail)
        } else if bytes.starts_with(b"\x89PNG") {
            krilla::image::Image::from_png(data, self.interpolate)
                .map(|image| ImageData::Raster { image })
                .map_err(fail)
        } else if bytes.starts_with(b"GIF8") {
            krilla::image::Image::from_gif(data, self.interpolate)
                .map(|image| ImageData::Raster { image })
                .map_err(fail)
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            krilla::image::Image::from_webp(data, self.interpolate)
                .map(|image| ImageData::Raster { image })
                .map_err(fail)
        } else {
            // An SVG file is a separate document: it inherits nothing.
            self.parse_svg(bytes, None)
                .map(|tree| ImageData::Svg {
                    tree: Box::new(tree),
                })
                .map_err(fail)
        }
    }

    fn parse_svg(
        &self,
        bytes: &[u8],
        inherited: Option<(&[String], f32)>,
    ) -> Result<usvg::Tree, String> {
        let normalized = std::str::from_utf8(bytes)
            .ok()
            .and_then(normalize_dash_offsets);
        let bytes = normalized.as_ref().map_or(bytes, |text| text.as_bytes());
        // Fonts are only looked up for SVGs that actually contain text.
        if !bytes.windows(5).any(|w| w == b"<text") {
            return usvg::Tree::from_data(bytes, &usvg::Options::default())
                .map_err(|e| e.to_string());
        }
        // First the document's `@font-face` faces alone, which costs no scan
        // of the installed fonts. The result is kept only when it is the one
        // the full database gives: every span's first family is a declared
        // one and no character needs a fallback font.
        // The inherited list is searched in order, so its first family must
        // be declared: an earlier installed family would win in the full
        // database. SVG files inherit nothing and default to a system serif.
        let first_declared = |db: &fontdb::Database| {
            inherited
                .and_then(|(families, _)| families.first())
                .is_some_and(|first| has_family(db, first))
        };
        if let Some(declared) = self.declared_svg_fonts().filter(|db| first_declared(db)) {
            let missed = AtomicBool::new(false);
            let mut options = svg_options(&declared, inherited);
            options.font_resolver = declared_only_resolver(&missed);
            let tree = usvg::Tree::from_data(bytes, &options).map_err(|e| e.to_string())?;
            if !missed.load(Ordering::Relaxed) {
                return Ok(tree);
            }
        }
        let db = self.all_svg_fonts();
        usvg::Tree::from_data(bytes, &svg_options(&db, inherited)).map_err(|e| e.to_string())
    }

    /// The document's declared faces for SVG text, built on first use.
    fn declared_svg_fonts(&self) -> Option<Arc<fontdb::Database>> {
        self.svg_declared
            .borrow_mut()
            .get_or_insert_with(|| self.svg_font_source.as_ref()?.declared_database())
            .clone()
    }

    /// The system fonts and the document's declared faces for SVG text,
    /// built on first use: this is what scans the installed fonts.
    fn all_svg_fonts(&self) -> Arc<fontdb::Database> {
        self.svg_fonts
            .borrow_mut()
            .get_or_insert_with(|| match &self.svg_font_source {
                Some(source) => source.database(),
                None => {
                    let mut db = fontdb::Database::new();
                    db.load_system_fonts();
                    Arc::new(db)
                }
            })
            .clone()
    }
}

/// Whether `db` has a face of `family`, ignoring case as CSS does.
fn has_family(db: &fontdb::Database, family: &str) -> bool {
    db.faces()
        .flat_map(|face| face.families.iter())
        .any(|(name, _)| name.eq_ignore_ascii_case(family))
}

/// usvg options for SVG text set in `db`, with the family and size the SVG
/// inherits from the HTML around it.
fn svg_options(
    db: &Arc<fontdb::Database>,
    inherited: Option<(&[String], f32)>,
) -> usvg::Options<'static> {
    let mut options = usvg::Options::default();
    if let Some((families, size)) = inherited {
        if let Some(family) = svg_family(db, families) {
            options.font_family = family;
        }
        options.font_size = size / PX;
    }
    options.fontdb = db.clone();
    options
}

/// A font resolver over the declared faces alone that sets `missed` when
/// its answer could differ from the full database's: a span whose first
/// family is not declared (the full database may know it, or the generic it
/// names), or a character none of the span's fonts has (the fallback search
/// would also look at the installed fonts).
fn declared_only_resolver(missed: &AtomicBool) -> usvg::FontResolver<'_> {
    let select = usvg::FontResolver::default_font_selector();
    usvg::FontResolver {
        select_font: Box::new(move |font, db| {
            let first = match font.families().first() {
                Some(usvg::FontFamily::Named(name)) => name,
                _ => {
                    missed.store(true, Ordering::Relaxed);
                    return None;
                }
            };
            let id = select(font, db).filter(|&id| {
                db.face(id).is_some_and(|face| {
                    face.families
                        .iter()
                        .any(|(family, _)| family.eq_ignore_ascii_case(first))
                })
            });
            if id.is_none() {
                missed.store(true, Ordering::Relaxed);
            }
            id
        }),
        select_fallback: Box::new(move |_, _, _| {
            missed.store(true, Ordering::Relaxed);
            None
        }),
    }
}

/// The first family of a CSS `font-family` list that SVG text can use, as
/// the font database names it: generic families resolve to the families
/// the database maps them to, and names match regardless of case.
fn svg_family(db: &fontdb::Database, families: &[String]) -> Option<String> {
    families.iter().find_map(|family| {
        let generic = match family.to_ascii_lowercase().as_str() {
            "serif" => Some(fontdb::Family::Serif),
            "sans-serif" | "system-ui" | "ui-sans-serif" => Some(fontdb::Family::SansSerif),
            "monospace" | "ui-monospace" => Some(fontdb::Family::Monospace),
            "cursive" => Some(fontdb::Family::Cursive),
            "fantasy" => Some(fontdb::Family::Fantasy),
            _ => None,
        };
        if let Some(generic) = generic {
            return Some(db.family_name(&generic).to_string());
        }
        db.faces()
            .flat_map(|face| face.families.iter())
            .find(|(name, _)| name.eq_ignore_ascii_case(family))
            .map(|(name, _)| name.clone())
    })
}

/// Rewrites negative `stroke-dashoffset` attributes as the equivalent
/// positive offset. SVG allows negative offsets, but they end up verbatim as
/// the PDF dash phase, which PDF viewers do not interpret consistently (a
/// multi-colored ring drawn with dashed circles collapses into one color).
/// Returns `None` when nothing needs rewriting.
fn normalize_dash_offsets(svg: &str) -> Option<String> {
    const OFFSET: &str = "stroke-dashoffset=";
    const ARRAY: &str = "stroke-dasharray=";
    if !svg.contains(OFFSET) {
        return None;
    }
    // Reads a quoted attribute value starting right after `name=`.
    fn quoted(text: &str, at: usize) -> Option<(usize, usize)> {
        let quote = *text.as_bytes().get(at)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let end = text[at + 1..].find(quote as char)? + at + 1;
        Some((at + 1, end))
    }
    let mut out = String::with_capacity(svg.len());
    let mut copied = 0usize;
    let mut search = 0usize;
    while let Some(found) = svg[search..].find(OFFSET) {
        let name_at = search + found;
        search = name_at + OFFSET.len();
        let Some((start, end)) = quoted(svg, search) else {
            continue;
        };
        let Ok(offset) = svg[start..end].trim().parse::<f64>() else {
            continue;
        };
        if offset >= 0.0 {
            continue;
        }
        // The dash array of the same element decides the pattern length.
        let tag_start = svg[..name_at].rfind('<').unwrap_or(0);
        let tag_end = svg[name_at..].find('>').map_or(svg.len(), |i| name_at + i);
        let tag = &svg[tag_start..tag_end];
        let Some(array_at) = tag.find(ARRAY) else {
            continue;
        };
        let Some((a_start, a_end)) = quoted(tag, array_at + ARRAY.len()) else {
            continue;
        };
        let dashes: Vec<f64> = tag[a_start..a_end]
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        let mut period: f64 = dashes.iter().sum();
        if dashes.len() % 2 == 1 {
            // An odd list repeats to make an even one.
            period *= 2.0;
        }
        if period <= 0.0 || !period.is_finite() {
            continue;
        }
        let positive = offset.rem_euclid(period);
        out.push_str(&svg[copied..start]);
        out.push_str(&format!("{positive:.6}"));
        copied = end;
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&svg[copied..]);
    Some(out)
}

/// Resolves `.` and `..` lexically so the root check cannot be bypassed.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn abbreviate(url: &str) -> String {
    if url.len() > 80 {
        let cut = (0..=80)
            .rev()
            .find(|&i| url.is_char_boundary(i))
            .unwrap_or(0);
        format!("{}...", &url[..cut])
    } else {
        url.to_string()
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(value) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = &uri[5..];
    let comma = rest.find(',')?;
    let (meta, payload) = (&rest[..comma], &rest[comma + 1..]);
    if meta.to_ascii_lowercase().ends_with(";base64") {
        base64_decode(payload)
    } else {
        Some(percent_decode(payload).into_bytes())
    }
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_file_urls_and_relative_paths() {
        let res = Resources::new(
            Some(PathBuf::from("/srv/doc")),
            ResourcePolicy::default(),
            false,
        );
        assert_eq!(
            res.resolve_path("file:///a/b%20c.svg").unwrap(),
            PathBuf::from("/a/b c.svg")
        );
        assert_eq!(
            res.resolve_path("img/x.png").unwrap(),
            PathBuf::from("/srv/doc/img/x.png")
        );
        assert_eq!(
            res.resolve_path("../x.png#frag").unwrap(),
            PathBuf::from("/srv/x.png")
        );
        assert!(matches!(
            res.resolve_path("https://example.org/x.png"),
            Err(Error::Forbidden { .. })
        ));
        let no_base = Resources::new(None, ResourcePolicy::default(), false);
        assert!(matches!(
            no_base.resolve_path("x.png"),
            Err(Error::Resource { .. })
        ));
    }

    #[test]
    fn enforces_allowed_roots() {
        let policy = ResourcePolicy {
            allowed_roots: vec![PathBuf::from("/srv/assets")],
        };
        let res = Resources::new(Some(PathBuf::from("/srv/assets/doc")), policy, false);
        assert!(res.resolve_path("logo.svg").is_ok());
        assert!(res.resolve_path("file:///srv/assets/fonts/a.otf").is_ok());
        assert!(matches!(
            res.resolve_path("../../secrets/key"),
            Err(Error::Forbidden { .. })
        ));
        assert!(matches!(
            res.resolve_path("file:///etc/passwd"),
            Err(Error::Forbidden { .. })
        ));
    }

    #[test]
    fn rewrites_negative_dash_offsets() {
        let svg = r#"<svg><circle stroke-dasharray="74.4 208.3" stroke-dashoffset="-163.7"/><path stroke-dashoffset="5" stroke-dasharray="1 2"/><line stroke-dasharray="10" stroke-dashoffset="-4"/></svg>"#;
        let fixed = normalize_dash_offsets(svg).expect("rewritten");
        assert!(
            fixed.contains(r#"stroke-dashoffset="119.000000""#),
            "{fixed}"
        );
        assert!(fixed.contains(r#"stroke-dashoffset="5""#));
        // Odd dash list: the period is twice the sum.
        assert!(
            fixed.contains(r#"stroke-dashoffset="16.000000""#),
            "{fixed}"
        );
        assert!(normalize_dash_offsets("<svg stroke-dashoffset=\"3\"/>").is_none());
        assert!(normalize_dash_offsets("<svg/>").is_none());
    }

    #[test]
    fn decodes_data_uris() {
        assert_eq!(
            decode_data_uri("data:text/plain;base64,SGVsbG8=").unwrap(),
            b"Hello"
        );
        assert_eq!(decode_data_uri("data:,a%20b").unwrap(), b"a b");
        assert!(decode_data_uri("data:nocomma").is_none());
    }

    #[test]
    fn decodes_svg_data_uri_image() {
        let res = Resources::new(None, ResourcePolicy::default(), false);
        let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='20'%3E%3C/svg%3E";
        let image = res.image(svg).expect("svg decodes");
        assert_eq!(image.size(), (30.0, 15.0));
        assert!(res.image("file:///nonexistent.png").is_none());
    }
}
