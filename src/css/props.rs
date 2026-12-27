//! Applies declarations to a computed [`Style`]: longhands, shorthands,
//! CSS-wide keywords and `var()` substitution.

use std::rc::Rc;

use super::grid;
use super::math::{self, Math};
use super::syntax::{self, Tok};
use super::values::{self, Units};
use crate::diag;
use crate::style::*;

/// Applies one declaration. Returns `false` when the property is unknown or
/// the value is invalid, in which case the declaration is dropped.
pub fn apply(
    style: &mut Style,
    parent: &Style,
    root_font_size: f32,
    name: &str,
    value: &[Tok],
) -> bool {
    let value = syntax::trim(value);
    if value.is_empty() {
        return false;
    }
    if let [Tok::Ident(keyword)] = value {
        match keyword.to_ascii_lowercase().as_str() {
            "inherit" => return copy_property(style, parent, name),
            "initial" => return copy_property(style, &Style::default(), name),
            "unset" | "revert" => {
                let source = if is_inherited(name) {
                    parent.clone()
                } else {
                    Style::default()
                };
                return copy_property(style, &source, name);
            }
            _ => {}
        }
    }
    let em = if name == "font-size" || name == "font" {
        parent.font_size
    } else {
        style.font_size
    };
    let units = Units {
        em,
        rem: root_font_size,
    };
    // Math functions are folded into plain tokens here, where font-relative
    // units are known, so that the parsers below never meet one (except a
    // length-percentage sum, see `math::fold`). The `font` shorthand
    // evaluates its own: the `em` of its line-height is the size it sets.
    if name == "font" {
        return apply_value(style, parent, units, name, value).is_some();
    }
    let Some(value) = math::fold(value, units, is_non_negative(name)) else {
        return false;
    };
    apply_value(style, parent, units, name, &value).is_some()
}

/// Properties that only take non-negative lengths and numbers. A math
/// function computing to less than zero is clamped there, where the same
/// value written literally would invalidate the declaration.
fn is_non_negative(name: &str) -> bool {
    name.starts_with("padding")
        || name.starts_with("border")
        || matches!(
            name,
            "width"
                | "height"
                | "min-width"
                | "min-height"
                | "max-width"
                | "max-height"
                | "font-size"
                | "line-height"
                | "flex"
                | "flex-basis"
                | "flex-grow"
                | "flex-shrink"
                | "gap"
                | "grid-gap"
                | "row-gap"
                | "column-gap"
        )
}

/// Replaces `var()` references using the custom properties in scope.
/// Returns `None` when a reference cannot be resolved (the declaration is then
/// invalid at computed-value time).
pub fn substitute_vars(value: &[Tok], style: &Style, depth: u32) -> Option<Vec<Tok>> {
    if depth > 16 {
        return None;
    }
    let mut out = Vec::with_capacity(value.len());
    for tok in value {
        match tok {
            Tok::Function(name, args) if name == "var" => {
                let args = syntax::trim(args);
                let key = args.first()?.as_ident()?;
                let fallback = args
                    .iter()
                    .position(|t| *t == Tok::Comma)
                    .map(|i| &args[i + 1..]);
                match style.custom.get(key) {
                    Some(replacement) => {
                        out.extend(substitute_vars(replacement, style, depth + 1)?);
                    }
                    None => out.extend(substitute_vars(fallback?, style, depth + 1)?),
                }
            }
            Tok::Function(name, args) => {
                out.push(Tok::Function(
                    name.clone(),
                    substitute_vars(args, style, depth)?,
                ));
            }
            Tok::Block(open, inner) => {
                out.push(Tok::Block(*open, substitute_vars(inner, style, depth)?));
            }
            other => out.push(other.clone()),
        }
    }
    Some(out)
}

pub fn contains_var(value: &[Tok]) -> bool {
    value.iter().any(|tok| match tok {
        Tok::Function(name, args) => name == "var" || contains_var(args),
        Tok::Block(_, inner) => contains_var(inner),
        _ => false,
    })
}

fn is_inherited(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "font"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-align"
            | "text-transform"
            | "text-indent"
            | "white-space"
            | "overflow-wrap"
            | "word-wrap"
            | "hyphens"
            | "hyphenate-character"
            | "hyphenate-limit-chars"
            | "direction"
            | "font-variant-numeric"
            | "list-style"
            | "list-style-type"
            | "orphans"
            | "widows"
            | "border-collapse"
            | "border-spacing"
            | "visibility"
            | "page"
    )
}

macro_rules! copy_fields {
    ($name:expr, $dst:expr, $src:expr, { $($($prop:literal)|+ => [$($field:ident),+ $(,)?];)* }) => {
        match $name {
            $($($prop)|+ => { $($dst.$field = $src.$field.clone();)+ true })*
            _ => false,
        }
    };
}

/// Copies the computed value of `name` (longhand or shorthand) from `source`.
fn copy_property(style: &mut Style, source: &Style, name: &str) -> bool {
    let edge = |suffix: &str| -> Option<usize> {
        Some(match suffix {
            "top" => TOP,
            "right" => RIGHT,
            "bottom" => BOTTOM,
            "left" => LEFT,
            _ => return None,
        })
    };
    if let Some(e) = name.strip_prefix("margin-").and_then(edge) {
        style.margin[e] = source.margin[e];
        return true;
    }
    if let Some(e) = name.strip_prefix("padding-").and_then(edge) {
        style.padding[e] = source.padding[e];
        return true;
    }
    if let Some(e) = edge(name) {
        style.inset[e] = source.inset[e];
        return true;
    }
    if let Some(rest) = name.strip_prefix("border-") {
        for (suffix, which) in [("-width", 0), ("-style", 1), ("-color", 2)] {
            if let Some(e) = rest.strip_suffix(suffix).and_then(edge) {
                match which {
                    0 => style.border_width[e] = source.border_width[e],
                    1 => style.border_style[e] = source.border_style[e],
                    _ => style.border_color[e] = source.border_color[e],
                }
                return true;
            }
        }
        if let Some(e) = edge(rest) {
            style.border_width[e] = source.border_width[e];
            style.border_style[e] = source.border_style[e];
            style.border_color[e] = source.border_color[e];
            return true;
        }
    }
    if grid::copy(style, source, name) {
        return true;
    }
    copy_fields!(name, style, source, {
        "color" => [color];
        "font-family" => [font_family];
        "font-size" => [font_size];
        "font-weight" => [font_weight];
        "font-style" => [font_style];
        "font" => [font_family, font_size, font_weight, font_style, line_height];
        "line-height" => [line_height];
        "letter-spacing" => [letter_spacing];
        "word-spacing" => [word_spacing];
        "text-align" => [text_align];
        "text-transform" => [text_transform];
        "text-indent" => [text_indent];
        "white-space" => [white_space];
        "overflow-wrap" | "word-wrap" => [overflow_wrap];
        "hyphens" => [hyphens];
        "hyphenate-character" => [hyphenate_character];
        "hyphenate-limit-chars" => [hyphenate_limit_chars];
        "direction" => [direction];
        "font-variant-numeric" => [tabular_nums];
        "list-style" | "list-style-type" => [list_style_type];
        "orphans" => [orphans];
        "widows" => [widows];
        "border-collapse" => [border_collapse];
        "border-spacing" => [border_spacing];
        "visibility" => [visible];
        "text-decoration" | "text-decoration-line" => [underline, line_through];
        "page" => [page];
        "display" => [display];
        "position" => [position, running];
        "float" => [float];
        "inset" => [inset];
        "width" => [width];
        "height" => [height];
        "min-width" => [min_width];
        "min-height" => [min_height];
        "max-width" => [max_width];
        "max-height" => [max_height];
        "box-sizing" => [box_sizing];
        "column-count" => [column_count];
        "column-width" => [column_width];
        "columns" => [column_count, column_width];
        "column-rule" => [column_rule_width, column_rule_style, column_rule_color];
        "column-rule-width" => [column_rule_width];
        "column-rule-style" => [column_rule_style];
        "column-rule-color" => [column_rule_color];
        "column-fill" => [column_fill];
        "column-span" => [column_span_all];
        "margin" => [margin];
        "padding" => [padding];
        "border" => [border_width, border_style, border_color];
        "border-width" => [border_width];
        "border-style" => [border_style];
        "border-color" => [border_color];
        "border-radius" => [border_radius];
        "background" => [background_color, background_image, background_position, background_size, background_repeat];
        "background-color" => [background_color];
        "background-image" => [background_image];
        "background-position" => [background_position];
        "background-size" => [background_size];
        "background-repeat" => [background_repeat];
        "vertical-align" => [vertical_align];
        "unicode-bidi" => [unicode_bidi];
        "opacity" => [opacity];
        "overflow" | "overflow-x" | "overflow-y" => [overflow, overflow_axes];
        "transform" => [transform];
        "transform-origin" => [transform_origin];
        "box-shadow" => [box_shadow];
        "flex-direction" => [flex_direction, flex_reverse];
        "flex-wrap" => [flex_wrap];
        "flex-flow" => [flex_direction, flex_reverse, flex_wrap];
        "flex-grow" => [flex_grow];
        "flex-shrink" => [flex_shrink];
        "flex-basis" => [flex_basis];
        "flex" => [flex_grow, flex_shrink, flex_basis];
        "order" => [order];
        "align-items" => [align_items];
        "align-self" => [align_self];
        "justify-content" => [justify_content, justify_anchor];
        "align-content" => [align_content];
        "place-content" => [align_content, justify_content, justify_anchor];
        "justify-items" => [justify_items];
        "justify-self" => [justify_self];
        "place-items" => [align_items, justify_items];
        "place-self" => [align_self, justify_self];
        "gap" | "grid-gap" | "column-gap" | "grid-column-gap" => [gap, column_gap_normal];
        "row-gap" | "grid-row-gap" => [gap];
        "table-layout" => [table_layout_fixed];
        "break-before" | "page-break-before" => [break_before];
        "break-after" | "page-break-after" => [break_after];
        "break-inside" | "page-break-inside" => [break_inside];
        "content" => [content];
        "counter-reset" => [counter_reset];
        "counter-increment" => [counter_increment];
        "counter-set" => [counter_set];
        "string-set" => [string_set];
        "bookmark-level" => [bookmark_level];
    })
}

/// Splits a value into whitespace-separated items.
fn words(value: &[Tok]) -> Vec<&Tok> {
    value.iter().filter(|t| **t != Tok::Whitespace).collect()
}

fn keyword(value: &[Tok]) -> Option<String> {
    match value {
        [Tok::Ident(s)] => Some(s.to_ascii_lowercase()),
        _ => None,
    }
}

fn single(value: &[Tok]) -> Option<&Tok> {
    match value {
        [tok] => Some(tok),
        _ => None,
    }
}

/// Expands the 1-to-4 value box shorthand into `[top, right, bottom, left]`.
fn four<T: Copy>(items: &[T]) -> Option<[T; 4]> {
    Some(match items {
        [a] => [*a; 4],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => return None,
    })
}

fn edge_index(name: &str) -> Option<usize> {
    Some(match name {
        "top" => TOP,
        "right" => RIGHT,
        "bottom" => BOTTOM,
        "left" => LEFT,
        _ => return None,
    })
}

fn border_width(tok: &Tok, units: Units) -> Option<f32> {
    match tok {
        Tok::Ident(s) => Some(match s.to_ascii_lowercase().as_str() {
            "thin" => PX,
            "medium" => 3.0 * PX,
            "thick" => 5.0 * PX,
            _ => return None,
        }),
        _ => values::length(tok, units).filter(|v| *v >= 0.0),
    }
}

fn border_style(tok: &Tok) -> Option<BorderStyle> {
    Some(match tok.as_ident()?.to_ascii_lowercase().as_str() {
        "none" => BorderStyle::None,
        "hidden" => BorderStyle::Hidden,
        "solid" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        // 3D styles degrade to a flat line.
        "groove" | "ridge" | "inset" | "outset" => BorderStyle::Solid,
        _ => return None,
    })
}

/// Parses `<width> || <style> || <color>` for the `border` shorthands.
fn border_triplet(value: &[Tok], units: Units) -> Option<(f32, BorderStyle, Option<Color>)> {
    let mut width = 3.0 * PX;
    let mut style = BorderStyle::None;
    let mut color = None;
    for tok in words(value) {
        if let Some(s) = border_style(tok) {
            style = s;
        } else if let Some(w) = border_width(tok, units) {
            width = w;
        } else {
            color = values::color(tok)?;
        }
    }
    Some((width, style, color))
}

fn overflow_axis(tok: &Tok) -> Option<OverflowAxis> {
    Some(match tok.as_ident()?.to_ascii_lowercase().as_str() {
        "visible" => OverflowAxis::Visible,
        // A page cannot scroll: scrollable overflow is clipped like `hidden`.
        "hidden" | "scroll" | "auto" => OverflowAxis::Hidden,
        "clip" => OverflowAxis::Clip,
        _ => return None,
    })
}

/// An angle in radians; unitless zero is accepted.
fn angle(tok: &Tok) -> Option<f32> {
    use std::f32::consts::PI;
    match tok {
        Tok::Dimension(v, unit) => Some(match unit.as_str() {
            "deg" => v * PI / 180.0,
            "rad" => *v,
            "grad" => v * PI / 200.0,
            "turn" => v * 2.0 * PI,
            _ => return None,
        }),
        Tok::Number(v) if *v == 0.0 => Some(0.0),
        _ => None,
    }
}

/// A scale factor: `<number> | <percentage>`.
fn scale_factor(tok: &Tok) -> Option<f32> {
    match tok {
        Tok::Number(v) => Some(*v),
        Tok::Percentage(p) => Some(p / 100.0),
        _ => None,
    }
}

/// One 2D transform function (CSS Transforms 1 §11).
fn transform_function(name: &str, args: &[Tok], units: Units) -> Option<TransformFn> {
    let args: Vec<&Tok> = args
        .iter()
        .filter(|t| !matches!(t, Tok::Whitespace | Tok::Comma))
        .collect();
    let len = |tok: &Tok| values::length_pct(tok, units);
    Some(match (name, args.as_slice()) {
        ("translate" | "translatex", [x]) => TransformFn::Translate(len(x)?, Len::ZERO),
        ("translate", [x, y]) => TransformFn::Translate(len(x)?, len(y)?),
        ("translatey", [y]) => TransformFn::Translate(Len::ZERO, len(y)?),
        ("scale", [s]) => TransformFn::Scale(scale_factor(s)?, scale_factor(s)?),
        ("scale", [x, y]) => TransformFn::Scale(scale_factor(x)?, scale_factor(y)?),
        ("scalex", [x]) => TransformFn::Scale(scale_factor(x)?, 1.0),
        ("scaley", [y]) => TransformFn::Scale(1.0, scale_factor(y)?),
        // A rotation about the z axis is the 2D rotation.
        ("rotate" | "rotatez", [a]) => TransformFn::Rotate(angle(a)?),
        ("skew" | "skewx", [x]) => TransformFn::Skew(angle(x)?, 0.0),
        ("skew", [x, y]) => TransformFn::Skew(angle(x)?, angle(y)?),
        ("skewy", [y]) => TransformFn::Skew(0.0, angle(y)?),
        ("matrix", [a, b, c, d, e, f]) => TransformFn::Matrix([
            values::number(a)?,
            values::number(b)?,
            values::number(c)?,
            values::number(d)?,
            // The translation is in CSS pixels.
            values::number(e)? * PX,
            values::number(f)? * PX,
        ]),
        _ => return None,
    })
}

/// `none | <transform-function>+`.
fn transform_list(value: &[Tok], units: Units) -> Option<Option<TransformList>> {
    if keyword(value).as_deref() == Some("none") {
        return Some(None);
    }
    let mut functions = Vec::new();
    for tok in words(value) {
        let Tok::Function(name, args) = tok else {
            return None;
        };
        if matches!(
            name.as_str(),
            "matrix3d"
                | "translate3d"
                | "translatez"
                | "scale3d"
                | "scalez"
                | "rotate3d"
                | "rotatex"
                | "rotatey"
                | "perspective"
        ) {
            diag::warn("3D transform functions are not supported");
            return None;
        }
        functions.push(transform_function(name, args, units)?);
    }
    (!functions.is_empty()).then(|| Some(functions.into()))
}

/// `transform-origin`: one or two positions. A third value, the z offset,
/// has no effect on 2D transforms.
fn transform_origin(value: &[Tok], units: Units) -> Option<(Len, Len)> {
    /// A position and the axis its keyword names; `center` and lengths fit either.
    enum Position {
        X(Len),
        Y(Len),
        Either(Len),
    }
    let position = |tok: &Tok| -> Option<Position> {
        Some(match tok {
            Tok::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "left" => Position::X(Len::Pct(0.0)),
                "right" => Position::X(Len::Pct(1.0)),
                "top" => Position::Y(Len::Pct(0.0)),
                "bottom" => Position::Y(Len::Pct(1.0)),
                "center" => Position::Either(Len::Pct(0.5)),
                _ => return None,
            },
            tok => Position::Either(values::length_pct(tok, units)?),
        })
    };
    let center = Len::Pct(0.5);
    let items = words(value);
    let (first, second) = match items.as_slice() {
        [one] => (position(one)?, None),
        [x, y] => (position(x)?, Some(position(y)?)),
        [x, y, z] => {
            values::length(z, units)?;
            (position(x)?, Some(position(y)?))
        }
        _ => return None,
    };
    Some(match (first, second) {
        (Position::X(x) | Position::Either(x), None) => (x, center),
        (Position::Y(y), None) => (center, y),
        (Position::X(x) | Position::Either(x), Some(Position::Y(y) | Position::Either(y))) => {
            (x, y)
        }
        // Keywords may come in either order: `top left`.
        (Position::Y(y), Some(Position::X(x) | Position::Either(x))) => (x, y),
        _ => return None,
    })
}

/// `none | <shadow>#`, each shadow being `inset? && <length>{2,4} && <color>?`.
fn box_shadows(value: &[Tok], units: Units) -> Option<Option<ShadowList>> {
    if keyword(value).as_deref() == Some("none") {
        return Some(None);
    }
    let mut shadows = Vec::new();
    for part in syntax::split_commas(value) {
        let mut shadow = Shadow {
            inset: false,
            dx: 0.0,
            dy: 0.0,
            blur: 0.0,
            spread: 0.0,
            color: None,
        };
        let mut lengths = Vec::new();
        let mut has_color = false;
        for tok in words(part) {
            if tok
                .as_ident()
                .is_some_and(|s| s.eq_ignore_ascii_case("inset"))
            {
                if shadow.inset {
                    return None;
                }
                shadow.inset = true;
            } else if let Some(length) = values::length(tok, units) {
                lengths.push(length);
            } else if let (Some(color), false) = (values::color(tok), has_color) {
                shadow.color = color;
                has_color = true;
            } else {
                return None;
            }
        }
        match lengths.as_slice() {
            [dx, dy] => (shadow.dx, shadow.dy) = (*dx, *dy),
            [dx, dy, blur] => (shadow.dx, shadow.dy, shadow.blur) = (*dx, *dy, *blur),
            [dx, dy, blur, spread] => {
                (shadow.dx, shadow.dy, shadow.blur, shadow.spread) = (*dx, *dy, *blur, *spread)
            }
            _ => return None,
        }
        // A negative blur radius is invalid (CSS Backgrounds 3 §6.1).
        if shadow.blur < 0.0 {
            return None;
        }
        shadows.push(shadow);
    }
    Some(Some(shadows.into()))
}

fn font_weight(tok: &Tok, parent: u16) -> Option<u16> {
    match tok {
        Tok::Number(v) if (1.0..=1000.0).contains(v) => Some(*v as u16),
        Tok::Ident(s) => Some(match s.to_ascii_lowercase().as_str() {
            "normal" => 400,
            "bold" => 700,
            "bolder" => match parent {
                0..=349 => 400,
                350..=549 => 700,
                _ => 900,
            },
            "lighter" => match parent {
                0..=549 => 100,
                550..=749 => 400,
                _ => 700,
            },
            _ => return None,
        }),
        _ => None,
    }
}

fn font_size(tok: &Tok, parent: &Style, units: Units) -> Option<f32> {
    match tok {
        Tok::Percentage(p) => Some(parent.font_size * p / 100.0),
        // Percentages in a math function refer to the parent's font size too.
        Tok::Function(..) => match math::evaluate(tok, units)? {
            Math::Length(len) => len.resolve(parent.font_size).map(|v| v.max(0.0)),
            Math::Number(_) => None,
        },
        Tok::Ident(s) => Some(match s.to_ascii_lowercase().as_str() {
            "xx-small" => 9.0 * PX,
            "x-small" => 10.0 * PX,
            "small" => 13.0 * PX,
            "medium" => 16.0 * PX,
            "large" => 18.0 * PX,
            "x-large" => 24.0 * PX,
            "xx-large" => 32.0 * PX,
            "smaller" => parent.font_size / 1.2,
            "larger" => parent.font_size * 1.2,
            _ => return None,
        }),
        _ => values::length(tok, units).filter(|v| *v >= 0.0),
    }
}

fn line_height(tok: &Tok, font_size: f32, units: Units) -> Option<LineHeight> {
    match tok {
        Tok::Ident(s) if s.eq_ignore_ascii_case("normal") => Some(LineHeight::Normal),
        Tok::Number(v) if *v >= 0.0 => Some(LineHeight::Number(*v)),
        Tok::Percentage(p) => Some(LineHeight::Length(font_size * p / 100.0)),
        Tok::Function(..) => {
            let own = Units {
                em: font_size,
                rem: units.rem,
            };
            Some(match math::evaluate(tok, own)? {
                Math::Number(v) => LineHeight::Number(v.max(0.0)),
                Math::Length(len) => LineHeight::Length(len.resolve(font_size)?.max(0.0)),
            })
        }
        _ => values::length(
            tok,
            Units {
                em: font_size,
                rem: units.rem,
            },
        )
        .map(LineHeight::Length),
    }
}

fn font_family(value: &[Tok]) -> Option<Vec<String>> {
    let mut families = Vec::new();
    for part in syntax::split_commas(value) {
        let name = match part {
            [Tok::Str(s)] => s.clone(),
            parts => {
                let idents: Option<Vec<&str>> = parts
                    .iter()
                    .filter(|t| **t != Tok::Whitespace)
                    .map(Tok::as_ident)
                    .collect();
                idents?.join(" ")
            }
        };
        if name.is_empty() {
            return None;
        }
        families.push(name.to_lowercase());
    }
    (!families.is_empty()).then_some(families)
}

fn font_shorthand(style: &mut Style, parent: &Style, units: Units, value: &[Tok]) -> Option<()> {
    let mut i = 0;
    let mut weight = 400;
    let mut italic = FontStyle::Normal;
    // Optional style / variant / weight / stretch, in any order.
    let size = loop {
        let tok = value.get(i)?;
        if *tok == Tok::Whitespace {
            i += 1;
            continue;
        }
        if let Tok::Ident(word) = tok {
            match word.to_ascii_lowercase().as_str() {
                "italic" | "oblique" => {
                    italic = FontStyle::Italic;
                    i += 1;
                    continue;
                }
                "normal" | "small-caps" | "condensed" | "expanded" | "semi-condensed"
                | "semi-expanded" | "extra-condensed" | "extra-expanded" | "ultra-condensed"
                | "ultra-expanded" => {
                    i += 1;
                    continue;
                }
                "bold" | "bolder" | "lighter" => {
                    weight = font_weight(tok, parent.font_weight)?;
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        // A bare number here is a weight; the size always carries a unit.
        if let Tok::Number(v) = tok
            && *v != 0.0
        {
            weight = font_weight(tok, parent.font_weight)?;
            i += 1;
            continue;
        }
        break font_size(tok, parent, units)?;
    };
    i += 1;
    let mut lh = LineHeight::Normal;
    if value.get(i) == Some(&Tok::Delim('/')) {
        lh = line_height(value.get(i + 1)?, size, units)?;
        i += 2;
    }
    let families = font_family(syntax::trim(value.get(i..)?))?;
    style.font_style = italic;
    style.font_weight = weight;
    style.font_size = size;
    style.line_height = lh;
    style.font_family = Rc::new(families);
    Some(())
}

fn display(name: &str) -> Option<Display> {
    Some(match name {
        "none" => Display::None,
        "block" | "flow-root" => Display::Block,
        "inline" => Display::Inline,
        "inline-block" => Display::InlineBlock,
        "list-item" => Display::ListItem,
        "flex" => Display::Flex,
        "inline-flex" => Display::InlineFlex,
        "table" | "inline-table" => Display::Table,
        "table-row-group" => Display::TableRowGroup,
        "table-header-group" => Display::TableHeaderGroup,
        "table-footer-group" => Display::TableFooterGroup,
        "table-row" => Display::TableRow,
        "table-cell" => Display::TableCell,
        "table-column" => Display::TableColumn,
        "table-column-group" => Display::TableColumnGroup,
        "table-caption" => Display::TableCaption,
        "contents" => Display::Contents,
        "grid" => Display::Grid,
        "inline-grid" => Display::InlineGrid,
        _ => return None,
    })
}

fn break_value(name: &str) -> Option<Break> {
    Some(match name {
        "auto" => Break::Auto,
        "avoid" | "avoid-page" => Break::Avoid,
        "avoid-column" => Break::AvoidColumn,
        "page" | "always" | "all" => Break::Page,
        "left" | "right" | "recto" | "verso" => {
            diag::warn("breaks to a left or right page are treated as plain page breaks");
            Break::Page
        }
        "column" => Break::Column,
        _ => return None,
    })
}

fn flex_direction(name: &str) -> Option<(FlexDirection, bool)> {
    Some(match name {
        "row" => (FlexDirection::Row, false),
        "row-reverse" => (FlexDirection::Row, true),
        "column" => (FlexDirection::Column, false),
        "column-reverse" => (FlexDirection::Column, true),
        _ => return None,
    })
}

fn flex_wrap(name: &str) -> Option<FlexWrap> {
    Some(match name {
        "nowrap" => FlexWrap::NoWrap,
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        _ => return None,
    })
}

fn align_content(name: &str) -> Option<AlignContent> {
    Some(match name {
        "normal" => AlignContent::Normal,
        "stretch" => AlignContent::Stretch,
        // Baseline content alignment falls back to `start`.
        "flex-start" | "start" | "baseline" | "first" | "last" => AlignContent::Start,
        "flex-end" | "end" => AlignContent::End,
        "center" => AlignContent::Center,
        "space-between" => AlignContent::SpaceBetween,
        "space-around" => AlignContent::SpaceAround,
        "space-evenly" => AlignContent::SpaceEvenly,
        _ => return None,
    })
}

/// `column-count`: `auto` or a positive integer.
fn column_count(tok: &Tok) -> Option<Option<u32>> {
    if tok.is_ident("auto") {
        return Some(None);
    }
    values::integer(tok)
        .filter(|count| *count >= 1)
        .map(|count| Some(count as u32))
}

/// `column-width`: `auto` or a positive length.
fn column_width(tok: &Tok, units: Units) -> Option<Option<f32>> {
    if tok.is_ident("auto") {
        return Some(None);
    }
    values::length(tok, units).filter(|w| *w > 0.0).map(Some)
}

fn align(name: &str) -> Option<Align> {
    Some(match name {
        "auto" | "normal" => Align::Auto,
        "stretch" => Align::Stretch,
        "flex-start" | "start" | "self-start" => Align::Start,
        "flex-end" | "end" | "self-end" => Align::End,
        "center" => Align::Center,
        "baseline" | "first" | "last" => Align::Baseline,
        _ => return None,
    })
}

/// A `justify-self` or `justify-items` keyword: those of `align-self`, plus
/// the physical `left` and `right`.
fn justify_self(name: &str) -> Option<Align> {
    match name {
        "left" => Some(Align::Left),
        "right" => Some(Align::Right),
        other => align(other),
    }
}

/// What the `start` or `end` of a `justify-content` keyword is relative to.
fn justify_anchor(name: &str) -> JustifyAnchor {
    match name {
        "start" | "end" => JustifyAnchor::Inline,
        "left" | "right" => JustifyAnchor::Physical,
        _ => JustifyAnchor::Flex,
    }
}

fn content_distribution(name: &str) -> Option<Justify> {
    Some(match name {
        "normal" | "stretch" => Justify::Normal,
        "flex-start" | "start" | "left" => Justify::Start,
        "flex-end" | "end" | "right" => Justify::End,
        "center" => Justify::Center,
        "space-between" => Justify::SpaceBetween,
        "space-around" => Justify::SpaceAround,
        "space-evenly" => Justify::SpaceEvenly,
        _ => return None,
    })
}

fn bg_position(value: &[Tok], units: Units) -> Option<(BgPosition, BgPosition)> {
    let mut x: Option<BgPosition> = None;
    let mut y: Option<BgPosition> = None;
    let fraction = |f| BgPosition {
        fraction: f,
        offset: 0.0,
    };
    for tok in words(value) {
        match tok {
            Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "left" => x = Some(fraction(0.0)),
                "right" => x = Some(fraction(1.0)),
                "top" => y = Some(fraction(0.0)),
                "bottom" => y = Some(fraction(1.0)),
                "center" => {
                    if x.is_none() {
                        x = Some(fraction(0.5));
                    } else {
                        y = Some(fraction(0.5));
                    }
                }
                _ => return None,
            },
            _ => {
                let pos = match values::length_pct(tok, units)? {
                    Len::Pct(p) => fraction(p),
                    Len::Abs(v) => BgPosition {
                        fraction: 0.0,
                        offset: v,
                    },
                    // `calc(100% - 10pt)`: the same fraction-plus-offset model.
                    Len::Calc { abs, pct } => BgPosition {
                        fraction: pct,
                        offset: abs,
                    },
                    Len::Expr(_) => {
                        crate::diag::warn(
                            "background-position: min(), max() and clamp() comparing a \
                             percentage with a length are not supported; the declaration \
                             is ignored",
                        );
                        return None;
                    }
                    Len::Auto => return None,
                };
                if x.is_none() {
                    x = Some(pos);
                } else {
                    y = Some(pos);
                }
            }
        }
    }
    if x.is_none() && y.is_none() {
        return None;
    }
    Some((x.unwrap_or(fraction(0.5)), y.unwrap_or(fraction(0.5))))
}

fn bg_size(value: &[Tok], units: Units) -> Option<BgSize> {
    let parts = words(value);
    if let [Tok::Ident(word)] = parts.as_slice() {
        match word.to_ascii_lowercase().as_str() {
            "cover" => return Some(BgSize::Cover),
            "contain" => return Some(BgSize::Contain),
            _ => {}
        }
    }
    let lens: Option<Vec<Len>> = parts
        .iter()
        .map(|tok| values::length_pct_auto(tok, units))
        .collect();
    match lens?.as_slice() {
        [Len::Auto] | [Len::Auto, Len::Auto] => Some(BgSize::Auto),
        [w] => Some(BgSize::Explicit(*w, Len::Auto)),
        [w, h] => Some(BgSize::Explicit(*w, *h)),
        _ => None,
    }
}

fn background_shorthand(style: &mut Style, units: Units, value: &[Tok]) -> Option<()> {
    let layers = syntax::split_commas(value);
    if layers.len() > 1 {
        diag::warn("multiple background layers are not supported; using the last one");
    }
    let layer = *layers.last()?;
    let initial = Style::default();
    style.background_color = initial.background_color;
    style.background_image = None;
    style.background_position = initial.background_position;
    style.background_size = initial.background_size;
    style.background_repeat = true;

    let (before_slash, after_slash) = match layer.iter().position(|t| *t == Tok::Delim('/')) {
        Some(i) => (&layer[..i], Some(&layer[i + 1..])),
        None => (layer, None),
    };
    let mut position_tokens: Vec<Tok> = Vec::new();
    for tok in words(before_slash) {
        match tok {
            Tok::Url(url) => style.background_image = Some(Rc::from(url.as_str())),
            Tok::Ident(word) => {
                let lower = word.to_ascii_lowercase();
                match lower.as_str() {
                    "none" => style.background_image = None,
                    "no-repeat" => style.background_repeat = false,
                    "repeat" | "repeat-x" | "repeat-y" | "space" | "round" => {
                        style.background_repeat = true;
                    }
                    "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box" => {
                    }
                    "left" | "right" | "top" | "bottom" | "center" => {
                        position_tokens.push(tok.clone());
                    }
                    _ => style.background_color = values::color(tok)?.unwrap_or(style.color),
                }
            }
            Tok::Dimension(..) | Tok::Percentage(_) | Tok::Number(_) => {
                position_tokens.push(tok.clone());
            }
            Tok::Function(name, _) if math::is_math_function(name) => {
                position_tokens.push(tok.clone());
            }
            Tok::Hash(_) | Tok::Function(..) => {
                style.background_color = values::color(tok)?.unwrap_or(style.color);
            }
            _ => return None,
        }
    }
    if !position_tokens.is_empty() {
        style.background_position = bg_position(&position_tokens, units)?;
    }
    if let Some(rest) = after_slash {
        // The size is followed by repeat keywords in `pos / size no-repeat`.
        let mut size_tokens = Vec::new();
        for tok in words(rest) {
            match tok {
                Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                    "no-repeat" => style.background_repeat = false,
                    "repeat" | "repeat-x" | "repeat-y" => style.background_repeat = true,
                    "auto" | "cover" | "contain" => size_tokens.push(tok.clone()),
                    "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box" => {
                    }
                    _ => style.background_color = values::color(tok)?.unwrap_or(style.color),
                },
                Tok::Url(url) => style.background_image = Some(Rc::from(url.as_str())),
                Tok::Function(name, _) if math::is_math_function(name) => {
                    size_tokens.push(tok.clone());
                }
                Tok::Hash(_) | Tok::Function(..) => {
                    style.background_color = values::color(tok)?.unwrap_or(style.color);
                }
                _ => size_tokens.push(tok.clone()),
            }
        }
        style.background_size = bg_size(&size_tokens, units)?;
    }
    Some(())
}

fn counter_list(value: &[Tok], default: i32) -> Option<Vec<(String, i32)>> {
    if keyword(value).as_deref() == Some("none") {
        return Some(Vec::new());
    }
    let mut out: Vec<(String, i32)> = Vec::new();
    for tok in words(value) {
        match tok {
            Tok::Ident(name) => out.push((name.clone(), default)),
            Tok::Number(_) => out.last_mut()?.1 = values::integer(tok)?,
            _ => return None,
        }
    }
    Some(out)
}

fn counter_style_arg(arg: Option<&&[Tok]>) -> Option<CounterStyle> {
    match arg {
        None => Some(CounterStyle::Decimal),
        Some(tokens) => values::counter_style(single(tokens)?.as_ident()?),
    }
}

/// Parses a `content` / `string-set` item list.
pub fn content_items(value: &[Tok]) -> Option<Vec<ContentItem>> {
    let mut items = Vec::new();
    for tok in words(value) {
        match tok {
            Tok::Str(s) => items.push(ContentItem::Text(s.clone())),
            Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "open-quote" => items.push(ContentItem::Text("\u{201c}".into())),
                "close-quote" => items.push(ContentItem::Text("\u{201d}".into())),
                "no-open-quote" | "no-close-quote" => {}
                _ => return None,
            },
            Tok::Function(name, args) => {
                let parts = syntax::split_commas(args);
                let first = parts.first().copied().unwrap_or(&[]);
                match name.as_str() {
                    "counter" => items.push(ContentItem::Counter(
                        single(first)?.as_ident()?.to_string(),
                        counter_style_arg(parts.get(1))?,
                    )),
                    "counters" => {
                        let separator = match single(parts.get(1)?)? {
                            Tok::Str(s) => s.clone(),
                            _ => return None,
                        };
                        items.push(ContentItem::Counters(
                            single(first)?.as_ident()?.to_string(),
                            separator,
                            counter_style_arg(parts.get(2))?,
                        ));
                    }
                    "target-counter" => {
                        let target = match single(first)? {
                            Tok::Url(url) | Tok::Str(url) => TargetRef::Url(url.clone()),
                            Tok::Function(f, inner) if f == "attr" => TargetRef::Attr(
                                single(syntax::trim(inner))?
                                    .as_ident()?
                                    .to_ascii_lowercase(),
                            ),
                            _ => return None,
                        };
                        items.push(ContentItem::TargetCounter(
                            target,
                            single(parts.get(1)?)?.as_ident()?.to_string(),
                            counter_style_arg(parts.get(2))?,
                        ));
                    }
                    "attr" => items.push(ContentItem::Attr(
                        single(first)?.as_ident()?.to_ascii_lowercase(),
                    )),
                    "string" => items.push(ContentItem::NamedString(
                        single(first)?.as_ident()?.to_string(),
                    )),
                    "element" => {
                        items.push(ContentItem::Element(single(first)?.as_ident()?.to_string()))
                    }
                    "content" => items.push(ContentItem::Contents),
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(items)
}

fn apply_value(
    style: &mut Style,
    parent: &Style,
    units: Units,
    name: &str,
    value: &[Tok],
) -> Option<()> {
    let kw = keyword(value);
    let kw = kw.as_deref();
    match name {
        // ---- text ----
        "color" => style.color = values::color(single(value)?)?.unwrap_or(parent.color),
        "font-family" => style.font_family = Rc::new(font_family(value)?),
        "font-size" => style.font_size = font_size(single(value)?, parent, units)?,
        "font-weight" => style.font_weight = font_weight(single(value)?, parent.font_weight)?,
        "font-style" => {
            style.font_style = match kw? {
                "normal" => FontStyle::Normal,
                "italic" | "oblique" => FontStyle::Italic,
                _ => return None,
            }
        }
        "font" => font_shorthand(style, parent, units, value)?,
        "line-height" => style.line_height = line_height(single(value)?, style.font_size, units)?,
        "letter-spacing" => {
            style.letter_spacing = if kw == Some("normal") {
                0.0
            } else {
                values::length(single(value)?, units)?
            }
        }
        "word-spacing" => {
            style.word_spacing = if kw == Some("normal") {
                0.0
            } else {
                values::length(single(value)?, units)?
            }
        }
        "text-align" => {
            style.text_align = match kw? {
                "start" => TextAlign::Start,
                "end" => TextAlign::End,
                "left" => TextAlign::Left,
                "right" => TextAlign::Right,
                "center" => TextAlign::Center,
                "justify" => TextAlign::Justify,
                _ => return None,
            }
        }
        "text-transform" => {
            style.text_transform = match kw? {
                "none" => TextTransform::None,
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                "capitalize" => TextTransform::Capitalize,
                _ => return None,
            }
        }
        "text-indent" => style.text_indent = values::length_pct(single(value)?, units)?,
        "text-decoration" | "text-decoration-line" => {
            let mut underline = false;
            let mut line_through = false;
            for tok in words(value) {
                match tok.as_ident().map(str::to_ascii_lowercase).as_deref() {
                    Some("underline") => underline = true,
                    Some("line-through") => line_through = true,
                    Some("none") => {
                        underline = false;
                        line_through = false;
                    }
                    // Colors, styles and thickness are accepted and ignored.
                    _ => {}
                }
            }
            style.underline = underline;
            style.line_through = line_through;
        }
        "white-space" => {
            style.white_space = match kw? {
                "normal" => WhiteSpace::Normal,
                "nowrap" => WhiteSpace::Nowrap,
                "pre" => WhiteSpace::Pre,
                "pre-wrap" | "break-spaces" => WhiteSpace::PreWrap,
                "pre-line" => WhiteSpace::PreLine,
                _ => return None,
            }
        }
        "overflow-wrap" | "word-wrap" => {
            style.overflow_wrap = match kw? {
                "normal" => OverflowWrap::Normal,
                "break-word" => OverflowWrap::BreakWord,
                "anywhere" => OverflowWrap::Anywhere,
                _ => return None,
            }
        }
        "word-break" => {
            if kw? == "break-all" || kw? == "break-word" {
                style.overflow_wrap = OverflowWrap::Anywhere;
            }
        }
        "hyphens" => {
            style.hyphens = match kw? {
                "auto" => Hyphens::Auto,
                "manual" => Hyphens::Manual,
                "none" => Hyphens::None,
                _ => return None,
            }
        }
        "hyphenate-character" => {
            style.hyphenate_character = match single(value)? {
                Tok::Ident(word) if word.eq_ignore_ascii_case("auto") => None,
                Tok::Str(text) => Some(Rc::from(text.as_str())),
                _ => return None,
            }
        }
        "hyphenate-limit-chars" => {
            // `[ auto | <integer> ]{1,3}`: word, before, after (CSS Text 4 §5.3);
            // omitted values are `auto`, stored as zero.
            let items = words(value);
            if items.is_empty() || items.len() > 3 {
                return None;
            }
            let mut limits = [0u8; 3];
            for (slot, tok) in limits.iter_mut().zip(items) {
                *slot = if tok.is_ident("auto") {
                    0
                } else {
                    values::integer(tok)?.clamp(1, 255) as u8
                };
            }
            style.hyphenate_limit_chars = limits;
        }
        "direction" => {
            style.direction = match kw? {
                "ltr" => Direction::Ltr,
                "rtl" => Direction::Rtl,
                _ => return None,
            }
        }
        "unicode-bidi" => {
            style.unicode_bidi = match kw? {
                "normal" => UnicodeBidi::Normal,
                "embed" => UnicodeBidi::Embed,
                "isolate" => UnicodeBidi::Isolate,
                "bidi-override" => UnicodeBidi::BidiOverride,
                "isolate-override" => UnicodeBidi::IsolateOverride,
                "plaintext" => UnicodeBidi::Plaintext,
                _ => return None,
            }
        }
        "writing-mode" => match kw? {
            "horizontal-tb" => {}
            "vertical-rl" | "vertical-lr" | "sideways-rl" | "sideways-lr" => diag::warn(
                "vertical writing modes are not supported; text is laid out horizontally",
            ),
            _ => return None,
        },
        "font-variant-numeric" => {
            style.tabular_nums = words(value).iter().any(|t| t.is_ident("tabular-nums"));
        }
        "list-style-type" => style.list_style_type = values::counter_style(kw?)?,
        "list-style" => {
            for tok in words(value) {
                if let Some(cs) = tok.as_ident().and_then(values::counter_style) {
                    style.list_style_type = cs;
                }
            }
        }
        "orphans" => style.orphans = values::integer(single(value)?).filter(|v| *v >= 1)? as u32,
        "widows" => style.widows = values::integer(single(value)?).filter(|v| *v >= 1)? as u32,
        "visibility" => style.visible = kw? == "visible",
        "page" => {
            style.page = match kw? {
                "auto" => None,
                _ => Some(Rc::from(single(value)?.as_ident()?)),
            }
        }

        // ---- box model ----
        "display" => style.display = display(kw?)?,
        "position" => {
            if let [Tok::Function(f, args)] = value {
                if f == "running" {
                    style.running = Some(Rc::from(single(syntax::trim(args))?.as_ident()?));
                    style.position = Position::Static;
                    return Some(());
                }
                return None;
            }
            style.running = None;
            style.position = match kw? {
                "static" => Position::Static,
                "relative" | "sticky" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => return None,
            }
        }
        "float" => {
            // The flow-relative values follow the element's own direction,
            // which the cascade applies before any other property.
            let rtl = style.direction == Direction::Rtl;
            style.float = match kw? {
                "none" => Float::None,
                "left" => Float::Left,
                "right" => Float::Right,
                "inline-start" if rtl => Float::Right,
                "inline-end" if rtl => Float::Left,
                "inline-start" => Float::Left,
                "inline-end" => Float::Right,
                _ => return None,
            }
        }
        "top" | "right" | "bottom" | "left" => {
            style.inset[edge_index(name)?] = values::length_pct_auto(single(value)?, units)?;
        }
        "inset" => {
            let lens: Option<Vec<Len>> = words(value)
                .into_iter()
                .map(|t| values::length_pct_auto(t, units))
                .collect();
            style.inset = four(&lens?)?;
        }
        "width" => style.width = values::length_pct_auto(single(value)?, units)?,
        "height" => style.height = values::length_pct_auto(single(value)?, units)?,
        "min-width" => style.min_width = values::length_pct_auto(single(value)?, units)?,
        "min-height" => style.min_height = values::length_pct_auto(single(value)?, units)?,
        "max-width" => style.max_width = values::length_pct_auto(single(value)?, units)?,
        "max-height" => style.max_height = values::length_pct_auto(single(value)?, units)?,
        "box-sizing" => {
            style.box_sizing = match kw? {
                "content-box" => BoxSizing::ContentBox,
                "border-box" => BoxSizing::BorderBox,
                _ => return None,
            }
        }
        "margin" => {
            let lens: Option<Vec<Len>> = words(value)
                .into_iter()
                .map(|t| values::length_pct_auto(t, units))
                .collect();
            style.margin = four(&lens?)?;
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            style.margin[edge_index(&name[7..])?] = values::length_pct_auto(single(value)?, units)?;
        }
        "padding" => {
            let lens: Option<Vec<Len>> = words(value)
                .into_iter()
                .map(|t| values::length_pct(t, units))
                .collect();
            style.padding = four(&lens?)?;
        }
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            style.padding[edge_index(&name[8..])?] = values::length_pct(single(value)?, units)?;
        }
        "border" => {
            let (w, s, c) = border_triplet(value, units)?;
            style.border_width = [w; 4];
            style.border_style = [s; 4];
            style.border_color = [c; 4];
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let e = edge_index(&name[7..])?;
            let (w, s, c) = border_triplet(value, units)?;
            style.border_width[e] = w;
            style.border_style[e] = s;
            style.border_color[e] = c;
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let e = edge_index(&name[7..name.len() - 6])?;
            style.border_width[e] = border_width(single(value)?, units)?;
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            let e = edge_index(&name[7..name.len() - 6])?;
            style.border_style[e] = border_style(single(value)?)?;
        }
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let e = edge_index(&name[7..name.len() - 6])?;
            style.border_color[e] = values::color(single(value)?)?;
        }
        "border-width" => {
            let widths: Option<Vec<f32>> = words(value)
                .into_iter()
                .map(|t| border_width(t, units))
                .collect();
            style.border_width = four(&widths?)?;
        }
        "border-style" => {
            let styles: Option<Vec<BorderStyle>> =
                words(value).into_iter().map(border_style).collect();
            style.border_style = four(&styles?)?;
        }
        "border-color" => {
            let colors: Option<Vec<Option<Color>>> =
                words(value).into_iter().map(values::color).collect();
            style.border_color = four(&colors?)?;
        }
        "border-radius" => {
            let (horizontal, vertical) = match value.iter().position(|t| *t == Tok::Delim('/')) {
                Some(i) => (&value[..i], Some(&value[i + 1..])),
                None => (value, None),
            };
            let parse = |tokens: &[Tok]| -> Option<[Len; 4]> {
                let lens: Option<Vec<Len>> = words(tokens)
                    .into_iter()
                    .map(|t| values::length_pct(t, units))
                    .collect();
                // Corner order: top-left, top-right, bottom-right, bottom-left.
                four(&lens?)
            };
            let h = parse(horizontal)?;
            let v = match vertical {
                Some(tokens) => parse(tokens)?,
                None => h,
            };
            style.border_radius = [(h[0], v[0]), (h[1], v[1]), (h[2], v[2]), (h[3], v[3])];
        }
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => {
            let corner = match name {
                "border-top-left-radius" => 0,
                "border-top-right-radius" => 1,
                "border-bottom-right-radius" => 2,
                _ => 3,
            };
            let lens: Option<Vec<Len>> = words(value)
                .into_iter()
                .map(|t| values::length_pct(t, units))
                .collect();
            style.border_radius[corner] = match lens?.as_slice() {
                [r] => (*r, *r),
                [h, v] => (*h, *v),
                _ => return None,
            };
        }
        "border-collapse" => {
            style.border_collapse = match kw? {
                "collapse" => true,
                "separate" => false,
                _ => return None,
            }
        }
        "border-spacing" => {
            let lens: Option<Vec<f32>> = words(value)
                .into_iter()
                .map(|t| values::length(t, units))
                .collect();
            style.border_spacing = match lens?.as_slice() {
                [both] => (*both, *both),
                [h, v] => (*h, *v),
                _ => return None,
            };
        }
        "background" => background_shorthand(style, units, value)?,
        "background-color" => {
            style.background_color = values::color(single(value)?)?.unwrap_or(style.color);
        }
        "background-image" => {
            style.background_image = match single(value)? {
                Tok::Url(url) => Some(Rc::from(url.as_str())),
                Tok::Ident(s) if s.eq_ignore_ascii_case("none") => None,
                _ => {
                    diag::warn("only url() background images are supported");
                    return None;
                }
            }
        }
        "background-position" => style.background_position = bg_position(value, units)?,
        "background-size" => style.background_size = bg_size(value, units)?,
        "background-repeat" => style.background_repeat = kw? != "no-repeat",
        "vertical-align" => {
            style.vertical_align = match single(value)? {
                Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                    "baseline" => VAlign::Baseline,
                    "top" => VAlign::Top,
                    "middle" => VAlign::Middle,
                    "bottom" => VAlign::Bottom,
                    "sub" => VAlign::Sub,
                    "super" => VAlign::Super,
                    "text-top" => VAlign::TextTop,
                    "text-bottom" => VAlign::TextBottom,
                    _ => return None,
                },
                Tok::Percentage(p) => VAlign::Length(style.font_size * 1.2 * p / 100.0),
                // Only a length-percentage sum is still a function here.
                tok @ Tok::Function(..) => {
                    VAlign::Length(values::length_pct(tok, units)?.resolve(style.font_size * 1.2)?)
                }
                tok => VAlign::Length(values::length(tok, units)?),
            }
        }
        "opacity" => {
            style.opacity = match single(value)? {
                Tok::Number(v) => v.clamp(0.0, 1.0),
                Tok::Percentage(p) => (p / 100.0).clamp(0.0, 1.0),
                _ => return None,
            };
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            let axes = words(value)
                .into_iter()
                .map(overflow_axis)
                .collect::<Option<Vec<_>>>()?;
            match (name, axes.as_slice()) {
                ("overflow", [both]) => style.overflow_axes = [*both; 2],
                ("overflow", [x, y]) => style.overflow_axes = [*x, *y],
                ("overflow-x", [x]) => style.overflow_axes[0] = *x,
                ("overflow-y", [y]) => style.overflow_axes[1] = *y,
                _ => return None,
            }
            // `clip` alone does not make a scroll container (CSS Overflow 3 §3.1).
            style.overflow = if style.overflow_axes.contains(&OverflowAxis::Hidden) {
                Overflow::Hidden
            } else {
                Overflow::Visible
            };
        }
        "transform" => style.transform = transform_list(value, units)?,
        "transform-origin" => style.transform_origin = transform_origin(value, units)?,
        "box-shadow" => style.box_shadow = box_shadows(value, units)?,
        "text-overflow" => {
            // Overflowing text is clipped by `overflow`; the ellipsis that
            // would mark the cut is not drawn.
            if keyword(value).as_deref() != Some("clip") {
                diag::warn("text-overflow other than `clip` is not supported; text is clipped");
            }
        }

        // ---- flex ----
        "flex-direction" => {
            (style.flex_direction, style.flex_reverse) = flex_direction(kw?)?;
        }
        "flex-wrap" => style.flex_wrap = flex_wrap(kw?)?,
        "flex-flow" => {
            // A shorthand resets the longhands it omits.
            let mut direction = (FlexDirection::Row, false);
            let mut wrap = FlexWrap::NoWrap;
            for tok in words(value) {
                let word = tok.as_ident()?.to_ascii_lowercase();
                match flex_direction(&word) {
                    Some(found) => direction = found,
                    None => wrap = flex_wrap(&word)?,
                }
            }
            (style.flex_direction, style.flex_reverse) = direction;
            style.flex_wrap = wrap;
        }
        "flex-grow" => style.flex_grow = values::number(single(value)?).filter(|v| *v >= 0.0)?,
        "flex-shrink" => {
            style.flex_shrink = values::number(single(value)?).filter(|v| *v >= 0.0)?
        }
        "flex-basis" => {
            style.flex_basis = match kw {
                Some("content") => Len::Auto,
                _ => values::length_pct_auto(single(value)?, units)?,
            }
        }
        "flex" => match kw {
            Some("none") => {
                style.flex_grow = 0.0;
                style.flex_shrink = 0.0;
                style.flex_basis = Len::Auto;
            }
            Some("auto") => {
                style.flex_grow = 1.0;
                style.flex_shrink = 1.0;
                style.flex_basis = Len::Auto;
            }
            _ => {
                let mut numbers = Vec::new();
                let mut basis = None;
                for tok in words(value) {
                    match tok {
                        Tok::Number(v) if basis.is_none() || *v != 0.0 => numbers.push(*v),
                        _ => basis = Some(values::length_pct_auto(tok, units)?),
                    }
                }
                let (grow, shrink) = match numbers.as_slice() {
                    [] => (1.0, 1.0),
                    [g] => (*g, 1.0),
                    [g, s] => (*g, *s),
                    // `flex: 1 1 0`: the third number is a unitless zero basis.
                    [g, s, b] if *b == 0.0 => {
                        basis = Some(Len::ZERO);
                        (*g, *s)
                    }
                    _ => return None,
                };
                style.flex_grow = grow;
                style.flex_shrink = shrink;
                // A flex shorthand without a basis sets it to 0%.
                style.flex_basis = basis.unwrap_or(Len::ZERO);
            }
        },
        "order" => style.order = values::integer(single(value)?)?,
        "align-items" => {
            style.align_items = align(
                words(value)
                    .last()?
                    .as_ident()?
                    .to_ascii_lowercase()
                    .as_str(),
            )?
        }
        "align-self" => {
            style.align_self = align(
                words(value)
                    .last()?
                    .as_ident()?
                    .to_ascii_lowercase()
                    .as_str(),
            )?
        }
        "justify-content" => {
            let keyword = words(value).last()?.as_ident()?.to_ascii_lowercase();
            style.justify_content = content_distribution(&keyword)?;
            style.justify_anchor = justify_anchor(&keyword);
        }
        "align-content" => {
            style.align_content = align_content(
                words(value)
                    .last()?
                    .as_ident()?
                    .to_ascii_lowercase()
                    .as_str(),
            )?
        }
        "place-content" => {
            let parts = words(value);
            let (block, inline) = match parts.as_slice() {
                [both] => (*both, *both),
                [block, inline] => (*block, *inline),
                _ => return None,
            };
            let align = align_content(block.as_ident()?.to_ascii_lowercase().as_str())?;
            let inline = inline.as_ident()?.to_ascii_lowercase();
            let justify = content_distribution(&inline)?;
            style.justify_anchor = justify_anchor(&inline);
            style.align_content = align;
            style.justify_content = justify;
        }
        "gap" | "grid-gap" => {
            let parts = words(value);
            let lens: Option<Vec<f32>> = parts
                .iter()
                .map(|t| {
                    if t.is_ident("normal") {
                        Some(0.0)
                    } else {
                        values::length(t, units)
                    }
                })
                .collect();
            style.gap = match lens?.as_slice() {
                [both] => (*both, *both),
                [row, column] => (*row, *column),
                _ => return None,
            };
            style.column_gap_normal = parts.last().is_some_and(|t| t.is_ident("normal"));
        }
        "row-gap" | "grid-row-gap" => {
            style.gap.0 = match kw {
                Some("normal") => 0.0,
                _ => values::length(single(value)?, units)?,
            }
        }
        "column-gap" | "grid-column-gap" => {
            // `normal` is zero here and 1em in a multi-column container.
            let normal = kw == Some("normal");
            style.gap.1 = if normal {
                0.0
            } else {
                values::length(single(value)?, units)?
            };
            style.column_gap_normal = normal;
        }

        // ---- multi-column ----
        "column-count" => style.column_count = column_count(single(value)?)?,
        "column-width" => style.column_width = column_width(single(value)?, units)?,
        "columns" => {
            // `columns: <column-width> || <column-count>`; omitted parts are `auto`.
            let parts = words(value);
            if parts.is_empty() || parts.len() > 2 {
                return None;
            }
            let (mut count, mut width) = (None, None);
            for tok in parts {
                if tok.is_ident("auto") {
                    continue;
                }
                match tok {
                    Tok::Number(_) => count = column_count(tok)?,
                    _ => width = column_width(tok, units)?,
                }
            }
            style.column_count = count;
            style.column_width = width;
        }
        "column-rule-width" => style.column_rule_width = border_width(single(value)?, units)?,
        "column-rule-style" => style.column_rule_style = border_style(single(value)?)?,
        "column-rule-color" => style.column_rule_color = values::color(single(value)?)?,
        "column-rule" => {
            let (width, line, color) = border_triplet(value, units)?;
            style.column_rule_width = width;
            style.column_rule_style = line;
            style.column_rule_color = color;
        }
        "column-fill" => {
            style.column_fill = match kw? {
                "balance" | "balance-all" => ColumnFill::Balance,
                "auto" => ColumnFill::Auto,
                _ => return None,
            }
        }
        "column-span" => {
            style.column_span_all = match kw? {
                "all" => true,
                "none" => false,
                _ => return None,
            }
        }
        // ---- grid ----
        name if grid::is_grid_property(name) => grid::apply(style, units, name, value)?,
        "justify-items" | "justify-self" => {
            // `legacy` only matters for presentational HTML attributes.
            let word = words(value).last()?.as_ident()?.to_ascii_lowercase();
            let alignment = match word.as_str() {
                "legacy" => Align::Auto,
                other => justify_self(other)?,
            };
            if name == "justify-items" {
                style.justify_items = alignment;
            } else {
                style.justify_self = alignment;
            }
        }
        "place-items" | "place-self" => {
            // `<align> <justify>?`: one value sets both axes.
            let idents: Option<Vec<String>> = words(value)
                .into_iter()
                .map(|t| t.as_ident().map(str::to_ascii_lowercase))
                .collect();
            let idents: Vec<String> = idents?
                .into_iter()
                .filter(|w| !matches!(w.as_str(), "first" | "last" | "safe" | "unsafe"))
                .collect();
            let (block, inline) = match idents.as_slice() {
                [both] => (align(both)?, align(both)?),
                [block, inline] => (align(block)?, justify_self(inline)?),
                _ => return None,
            };
            if name == "place-items" {
                style.align_items = block;
                style.justify_items = inline;
            } else {
                style.align_self = block;
                style.justify_self = inline;
            }
        }

        // ---- tables ----
        "marks" | "bleed" => {
            diag::warn(format!(
                "`{name}` is not supported: no crop marks or bleed area are produced"
            ));
        }
        "table-layout" => {
            style.table_layout_fixed = match kw? {
                "fixed" => true,
                "auto" => false,
                _ => return None,
            }
        }

        // ---- fragmentation ----
        "break-before" | "page-break-before" => style.break_before = break_value(kw?)?,
        "break-after" | "page-break-after" => style.break_after = break_value(kw?)?,
        "break-inside" | "page-break-inside" => style.break_inside = break_value(kw?)?,

        // ---- generated content ----
        "content" => {
            style.content = match kw {
                Some("normal") => Content::Normal,
                Some("none") => Content::None,
                _ => Content::Items(Rc::new(content_items(value)?)),
            }
        }
        "counter-reset" => style.counter_reset = Rc::new(counter_list(value, 0)?),
        "counter-increment" => style.counter_increment = Rc::new(counter_list(value, 1)?),
        "counter-set" => style.counter_set = Rc::new(counter_list(value, 0)?),
        "string-set" => {
            if kw == Some("none") {
                style.string_set = Rc::new(Vec::new());
            } else {
                let mut sets = Vec::new();
                for part in syntax::split_commas(value) {
                    let name = part.first()?.as_ident()?.to_string();
                    sets.push((name, content_items(&part[1..])?));
                }
                style.string_set = Rc::new(sets);
            }
        }
        "bookmark-level" => {
            style.bookmark_level = match kw {
                Some("none") => None,
                _ => Some(values::integer(single(value)?).filter(|v| (1..=6).contains(v))? as u8),
            }
        }

        // ---- accepted and ignored: no effect on paged output ----
        "cursor"
        | "pointer-events"
        | "user-select"
        | "transition"
        | "animation"
        | "outline"
        | "will-change"
        | "scroll-behavior"
        | "-webkit-font-smoothing"
        | "text-rendering"
        | "font-feature-settings"
        | "font-kerning"
        | "font-variant"
        | "font-stretch"
        | "z-index"
        | "caption-side"
        | "empty-cells"
        | "text-decoration-color"
        | "text-decoration-style"
        | "text-decoration-thickness"
        | "text-underline-offset"
        | "list-style-position"
        | "list-style-image"
        | "quotes"
        | "tab-size"
        | "appearance"
        | "resize"
        | "clear"
        | "object-fit"
        | "object-position"
        | "print-color-adjust"
        | "-webkit-print-color-adjust"
        | "color-adjust"
        | "size"
        | "bookmark-label"
        | "bookmark-state"
        | "text-wrap"
        | "text-shadow"
        | "isolation"
        | "mix-blend-mode"
        | "filter"
        | "src"
        | "font-display"
        | "unicode-range"
        | "widows-orphans" => {
            if matches!(name, "text-shadow" | "mix-blend-mode" | "filter" | "clear") {
                diag::warn(format!(
                    "property `{name}` is not supported and was ignored"
                ));
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(declarations: &[(&str, &str)]) -> Style {
        let parent = Style::default();
        let mut style = Style::inherit(&parent);
        for (name, value) in declarations {
            let tokens = syntax::parse(value);
            assert!(
                apply(&mut style, &parent, 12.0, name, &tokens),
                "declaration {name}: {value} was rejected"
            );
        }
        style
    }

    #[test]
    fn font_shorthand_with_line_height() {
        let s = styled(&[("font", "500 6pt/8pt Brand, sans-serif")]);
        assert_eq!(s.font_weight, 500);
        assert_eq!(s.font_size, 6.0);
        assert_eq!(s.line_height, LineHeight::Length(8.0));
        assert_eq!(*s.font_family, vec!["brand", "sans-serif"]);
        let s = styled(&[("font", "400 9.6pt/1.22 Display")]);
        assert_eq!(s.line_height, LineHeight::Number(1.22));
        let s = styled(&[("font", "italic bold 12px/2em \"My Font\"")]);
        assert_eq!(s.font_style, FontStyle::Italic);
        assert_eq!(s.font_weight, 700);
        assert_eq!(s.line_height, LineHeight::Length(18.0));
    }

    #[test]
    fn box_shorthands() {
        let s = styled(&[("margin", "23.55mm 14.11mm 35mm"), ("padding", "1pt 2pt")]);
        assert_eq!(s.margin[RIGHT], s.margin[LEFT]);
        assert!(matches!(s.margin[BOTTOM], Len::Abs(v) if (v - 35.0 * PT_PER_MM).abs() < 1e-3));
        assert_eq!(
            s.padding,
            [Len::Abs(1.0), Len::Abs(2.0), Len::Abs(1.0), Len::Abs(2.0)]
        );
        let s = styled(&[("border", ".5pt solid #e5e5e5"), ("border-bottom", "0")]);
        assert_eq!(s.border(TOP), 0.5);
        assert_eq!(s.border(BOTTOM), 0.0);
        assert_eq!(s.border_color(TOP), Color::rgb(0xe5, 0xe5, 0xe5));
        let s = styled(&[("border-radius", "1.41mm 0 0 1.41mm")]);
        assert!(matches!(s.border_radius[0].0, Len::Abs(v) if v > 3.9));
        assert_eq!(s.border_radius[1].0, Len::ZERO);
        assert_eq!(s.border_radius[3], s.border_radius[0]);
    }

    #[test]
    fn background_shorthand_with_position_and_size() {
        let s = styled(&[(
            "background",
            "url(\"r-mark.svg\") right bottom/10.84mm no-repeat",
        )]);
        assert_eq!(s.background_image.as_deref(), Some("r-mark.svg"));
        assert_eq!(s.background_position.0.fraction, 1.0);
        assert_eq!(s.background_position.1.fraction, 1.0);
        assert!(!s.background_repeat);
        assert!(matches!(
            s.background_size,
            BgSize::Explicit(Len::Abs(_), Len::Auto)
        ));
        let s = styled(&[("background", "#f2f2f2")]);
        assert_eq!(s.background_color, Color::rgb(0xf2, 0xf2, 0xf2));
    }

    #[test]
    fn flex_shorthand() {
        let s = styled(&[("flex", "1")]);
        assert_eq!(
            (s.flex_grow, s.flex_shrink, s.flex_basis),
            (1.0, 1.0, Len::ZERO)
        );
        let s = styled(&[("flex", "none")]);
        assert_eq!(
            (s.flex_grow, s.flex_shrink, s.flex_basis),
            (0.0, 0.0, Len::Auto)
        );
        let s = styled(&[("flex", ".75")]);
        assert_eq!(s.flex_grow, 0.75);
    }

    #[test]
    fn flex_flow_and_content_alignment() {
        let s = styled(&[("flex-flow", "column-reverse wrap")]);
        assert_eq!(
            (s.flex_direction, s.flex_reverse, s.flex_wrap),
            (FlexDirection::Column, true, FlexWrap::Wrap)
        );
        // The shorthand resets what it omits.
        let s = styled(&[
            ("flex-direction", "row-reverse"),
            ("flex-flow", "wrap-reverse"),
        ]);
        assert_eq!(
            (s.flex_direction, s.flex_reverse, s.flex_wrap),
            (FlexDirection::Row, false, FlexWrap::WrapReverse)
        );
        let s = styled(&[("place-content", "space-between center"), ("order", "-2")]);
        assert_eq!(
            (s.align_content, s.justify_content, s.order),
            (AlignContent::SpaceBetween, Justify::Center, -2)
        );
    }

    #[test]
    fn multicol_properties() {
        let s = styled(&[("columns", "2 120pt"), ("column-rule", "dotted 2pt red")]);
        assert_eq!((s.column_count, s.column_width), (Some(2), Some(120.0)));
        assert_eq!(
            (s.column_rule_width, s.column_rule_style),
            (2.0, BorderStyle::Dotted)
        );
        assert!(s.column_rule_color.is_some());
        let s = styled(&[("column-count", "3"), ("columns", "auto")]);
        assert_eq!((s.column_count, s.column_width), (None, None));
        // `normal` is told apart from a zero gap.
        let s = styled(&[("column-gap", "0")]);
        assert!(!s.column_gap_normal);
        let s = styled(&[("column-gap", "0"), ("gap", "4pt normal")]);
        assert!(s.column_gap_normal && s.gap == (4.0, 0.0));
        let s = styled(&[
            ("break-before", "column"),
            ("break-inside", "avoid-column"),
            ("column-span", "all"),
            ("column-fill", "auto"),
        ]);
        assert_eq!(
            (
                s.break_before,
                s.break_inside,
                s.column_span_all,
                s.column_fill
            ),
            (Break::Column, Break::AvoidColumn, true, ColumnFill::Auto)
        );
    }

    #[test]
    fn generated_content() {
        let s = styled(&[(
            "content",
            "\"Page \" counter(page, decimal-leading-zero) \" sur \" target-counter(url(\"#end\"), page)",
        )]);
        let Content::Items(items) = &s.content else {
            panic!()
        };
        assert_eq!(items.len(), 4);
        assert_eq!(
            items[1],
            ContentItem::Counter("page".into(), CounterStyle::DecimalLeadingZero)
        );
        assert_eq!(
            items[3],
            ContentItem::TargetCounter(
                TargetRef::Url("#end".into()),
                "page".into(),
                CounterStyle::Decimal
            )
        );
        let s = styled(&[
            ("string-set", "identity content()"),
            ("position", "running(legal)"),
        ]);
        assert_eq!(
            s.string_set[0],
            ("identity".to_string(), vec![ContentItem::Contents])
        );
        assert_eq!(s.running.as_deref(), Some("legal"));
        let s = styled(&[(
            "content",
            "target-counter(attr(href), page, decimal-leading-zero)",
        )]);
        let Content::Items(items) = &s.content else {
            panic!()
        };
        assert!(
            matches!(&items[0], ContentItem::TargetCounter(TargetRef::Attr(a), ..) if a == "href")
        );
    }

    #[test]
    fn vars_and_wide_keywords() {
        let parent = Style {
            color: Color::rgb(9, 9, 9),
            ..Style::default()
        };
        let mut style = Style::inherit(&parent);
        let mut custom = (*style.custom).clone();
        custom.insert("--value-size".into(), syntax::parse("12pt"));
        style.custom = Rc::new(custom);
        let raw = syntax::parse("500 var(--value-size)/1.22 Brand");
        assert!(contains_var(&raw));
        let resolved = substitute_vars(&raw, &style, 0).unwrap();
        assert!(apply(&mut style, &parent, 12.0, "font", &resolved));
        assert_eq!(style.font_size, 12.0);
        assert!(substitute_vars(&syntax::parse("var(--missing)"), &style, 0).is_none());
        assert_eq!(
            substitute_vars(&syntax::parse("var(--missing, 3pt)"), &style, 0).unwrap(),
            vec![Tok::Whitespace, Tok::Dimension(3.0, "pt".into())]
        );
        style.margin = [Len::Abs(4.0); 4];
        assert!(apply(
            &mut style,
            &parent,
            12.0,
            "margin",
            &syntax::parse("initial")
        ));
        assert_eq!(style.margin, [Len::ZERO; 4]);
        style.color = Color::BLACK;
        assert!(apply(
            &mut style,
            &parent,
            12.0,
            "color",
            &syntax::parse("inherit")
        ));
        assert_eq!(style.color, Color::rgb(9, 9, 9));
    }

    #[test]
    fn rejects_invalid_values() {
        let parent = Style::default();
        let mut style = Style::inherit(&parent);
        for (name, value) in [
            ("width", "banana"),
            ("color", "12px"),
            ("nonsense", "1"),
            ("margin", "1 2 3 4 5"),
        ] {
            assert!(
                !apply(&mut style, &parent, 12.0, name, &syntax::parse(value)),
                "{name}: {value}"
            );
        }
    }
}
