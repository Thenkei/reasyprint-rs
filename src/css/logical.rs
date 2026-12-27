//! Flow-relative (logical) properties, CSS Logical Properties and Values 1.
//!
//! Only the horizontal writing mode is supported, so the block axis is
//! always top to bottom and only the inline axis depends on `direction`:
//! `inline-start` is the left side in `ltr` and the right side in `rtl`.
//!
//! A logical declaration is rewritten into the physical declarations it
//! stands for, with the element's own direction, when the cascade applies
//! it. Logical and physical properties for the same side therefore share
//! one value and the later declaration wins, as the specification requires
//! (§4: they are two names for the same property).

use super::syntax::Tok;

/// The physical declarations a logical one stands for, or `None` when
/// `name` is not a logical property. A shorthand whose value has the wrong
/// number of components expands to an empty list, which the caller reports
/// as an invalid declaration.
pub fn expand(name: &str, value: &[Tok], rtl: bool) -> Option<Vec<(String, Vec<Tok>)>> {
    let (start, end) = if rtl {
        ("right", "left")
    } else {
        ("left", "right")
    };
    let side = |logical: &str| -> &'static str {
        match logical {
            "inline-start" => start,
            "inline-end" => end,
            "block-start" => "top",
            _ => "bottom",
        }
    };
    let one = |physical: String| Some(vec![(physical, value.to_vec())]);

    // Sizes.
    let size = match name {
        "inline-size" => Some("width"),
        "block-size" => Some("height"),
        "min-inline-size" => Some("min-width"),
        "min-block-size" => Some("min-height"),
        "max-inline-size" => Some("max-width"),
        "max-block-size" => Some("max-height"),
        _ => None,
    };
    if let Some(physical) = size {
        return one(physical.to_string());
    }

    // Longhands and per-side shorthands: `margin-inline-start`,
    // `border-block-end-color`, `inset-inline-end`, `border-inline-start`...
    for prefix in ["margin", "padding", "inset", "border"] {
        let Some(rest) = name.strip_prefix(prefix).and_then(|r| r.strip_prefix('-')) else {
            continue;
        };
        for logical in ["inline-start", "inline-end", "block-start", "block-end"] {
            let Some(suffix) = rest.strip_prefix(logical) else {
                continue;
            };
            let physical_side = side(logical);
            let physical = match (prefix, suffix) {
                ("inset", "") => physical_side.to_string(),
                ("border", "" | "-width" | "-style" | "-color") => {
                    format!("border-{physical_side}{suffix}")
                }
                ("margin" | "padding", "") => format!("{prefix}-{physical_side}"),
                _ => return None,
            };
            return one(physical);
        }
    }

    // Two-sided shorthands: `margin-inline: <start> <end>?`, and the same
    // for padding, inset and the border width, style and color; `border-inline`
    // sets both sides to the same border.
    let (property, axis, part) = match name {
        "margin-inline" => ("margin", "inline", ""),
        "margin-block" => ("margin", "block", ""),
        "padding-inline" => ("padding", "inline", ""),
        "padding-block" => ("padding", "block", ""),
        "inset-inline" => ("inset", "inline", ""),
        "inset-block" => ("inset", "block", ""),
        "border-inline" => ("border", "inline", "*"),
        "border-block" => ("border", "block", "*"),
        "border-inline-width" => ("border", "inline", "-width"),
        "border-block-width" => ("border", "block", "-width"),
        "border-inline-style" => ("border", "inline", "-style"),
        "border-block-style" => ("border", "block", "-style"),
        "border-inline-color" => ("border", "inline", "-color"),
        "border-block-color" => ("border", "block", "-color"),
        _ => return None,
    };
    let sides = [side(&format!("{axis}-start")), side(&format!("{axis}-end"))];
    let physical = |side: &str| match (property, part) {
        ("inset", _) => side.to_string(),
        ("border", "*") => format!("border-{side}"),
        ("border", part) => format!("border-{side}{part}"),
        (property, _) => format!("{property}-{side}"),
    };
    if part == "*" {
        return Some(
            sides
                .iter()
                .map(|s| (physical(s), value.to_vec()))
                .collect(),
        );
    }
    let items: Vec<&Tok> = value.iter().filter(|t| **t != Tok::Whitespace).collect();
    let values: Vec<Vec<Tok>> = match items.as_slice() {
        [both] => vec![vec![(*both).clone()]; 2],
        [first, second] => vec![vec![(*first).clone()], vec![(*second).clone()]],
        _ => return Some(Vec::new()),
    };
    Some(
        sides
            .iter()
            .zip(values)
            .map(|(side, value)| (physical(side), value))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::syntax;

    fn names(name: &str, value: &str, rtl: bool) -> Vec<(String, String)> {
        let tokens = syntax::parse(value);
        expand(name, &tokens, rtl)
            .expect("logical")
            .into_iter()
            .map(|(n, v)| (n, syntax::to_css(&v)))
            .collect()
    }

    #[test]
    fn inline_sides_follow_the_direction() {
        assert_eq!(
            names("margin-inline-start", "3pt", false)[0].0,
            "margin-left"
        );
        assert_eq!(
            names("margin-inline-start", "3pt", true)[0].0,
            "margin-right"
        );
        assert_eq!(
            names("padding-inline-end", "3pt", true)[0].0,
            "padding-left"
        );
        assert_eq!(names("inset-inline-start", "0", true)[0].0, "right");
        assert_eq!(
            names("border-inline-end-color", "red", false)[0].0,
            "border-right-color"
        );
        assert_eq!(
            names("border-block-start", "1pt solid", true)[0].0,
            "border-top"
        );
        assert_eq!(names("max-inline-size", "10pt", true)[0].0, "max-width");
    }

    #[test]
    fn two_sided_shorthands() {
        assert_eq!(
            names("margin-inline", "1pt 2pt", true),
            vec![
                ("margin-right".to_string(), "1pt".to_string()),
                ("margin-left".to_string(), "2pt".to_string())
            ]
        );
        assert_eq!(
            names("padding-block", "4pt", false),
            vec![
                ("padding-top".to_string(), "4pt".to_string()),
                ("padding-bottom".to_string(), "4pt".to_string())
            ]
        );
        assert_eq!(names("border-inline", "1pt solid red", false).len(), 2);
        assert!(names("margin-inline", "1pt 2pt 3pt", false).is_empty());
    }

    #[test]
    fn physical_names_are_not_logical() {
        for name in [
            "margin-left",
            "margin",
            "border-top",
            "width",
            "inset",
            "left",
        ] {
            assert!(expand(name, &[], false).is_none(), "{name}");
        }
    }
}
