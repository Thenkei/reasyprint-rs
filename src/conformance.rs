//! PDF conformance: which standard the output claims, and how a failed claim
//! is reported.
//!
//! The PDF backend (krilla) writes the declarations a standard needs (XMP
//! identification, output intent, document flags) and validates what depends
//! on the input: fonts, glyph-to-text mappings, alternative texts, metadata.
//! A render that asks for a standard either satisfies that validator or
//! fails with [`Error::Conformance`] listing every
//! violation. It never returns a file that claims a standard and breaks it.
//!
//! One PDF/A level and PDF/UA-1 can be combined, which is exactly what the
//! backend supports: at most one validator per family.

use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;

use krilla::configure::{
    Accessibility, Archival, Configuration, ConfigurationBuilder, ValidationError,
};
use krilla::error::KrillaError;
use krilla::surface::Location;

use crate::dom::{Dom, NodeData, NodeId};
use crate::error::Error;
use crate::tagging::TagTrace;

/// A PDF/A (ISO 19005) conformance level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PdfA {
    /// PDF/A-1b: visual reproducibility, PDF 1.4, no transparency.
    A1b,
    /// PDF/A-1a: PDF/A-1b plus a tagged structure.
    A1a,
    /// PDF/A-2b: visual reproducibility, PDF 1.7, transparency allowed.
    A2b,
    /// PDF/A-2u: PDF/A-2b plus text that maps to Unicode.
    A2u,
    /// PDF/A-2a: PDF/A-2u plus a tagged structure.
    A2a,
    /// PDF/A-3b: PDF/A-2b allowing embedded files.
    A3b,
    /// PDF/A-3u: PDF/A-2u allowing embedded files.
    A3u,
    /// PDF/A-3a: PDF/A-2a allowing embedded files.
    A3a,
    /// PDF/A-4: based on PDF 2.0.
    A4,
}

impl PdfA {
    const ALL: [PdfA; 9] = [
        PdfA::A1b,
        PdfA::A1a,
        PdfA::A2b,
        PdfA::A2u,
        PdfA::A2a,
        PdfA::A3b,
        PdfA::A3u,
        PdfA::A3a,
        PdfA::A4,
    ];

    fn validator(self) -> Archival {
        match self {
            PdfA::A1b => Archival::A1_B,
            PdfA::A1a => Archival::A1_A,
            PdfA::A2b => Archival::A2_B,
            PdfA::A2u => Archival::A2_U,
            PdfA::A2a => Archival::A2_A,
            PdfA::A3b => Archival::A3_B,
            PdfA::A3u => Archival::A3_U,
            PdfA::A3a => Archival::A3_A,
            PdfA::A4 => Archival::A4,
        }
    }

    /// The "a" (accessible) levels require a tagged structure.
    fn requires_tagging(self) -> bool {
        matches!(self, PdfA::A1a | PdfA::A2a | PdfA::A3a)
    }

    /// The name of the level, such as `PDF/A-2b`.
    pub fn as_str(self) -> &'static str {
        self.validator().as_str()
    }
}

/// The standards a rendered document claims to conform to.
///
/// The default claims none: a plain PDF 1.7 file. Parse one from its usual
/// name, or combine a PDF/A level with PDF/UA-1:
///
/// ```
/// use reasyprint::{PdfA, PdfVariant};
///
/// let archival: PdfVariant = "pdf/a-2b".parse().unwrap();
/// assert_eq!(archival, PdfVariant::archival(PdfA::A2b));
/// let both: PdfVariant = "pdf/a-2a+pdf/ua-1".parse().unwrap();
/// assert_eq!(both, PdfVariant::archival(PdfA::A2a).with_ua1());
/// assert_eq!(both.to_string(), "PDF/A-2a + PDF/UA-1");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PdfVariant {
    /// The PDF/A level, for long-term archiving.
    pub archival: Option<PdfA>,
    /// PDF/UA-1 (ISO 14289-1), for accessibility.
    pub ua1: bool,
}

impl PdfVariant {
    /// A plain PDF that claims no standard.
    pub const PDF: PdfVariant = PdfVariant {
        archival: None,
        ua1: false,
    };

    /// PDF/UA-1 alone.
    pub const UA1: PdfVariant = PdfVariant {
        archival: None,
        ua1: true,
    };

    /// A PDF/A level alone.
    pub const fn archival(level: PdfA) -> PdfVariant {
        PdfVariant {
            archival: Some(level),
            ua1: false,
        }
    }

    /// The same variant, also claiming PDF/UA-1.
    pub const fn with_ua1(mut self) -> PdfVariant {
        self.ua1 = true;
        self
    }

    /// Whether the variant claims no standard at all.
    pub fn is_plain(self) -> bool {
        self == PdfVariant::PDF
    }

    /// Whether the claimed standards require a tagged structure.
    pub fn requires_tagging(self) -> bool {
        self.ua1 || self.archival.is_some_and(PdfA::requires_tagging)
    }

    /// Whether the renderer must check the document language itself:
    /// PDF/UA-1 requires it (ISO 14289-1 §7.2) but the backend only enforces
    /// it for the accessible PDF/A levels.
    pub(crate) fn needs_language_check(self) -> bool {
        self.ua1 && !self.archival.is_some_and(PdfA::requires_tagging)
    }

    /// The backend configuration for this variant. Fails when the standards
    /// cannot be combined (PDF/A-4 needs PDF 2.0, PDF/UA-1 stops at 1.7).
    pub(crate) fn configuration(self) -> Result<Configuration, Error> {
        let mut builder = ConfigurationBuilder::new();
        if let Some(level) = self.archival {
            builder = builder.with_archival_validator(level.validator());
        }
        if self.ua1 {
            builder = builder.with_accessibility_validator(Accessibility::UA1);
        }
        builder.finish().map_err(|_| Error::Conformance {
            variant: self.to_string(),
            violations: vec![
                "these standards cannot be combined: they require different PDF versions"
                    .to_string(),
            ],
        })
    }
}

impl fmt::Display for PdfVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.archival, self.ua1) {
            (None, false) => f.write_str("PDF"),
            (Some(level), false) => f.write_str(level.as_str()),
            (None, true) => f.write_str("PDF/UA-1"),
            (Some(level), true) => write!(f, "{} + PDF/UA-1", level.as_str()),
        }
    }
}

/// The reason a variant or date string could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError(String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

impl FromStr for PdfVariant {
    type Err = ParseError;

    /// Accepts `pdf`, a PDF/A level (`pdf/a-2b`, `pdfa-2b`, `a2b`), `pdf/ua-1`
    /// (`pdfua-1`, `ua1`), or both joined by `+` or `,`. Case, `/`, `-` and
    /// `_` are ignored.
    fn from_str(source: &str) -> Result<PdfVariant, ParseError> {
        let mut variant = PdfVariant::PDF;
        for part in source.split(['+', ',']) {
            let name: String = part
                .chars()
                .filter(|c| !matches!(c, '/' | '-' | '_') && !c.is_whitespace())
                .flat_map(char::to_lowercase)
                .collect();
            let short = name.strip_prefix("pdf").unwrap_or(&name);
            if short.is_empty() || short == "1.7" || short == "17" {
                continue;
            }
            if matches!(short, "ua1" | "ua") {
                variant.ua1 = true;
                continue;
            }
            let level = PdfA::ALL.into_iter().find(|level| {
                // `PDF/A-2b` compares as `a2b`.
                level
                    .as_str()
                    .strip_prefix("PDF/")
                    .is_some_and(|rest| rest.replace('-', "").eq_ignore_ascii_case(short))
            });
            match level {
                Some(level) if variant.archival.is_none() => variant.archival = Some(level),
                Some(_) => {
                    return Err(ParseError(format!(
                        "`{source}` names more than one PDF/A level"
                    )));
                }
                None => {
                    return Err(ParseError(format!(
                        "unknown PDF variant `{}`: expected pdf, pdf/ua-1, or one of {}",
                        part.trim(),
                        PdfA::ALL
                            .map(|level| level.as_str().to_ascii_lowercase())
                            .join(", ")
                    )));
                }
            }
        }
        Ok(variant)
    }
}

/// A calendar date and time for the document's creation date.
///
/// The renderer never reads the clock, so that the same input always gives
/// the same bytes: the caller supplies the date.
///
/// ```
/// use reasyprint::DateTime;
///
/// let date: DateTime = "2026-03-01T09:30:00+01:00".parse().unwrap();
/// assert_eq!((date.year, date.month, date.day), (2026, 3, 1));
/// assert_eq!(date.utc_offset_minutes, Some(60));
/// assert_eq!(DateTime::from_unix(86_400).to_string(), "1970-01-02T00:00:00Z");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DateTime {
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Offset from UTC in minutes; `None` when the time zone is unknown.
    pub utc_offset_minutes: Option<i16>,
}

impl DateTime {
    /// The UTC date and time at `seconds` after the Unix epoch. Dates outside
    /// the years 0 to 9999 are clamped.
    pub fn from_unix(seconds: i64) -> DateTime {
        let days = seconds.div_euclid(86_400);
        let time = seconds.rem_euclid(86_400);
        // Civil-from-days (Howard Hinnant's algorithm), exact over the
        // proleptic Gregorian calendar.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        DateTime {
            year: year.clamp(0, 9999) as u16,
            month: month as u8,
            day: day as u8,
            hour: (time / 3_600) as u8,
            minute: (time % 3_600 / 60) as u8,
            second: (time % 60) as u8,
            utc_offset_minutes: Some(0),
        }
    }

    pub(crate) fn to_krilla(self) -> krilla::metadata::DateTime {
        let mut date = krilla::metadata::DateTime::new(self.year)
            .month(self.month)
            .day(self.day)
            .hour(self.hour)
            .minute(self.minute)
            .second(self.second);
        if let Some(offset) = self.utc_offset_minutes {
            // The backend carries the sign on the hour and clamps it to ±23.
            date = date
                .utc_offset_hour((offset / 60) as i8)
                .utc_offset_minute((offset % 60).unsigned_abs() as u8);
        }
        date
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        match self.utc_offset_minutes {
            None => Ok(()),
            Some(0) => f.write_str("Z"),
            Some(offset) => write!(
                f,
                "{}{:02}:{:02}",
                if offset < 0 { '-' } else { '+' },
                offset.unsigned_abs() / 60,
                offset.unsigned_abs() % 60
            ),
        }
    }
}

impl FromStr for DateTime {
    type Err = ParseError;

    /// Parses the ISO 8601 profile HTML and Dublin Core metadata use:
    /// `YYYY-MM-DD`, optionally followed by `T` (or a space) and `hh:mm` or
    /// `hh:mm:ss` (fractions ignored), optionally followed by `Z` or
    /// `±hh:mm`.
    fn from_str(source: &str) -> Result<DateTime, ParseError> {
        let fail = || {
            ParseError(format!(
                "`{source}` is not a date (expected YYYY-MM-DD[Thh:mm[:ss][Z|±hh:mm]])"
            ))
        };
        let text = source.trim();
        let number = |text: &str, from: usize, len: usize| -> Option<u32> {
            let digits = text.get(from..from + len)?;
            digits
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| digits.parse().ok())
                .flatten()
        };
        let separator = |text: &str, at: usize, expected: &[u8]| {
            text.as_bytes()
                .get(at)
                .is_some_and(|b| expected.contains(b))
        };
        let (Some(year), Some(month), Some(day)) =
            (number(text, 0, 4), number(text, 5, 2), number(text, 8, 2))
        else {
            return Err(fail());
        };
        if !separator(text, 4, b"-") || !separator(text, 7, b"-") {
            return Err(fail());
        }
        let days_in_month = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
            2 => 28,
            _ => return Err(fail()),
        };
        if day == 0 || day > days_in_month {
            return Err(fail());
        }
        let mut date = DateTime {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: 0,
            minute: 0,
            second: 0,
            utc_offset_minutes: None,
        };
        let mut rest = &text[10..];
        if rest.is_empty() {
            return Ok(date);
        }
        if !separator(rest, 0, b"Tt ") || !separator(rest, 3, b":") {
            return Err(fail());
        }
        let (Some(hour), Some(minute)) = (number(rest, 1, 2), number(rest, 4, 2)) else {
            return Err(fail());
        };
        rest = &rest[6..];
        let mut second = 0;
        if separator(rest, 0, b":") {
            second = number(rest, 1, 2).ok_or_else(fail)?;
            rest = &rest[3..];
            if separator(rest, 0, b".,") {
                let digits = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
                rest = &rest[1 + digits..];
            }
        }
        if hour > 23 || minute > 59 || second > 59 {
            return Err(fail());
        }
        (date.hour, date.minute, date.second) = (hour as u8, minute as u8, second as u8);
        date.utc_offset_minutes = match rest.as_bytes().first() {
            None => None,
            Some(b'Z' | b'z') if rest.len() == 1 => Some(0),
            Some(sign @ (b'+' | b'-')) => {
                let hours = number(rest, 1, 2).ok_or_else(fail)?;
                // `+01:00` and the basic form `+0100` are both common.
                let minutes_at = if separator(rest, 3, b":") { 4 } else { 3 };
                let minutes = if rest.len() == 3 {
                    0
                } else {
                    number(rest, minutes_at, 2).ok_or_else(fail)?
                };
                if hours > 23 || minutes > 59 || rest.len() > minutes_at + 2 {
                    return Err(fail());
                }
                let total = (hours * 60 + minutes) as i16;
                Some(if *sign == b'-' { -total } else { total })
            }
            Some(_) => return Err(fail()),
        };
        Ok(date)
    }
}

/// The location handed to the backend for content generated by a DOM node,
/// so that a violation can name the element it comes from.
pub(crate) fn location(node: NodeId) -> Option<Location> {
    NonZeroU64::new(node as u64 + 1)
}

fn node_of(location: Option<Location>) -> Option<NodeId> {
    location.map(|l| (l.get() - 1) as NodeId)
}

/// Describes an element the way its author would look for it: the tag, its
/// `id` or classes, the attribute that identifies a resource, and where it
/// sits when nothing else tells it apart.
pub(crate) fn describe(dom: &Dom, node: NodeId) -> String {
    let element = match dom.nodes.get(node).map(|n| &n.data) {
        Some(NodeData::Element(_)) => Some(node),
        Some(NodeData::Text(_)) => dom.parent_element(node),
        _ => None,
    };
    let Some(node) = element else {
        return "the document".to_string();
    };
    let Some(el) = dom.element(node) else {
        return "the document".to_string();
    };
    let mut out = format!("<{}", el.tag);
    if let Some(id) = &el.id {
        out.push_str(&format!(" id=\"{id}\""));
    } else if !el.classes.is_empty() {
        out.push_str(&format!(" class=\"{}\"", el.classes.join(" ")));
    }
    for name in ["src", "href"] {
        if let Some(value) = el.attr(name) {
            out.push_str(&format!(" {name}=\"{}\"", abbreviate_url(value)));
        }
    }
    out.push('>');
    if el.id.is_none() {
        // Without an id, say where the element is: its position among the
        // element children of its parent, up to the nearest identified ancestor.
        let mut path = Vec::new();
        let mut current = node;
        while let Some(parent) = dom.parent_element(current) {
            let Some(parent_el) = dom.element(parent) else {
                break;
            };
            if matches!(parent_el.tag.as_str(), "html" | "body") {
                break;
            }
            path.push(match &parent_el.id {
                Some(id) => format!("{}#{id}", parent_el.tag),
                None => parent_el.tag.clone(),
            });
            if parent_el.id.is_some() || path.len() == 3 {
                break;
            }
            current = parent;
        }
        let index = dom.nodes[node].el_index;
        if path.is_empty() {
            out.push_str(&format!(" (element {index} of its parent)"));
        } else {
            path.reverse();
            out.push_str(&format!(" (element {index} in {})", path.join(" > ")));
        }
    }
    out
}

/// Shortens a URL to what identifies the resource: the media type of a
/// `data:` URI, the end of a long path.
fn abbreviate_url(url: &str) -> String {
    const KEEP: usize = 48;
    if url.len() >= 5 && url[..5].eq_ignore_ascii_case("data:") {
        let header = url.split([',', ';']).next().unwrap_or("data:");
        return format!("{header},…");
    }
    let count = url.chars().count();
    if count <= KEEP {
        return url.to_string();
    }
    let tail: String = url.chars().skip(count - KEEP).collect();
    format!("…{tail}")
}

/// The heading sequence rules of PDF/UA-1 (ISO 14289-1 §7.4.2), which the
/// backend does not check: when a document uses numbered headings, the first
/// is an `H1`, and going down a level never skips one (`H2` then `H4`).
/// Going back up, to any level, is allowed.
pub(crate) fn heading_violations(structure: &[TagTrace]) -> Vec<String> {
    let mut violations = Vec::new();
    let mut previous: Option<u16> = None;
    let headings = structure
        .iter()
        .flat_map(TagTrace::walk)
        .filter_map(|element| {
            let level = element.role.strip_prefix('H')?.parse::<u16>().ok()?;
            Some((level, element))
        });
    for (level, heading) in headings {
        let name = || {
            let text = heading.full_text();
            let text: String = text.chars().take(40).collect();
            match &heading.id {
                Some(id) => format!("<h{level}> #{id} \"{text}\""),
                None => format!("<h{level}> \"{text}\""),
            }
        };
        match previous {
            None if level != 1 => violations.push(format!(
                "the first heading is {}: PDF/UA-1 requires the first heading to be an h1",
                name()
            )),
            Some(before) if level > before + 1 => violations.push(format!(
                "{} follows an h{before}: PDF/UA-1 does not allow skipping a heading level",
                name()
            )),
            _ => {}
        }
        previous = Some(level);
    }
    violations
}

/// Turns a backend failure into the error a caller can act on.
///
/// `font_name` resolves a backend font to a family name; `extra` holds the
/// violations the renderer found itself.
pub(crate) fn failure(
    error: KrillaError,
    variant: PdfVariant,
    dom: Option<&Dom>,
    font_name: &dyn Fn(&krilla::text::Font) -> Option<String>,
    mut extra: Vec<String>,
) -> Error {
    let KrillaError::Validation(errors) = error else {
        return Error::Pdf(error.to_string());
    };
    let at = |location: Option<Location>| -> String {
        match (dom, node_of(location)) {
            (Some(dom), Some(node)) => format!(" in {}", describe(dom, node)),
            _ => String::new(),
        }
    };
    let font = |font: &krilla::text::Font| -> String {
        font_name(font).map_or_else(|| "a font".to_string(), |name| format!("font `{name}`"))
    };
    for (error, validators) in errors {
        let message = match &error {
            ValidationError::NoDocumentTitle => {
                "the document has no title: add a <title> element".to_string()
            }
            ValidationError::NoDocumentLanguage => {
                "the document language is unknown: add a lang attribute to <html>".to_string()
            }
            ValidationError::MissingDocumentDate => "the document has no creation date: set \
                 Options::creation_date (--creation-date) or add <meta name=\"dcterms.created\">"
                .to_string(),
            ValidationError::MissingAltText(location) => {
                let inline_svg = dom
                    .zip(node_of(*location))
                    .and_then(|(dom, node)| dom.element(node))
                    .is_some_and(|el| el.svg);
                format!(
                    "an image has no alternative text{}: {}",
                    at(*location),
                    if inline_svg {
                        "add an aria-label attribute or a <title> child \
                         (role=\"presentation\" marks it as decorative)"
                    } else {
                        "add an alt attribute (alt=\"\" marks it as decorative)"
                    }
                )
            }
            ValidationError::MissingAnnotationAltText(location) => {
                format!("a link has no text alternative{}", at(*location))
            }
            ValidationError::MissingHeadingTitle => "a heading has no text".to_string(),
            ValidationError::MissingDocumentOutline => {
                "the document has no outline (bookmarks)".to_string()
            }
            ValidationError::MissingTagging => "the document is not tagged".to_string(),
            ValidationError::ContainsNotDefGlyph(used, location, text) => {
                format!("{} has no glyph for {text:?}{}", font(used), at(*location))
            }
            ValidationError::NoCodepointMapping(used, glyph, location) => format!(
                "glyph {} of {} maps to no Unicode character{}",
                glyph.to_u32(),
                font(used),
                at(*location)
            ),
            ValidationError::InvalidCodepointMapping(used, _, c, location) => format!(
                "{} is asked to render U+{:04X}, which cannot be extracted as text{}",
                font(used),
                u32::from(*c),
                at(*location)
            ),
            ValidationError::UnicodePrivateArea(used, _, c, location) => format!(
                "U+{:04X} is a private-use character (rendered with {}){}: it has no \
                 meaning outside the font",
                u32::from(*c),
                font(used),
                at(*location)
            ),
            ValidationError::RestrictedLicense(used) => format!(
                "the license of {} restricts embedding (OS/2 fsType)",
                font(used)
            ),
            ValidationError::Transparency(location) => {
                format!("transparency is not allowed{}", at(*location))
            }
            ValidationError::ImageInterpolation(location) => {
                format!("an image asks for interpolation{}", at(*location))
            }
            ValidationError::ContainsPostScript(location) => format!(
                "a repeating, reflected or conic gradient needs a PostScript function, \
                 which is not allowed{}",
                at(*location)
            ),
            ValidationError::MissingCMYKProfile => {
                "a CMYK color is used and no CMYK ICC profile is available".to_string()
            }
            ValidationError::RequiresNewerPdfVersion(feature, location) => format!(
                "{feature:?} needs PDF {} or later{}",
                feature.minimum_pdf_version().as_str(),
                at(*location)
            ),
            other => format!("{other:?}"),
        };
        // With two standards, say which one the violation breaks.
        let message = if variant.archival.is_some() && variant.ua1 && validators.len() == 1 {
            let standard = match (validators.archival(), validators.accessibility()) {
                (Some(level), _) => level.as_str(),
                _ => "PDF/UA-1",
            };
            format!("{message} [{standard}]")
        } else {
            message
        };
        if !extra.contains(&message) {
            extra.push(message);
        }
    }
    Error::Conformance {
        variant: variant.to_string(),
        violations: extra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variant_names() {
        for (name, expected) in [
            ("pdf", PdfVariant::PDF),
            ("PDF/A-2b", PdfVariant::archival(PdfA::A2b)),
            ("pdfa-2u", PdfVariant::archival(PdfA::A2u)),
            ("a3b", PdfVariant::archival(PdfA::A3b)),
            ("pdf/a-1a", PdfVariant::archival(PdfA::A1a)),
            ("pdf/a-4", PdfVariant::archival(PdfA::A4)),
            ("pdf/ua-1", PdfVariant::UA1),
            ("UA1", PdfVariant::UA1),
            (
                "pdf/a-2a + pdf/ua-1",
                PdfVariant::archival(PdfA::A2a).with_ua1(),
            ),
            ("ua-1,a2b", PdfVariant::archival(PdfA::A2b).with_ua1()),
        ] {
            assert_eq!(name.parse::<PdfVariant>(), Ok(expected), "{name}");
        }
        assert!("pdf/a-9z".parse::<PdfVariant>().is_err());
        assert!("a2b+a3b".parse::<PdfVariant>().is_err());
        assert!("pdf/x-4".parse::<PdfVariant>().is_err());
    }

    #[test]
    fn variant_names_round_trip() {
        for level in PdfA::ALL {
            for variant in [
                PdfVariant::archival(level),
                PdfVariant::archival(level).with_ua1(),
            ] {
                assert_eq!(variant.to_string().parse::<PdfVariant>(), Ok(variant));
            }
        }
        assert_eq!(PdfVariant::UA1.to_string().parse(), Ok(PdfVariant::UA1));
        assert_eq!(PdfVariant::PDF.to_string().parse(), Ok(PdfVariant::PDF));
    }

    #[test]
    fn incompatible_standards_are_refused() {
        assert!(
            PdfVariant::archival(PdfA::A2a)
                .with_ua1()
                .configuration()
                .is_ok()
        );
        let error = PdfVariant::archival(PdfA::A4).with_ua1().configuration();
        assert!(matches!(error, Err(Error::Conformance { .. })));
    }

    #[test]
    fn parses_dates() {
        let date = |source: &str| source.parse::<DateTime>();
        assert_eq!(
            date("2026-03-01"),
            Ok(DateTime {
                year: 2026,
                month: 3,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
                utc_offset_minutes: None,
            })
        );
        assert_eq!(
            date("2026-03-01T09:30:15Z").unwrap().utc_offset_minutes,
            Some(0)
        );
        assert_eq!(date("2026-03-01 09:30").unwrap().minute, 30);
        assert_eq!(
            date("2026-03-01T09:30:15.250+02:00")
                .unwrap()
                .utc_offset_minutes,
            Some(120)
        );
        assert_eq!(
            date("2026-03-01T09:30:15-0330").unwrap().utc_offset_minutes,
            Some(-210)
        );
        assert_eq!(date("2024-02-29").unwrap().day, 29);
        for invalid in [
            "",
            "2026",
            "2026-13-01",
            "2026-02-30",
            "2025-02-29",
            "2026-03-01T25:00",
            "2026-03-01T09:30:15+99:00",
            "2026-03-01T09:30junk",
            "01/03/2026",
        ] {
            assert!(date(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn converts_unix_time() {
        assert_eq!(DateTime::from_unix(0).to_string(), "1970-01-01T00:00:00Z");
        assert_eq!(
            DateTime::from_unix(951_782_400).to_string(),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            DateTime::from_unix(1_794_657_845).to_string(),
            "2026-11-14T12:04:05Z"
        );
        assert_eq!(DateTime::from_unix(-1).to_string(), "1969-12-31T23:59:59Z");
        let round_trip: DateTime = DateTime::from_unix(1_794_657_845)
            .to_string()
            .parse()
            .unwrap();
        assert_eq!(round_trip, DateTime::from_unix(1_794_657_845));
    }

    #[test]
    fn describes_elements_for_violations() {
        let dom = Dom::parse(
            "<html><body><div id=main><p>a</p><p class='x y'><img src=chart.png></p></div>\
             <img id=logo src=logo.png></body></html>",
        );
        let img = (0..dom.nodes.len())
            .filter(|&n| dom.element(n).is_some_and(|el| el.tag == "img"))
            .collect::<Vec<_>>();
        assert_eq!(
            describe(&dom, img[0]),
            "<img src=\"chart.png\"> (element 1 in div#main > p)"
        );
        assert_eq!(describe(&dom, img[1]), "<img id=\"logo\" src=\"logo.png\">");
        assert_eq!(
            abbreviate_url("data:image/png;base64,AAAA"),
            "data:image/png,…"
        );
        assert_eq!(
            abbreviate_url("file:///srv/templates/reports/2026/assets/images/logo-wide.png"),
            "…mplates/reports/2026/assets/images/logo-wide.png"
        );
    }
}
