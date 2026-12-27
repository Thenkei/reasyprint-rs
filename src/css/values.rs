//! Parsers for primitive CSS values: lengths, colors, keywords.

use super::math::{self, Math};
use super::syntax::Tok;
use crate::style::{Color, CounterStyle, Len, PT_PER_MM, PX};

/// Font-relative context for resolving `em`/`rem` units.
#[derive(Clone, Copy, Debug)]
pub struct Units {
    pub em: f32,
    pub rem: f32,
}

/// Converts a dimension to points. Returns `None` for unknown units.
pub fn dimension(value: f32, unit: &str, units: Units) -> Option<f32> {
    Some(match unit {
        "pt" => value,
        "px" => value * PX,
        "mm" => value * PT_PER_MM,
        "cm" => value * PT_PER_MM * 10.0,
        "q" => value * PT_PER_MM / 4.0,
        "in" => value * 72.0,
        "pc" => value * 12.0,
        "em" => value * units.em,
        "rem" => value * units.rem,
        // Approximations: no font metrics are available at cascade time.
        "ex" | "ch" => value * units.em * 0.5,
        _ => return None,
    })
}

/// An absolute length; unitless zero is accepted, and so is a math function
/// that computes to a length.
pub fn length(tok: &Tok, units: Units) -> Option<f32> {
    match tok {
        Tok::Dimension(v, unit) => dimension(*v, unit, units),
        Tok::Number(v) if *v == 0.0 => Some(0.0),
        Tok::Function(..) => match math::evaluate(tok, units)? {
            Math::Length(Len::Abs(v)) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

/// `<length> | <percentage>`, or a math function mixing both.
pub fn length_pct(tok: &Tok, units: Units) -> Option<Len> {
    match tok {
        Tok::Percentage(p) => Some(Len::Pct(p / 100.0)),
        Tok::Function(..) => match math::evaluate(tok, units)? {
            Math::Length(len) => Some(len),
            Math::Number(_) => None,
        },
        _ => length(tok, units).map(Len::Abs),
    }
}

/// `<length> | <percentage> | auto` (`none` is accepted for max-* properties).
pub fn length_pct_auto(tok: &Tok, units: Units) -> Option<Len> {
    match tok {
        Tok::Ident(s) if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("none") => {
            Some(Len::Auto)
        }
        _ => length_pct(tok, units),
    }
}

pub fn number(tok: &Tok) -> Option<f32> {
    match tok {
        Tok::Number(v) => Some(*v),
        _ => None,
    }
}

pub fn integer(tok: &Tok) -> Option<i32> {
    match tok {
        Tok::Number(v) if v.fract() == 0.0 => Some(*v as i32),
        _ => None,
    }
}

/// Parses a color. `Some(None)` is `currentColor`.
pub fn color(tok: &Tok) -> Option<Option<Color>> {
    match tok {
        Tok::Hash(hex) => hex_color(hex).map(Some),
        Tok::Ident(name) => {
            let lower = name.to_ascii_lowercase();
            match lower.as_str() {
                "currentcolor" => Some(None),
                "transparent" => Some(Some(Color::TRANSPARENT)),
                _ => named_color(&lower).map(Some),
            }
        }
        Tok::Function(name, args) => functional_color(name, args).map(Some),
        _ => None,
    }
}

fn hex_color(hex: &str) -> Option<Color> {
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    let (r, g, b, a) = match digits.as_slice() {
        [r, g, b] => (r * 17, g * 17, b * 17, 255),
        [r, g, b, a] => (r * 17, g * 17, b * 17, a * 17),
        [r1, r2, g1, g2, b1, b2] => (r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2, 255),
        [r1, r2, g1, g2, b1, b2, a1, a2] => {
            (r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2, a1 * 16 + a2)
        }
        _ => return None,
    };
    Some(Color {
        r,
        g,
        b,
        a: f32::from(a) / 255.0,
    })
}

fn functional_color(name: &str, args: &[Tok]) -> Option<Color> {
    // Accept both the legacy comma syntax and the space/slash syntax.
    let parts: Vec<&Tok> = args
        .iter()
        .filter(|t| !matches!(t, Tok::Whitespace | Tok::Comma | Tok::Delim('/')))
        .collect();
    let alpha = |tok: Option<&&Tok>| match tok {
        None => Some(1.0),
        Some(Tok::Number(v)) => Some(v.clamp(0.0, 1.0)),
        Some(Tok::Percentage(p)) => Some((p / 100.0).clamp(0.0, 1.0)),
        _ => None,
    };
    match name {
        "rgb" | "rgba" => {
            if parts.len() < 3 {
                return None;
            }
            let channel = |tok: &Tok| match tok {
                Tok::Number(v) => Some(v.round().clamp(0.0, 255.0) as u8),
                Tok::Percentage(p) => Some((p * 2.55).round().clamp(0.0, 255.0) as u8),
                _ => None,
            };
            Some(Color {
                r: channel(parts[0])?,
                g: channel(parts[1])?,
                b: channel(parts[2])?,
                a: alpha(parts.get(3))?,
            })
        }
        "hsl" | "hsla" => {
            if parts.len() < 3 {
                return None;
            }
            let hue = match parts[0] {
                Tok::Number(v) => *v,
                Tok::Dimension(v, unit) if unit == "deg" => *v,
                _ => return None,
            };
            let pct = |tok: &Tok| match tok {
                Tok::Percentage(p) => Some((p / 100.0).clamp(0.0, 1.0)),
                _ => None,
            };
            let (r, g, b) = hsl_to_rgb(hue, pct(parts[1])?, pct(parts[2])?);
            Some(Color {
                r,
                g,
                b,
                a: alpha(parts.get(3))?,
            })
        }
        _ => None,
    }
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> (u8, u8, u8) {
    let h = hue.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lightness - c / 2.0;
    let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (to_u8(r), to_u8(g), to_u8(b))
}

pub fn counter_style(name: &str) -> Option<CounterStyle> {
    Some(match name.to_ascii_lowercase().as_str() {
        "none" => CounterStyle::None,
        "disc" => CounterStyle::Disc,
        "circle" => CounterStyle::Circle,
        "square" => CounterStyle::Square,
        "decimal" => CounterStyle::Decimal,
        "decimal-leading-zero" => CounterStyle::DecimalLeadingZero,
        "lower-roman" => CounterStyle::LowerRoman,
        "upper-roman" => CounterStyle::UpperRoman,
        "lower-alpha" | "lower-latin" => CounterStyle::LowerAlpha,
        "upper-alpha" | "upper-latin" => CounterStyle::UpperAlpha,
        _ => return None,
    })
}

fn named_color(name: &str) -> Option<Color> {
    let index = NAMED_COLORS.binary_search_by(|(n, _)| n.cmp(&name)).ok()?;
    let rgb = NAMED_COLORS[index].1;
    Some(Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

/// CSS Color Level 4 named colors, sorted for binary search.
const NAMED_COLORS: [(&str, u32); 148] = [
    ("aliceblue", 0xF0F8FF),
    ("antiquewhite", 0xFAEBD7),
    ("aqua", 0x00FFFF),
    ("aquamarine", 0x7FFFD4),
    ("azure", 0xF0FFFF),
    ("beige", 0xF5F5DC),
    ("bisque", 0xFFE4C4),
    ("black", 0x000000),
    ("blanchedalmond", 0xFFEBCD),
    ("blue", 0x0000FF),
    ("blueviolet", 0x8A2BE2),
    ("brown", 0xA52A2A),
    ("burlywood", 0xDEB887),
    ("cadetblue", 0x5F9EA0),
    ("chartreuse", 0x7FFF00),
    ("chocolate", 0xD2691E),
    ("coral", 0xFF7F50),
    ("cornflowerblue", 0x6495ED),
    ("cornsilk", 0xFFF8DC),
    ("crimson", 0xDC143C),
    ("cyan", 0x00FFFF),
    ("darkblue", 0x00008B),
    ("darkcyan", 0x008B8B),
    ("darkgoldenrod", 0xB8860B),
    ("darkgray", 0xA9A9A9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xA9A9A9),
    ("darkkhaki", 0xBDB76B),
    ("darkmagenta", 0x8B008B),
    ("darkolivegreen", 0x556B2F),
    ("darkorange", 0xFF8C00),
    ("darkorchid", 0x9932CC),
    ("darkred", 0x8B0000),
    ("darksalmon", 0xE9967A),
    ("darkseagreen", 0x8FBC8F),
    ("darkslateblue", 0x483D8B),
    ("darkslategray", 0x2F4F4F),
    ("darkslategrey", 0x2F4F4F),
    ("darkturquoise", 0x00CED1),
    ("darkviolet", 0x9400D3),
    ("deeppink", 0xFF1493),
    ("deepskyblue", 0x00BFFF),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1E90FF),
    ("firebrick", 0xB22222),
    ("floralwhite", 0xFFFAF0),
    ("forestgreen", 0x228B22),
    ("fuchsia", 0xFF00FF),
    ("gainsboro", 0xDCDCDC),
    ("ghostwhite", 0xF8F8FF),
    ("gold", 0xFFD700),
    ("goldenrod", 0xDAA520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xADFF2F),
    ("grey", 0x808080),
    ("honeydew", 0xF0FFF0),
    ("hotpink", 0xFF69B4),
    ("indianred", 0xCD5C5C),
    ("indigo", 0x4B0082),
    ("ivory", 0xFFFFF0),
    ("khaki", 0xF0E68C),
    ("lavender", 0xE6E6FA),
    ("lavenderblush", 0xFFF0F5),
    ("lawngreen", 0x7CFC00),
    ("lemonchiffon", 0xFFFACD),
    ("lightblue", 0xADD8E6),
    ("lightcoral", 0xF08080),
    ("lightcyan", 0xE0FFFF),
    ("lightgoldenrodyellow", 0xFAFAD2),
    ("lightgray", 0xD3D3D3),
    ("lightgreen", 0x90EE90),
    ("lightgrey", 0xD3D3D3),
    ("lightpink", 0xFFB6C1),
    ("lightsalmon", 0xFFA07A),
    ("lightseagreen", 0x20B2AA),
    ("lightskyblue", 0x87CEFA),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xB0C4DE),
    ("lightyellow", 0xFFFFE0),
    ("lime", 0x00FF00),
    ("limegreen", 0x32CD32),
    ("linen", 0xFAF0E6),
    ("magenta", 0xFF00FF),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66CDAA),
    ("mediumblue", 0x0000CD),
    ("mediumorchid", 0xBA55D3),
    ("mediumpurple", 0x9370DB),
    ("mediumseagreen", 0x3CB371),
    ("mediumslateblue", 0x7B68EE),
    ("mediumspringgreen", 0x00FA9A),
    ("mediumturquoise", 0x48D1CC),
    ("mediumvioletred", 0xC71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xF5FFFA),
    ("mistyrose", 0xFFE4E1),
    ("moccasin", 0xFFE4B5),
    ("navajowhite", 0xFFDEAD),
    ("navy", 0x000080),
    ("oldlace", 0xFDF5E6),
    ("olive", 0x808000),
    ("olivedrab", 0x6B8E23),
    ("orange", 0xFFA500),
    ("orangered", 0xFF4500),
    ("orchid", 0xDA70D6),
    ("palegoldenrod", 0xEEE8AA),
    ("palegreen", 0x98FB98),
    ("paleturquoise", 0xAFEEEE),
    ("palevioletred", 0xDB7093),
    ("papayawhip", 0xFFEFD5),
    ("peachpuff", 0xFFDAB9),
    ("peru", 0xCD853F),
    ("pink", 0xFFC0CB),
    ("plum", 0xDDA0DD),
    ("powderblue", 0xB0E0E6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xFF0000),
    ("rosybrown", 0xBC8F8F),
    ("royalblue", 0x4169E1),
    ("saddlebrown", 0x8B4513),
    ("salmon", 0xFA8072),
    ("sandybrown", 0xF4A460),
    ("seagreen", 0x2E8B57),
    ("seashell", 0xFFF5EE),
    ("sienna", 0xA0522D),
    ("silver", 0xC0C0C0),
    ("skyblue", 0x87CEEB),
    ("slateblue", 0x6A5ACD),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xFFFAFA),
    ("springgreen", 0x00FF7F),
    ("steelblue", 0x4682B4),
    ("tan", 0xD2B48C),
    ("teal", 0x008080),
    ("thistle", 0xD8BFD8),
    ("tomato", 0xFF6347),
    ("turquoise", 0x40E0D0),
    ("violet", 0xEE82EE),
    ("wheat", 0xF5DEB3),
    ("white", 0xFFFFFF),
    ("whitesmoke", 0xF5F5F5),
    ("yellow", 0xFFFF00),
    ("yellowgreen", 0x9ACD32),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::syntax::parse;

    const UNITS: Units = Units {
        em: 10.0,
        rem: 12.0,
    };

    #[test]
    fn named_colors_are_sorted() {
        assert!(NAMED_COLORS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn parses_colors() {
        let c = |css: &str| color(&parse(css)[0]).unwrap().unwrap();
        assert_eq!(c("#4a4a4a"), Color::rgb(0x4a, 0x4a, 0x4a));
        assert_eq!(c("#888"), Color::rgb(0x88, 0x88, 0x88));
        assert_eq!(c("rebeccapurple"), Color::rgb(0x66, 0x33, 0x99));
        assert_eq!(c("rgb(255, 0, 10)"), Color::rgb(255, 0, 10));
        assert_eq!(c("rgba(0 0 0 / 50%)").a, 0.5);
        assert_eq!(c("hsl(120, 100%, 25%)"), Color::rgb(0, 128, 0));
        assert_eq!(color(&parse("currentColor")[0]), Some(None));
        assert_eq!(color(&parse("nope")[0]), None);
    }

    #[test]
    fn parses_lengths() {
        let l = |css: &str| length_pct_auto(&parse(css)[0], UNITS);
        assert_eq!(l("1in"), Some(Len::Abs(72.0)));
        assert_eq!(l("4px"), Some(Len::Abs(3.0)));
        assert_eq!(l("2em"), Some(Len::Abs(20.0)));
        assert_eq!(l("1rem"), Some(Len::Abs(12.0)));
        assert_eq!(l("25%"), Some(Len::Pct(0.25)));
        assert_eq!(l("auto"), Some(Len::Auto));
        assert_eq!(l("0"), Some(Len::Abs(0.0)));
        assert_eq!(l("5"), None);
        assert!((length(&parse("25.4mm")[0], UNITS).unwrap() - 72.0).abs() < 1e-4);
    }

    #[test]
    fn lengths_accept_math_functions() {
        let l = |css: &str| length_pct_auto(&parse(css)[0], UNITS);
        assert_eq!(l("calc(1in - 2pt)"), Some(Len::Abs(70.0)));
        assert_eq!(l("calc(10% * 3)"), Some(Len::Pct(0.3)));
        assert_eq!(
            l("calc(100% - 2em)"),
            Some(Len::Calc {
                abs: -20.0,
                pct: 1.0
            })
        );
        // A number is not a length, and a percentage is not an absolute length.
        assert_eq!(l("calc(2 * 3)"), None);
        assert_eq!(length(&parse("calc(1pt + 1%)")[0], UNITS), None);
        assert_eq!(length(&parse("max(1pt, 2pt)")[0], UNITS), Some(2.0));
        assert_eq!(l("rgb(1, 2, 3)"), None);
    }
}
