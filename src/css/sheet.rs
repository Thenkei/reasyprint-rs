//! Stylesheet structure: style rules, `@font-face` and `@page` with margin boxes.

use std::rc::Rc;

use super::selector::{self, Selector};
use super::syntax::{self, Tok};

#[derive(Debug, Clone)]
pub struct Declaration {
    /// Lowercased property name; custom properties keep their case.
    pub name: String,
    pub value: Vec<Tok>,
    pub important: bool,
}

#[derive(Debug)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub declarations: Rc<Vec<Declaration>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarginBox {
    TopLeftCorner,
    TopLeft,
    TopCenter,
    TopRight,
    TopRightCorner,
    RightTop,
    RightMiddle,
    RightBottom,
    BottomRightCorner,
    BottomRight,
    BottomCenter,
    BottomLeft,
    BottomLeftCorner,
    LeftBottom,
    LeftMiddle,
    LeftTop,
}

impl MarginBox {
    pub const ALL: [MarginBox; 16] = [
        MarginBox::TopLeftCorner,
        MarginBox::TopLeft,
        MarginBox::TopCenter,
        MarginBox::TopRight,
        MarginBox::TopRightCorner,
        MarginBox::RightTop,
        MarginBox::RightMiddle,
        MarginBox::RightBottom,
        MarginBox::BottomRightCorner,
        MarginBox::BottomRight,
        MarginBox::BottomCenter,
        MarginBox::BottomLeft,
        MarginBox::BottomLeftCorner,
        MarginBox::LeftBottom,
        MarginBox::LeftMiddle,
        MarginBox::LeftTop,
    ];

    fn from_keyword(name: &str) -> Option<MarginBox> {
        Some(match name {
            "top-left-corner" => MarginBox::TopLeftCorner,
            "top-left" => MarginBox::TopLeft,
            "top-center" => MarginBox::TopCenter,
            "top-right" => MarginBox::TopRight,
            "top-right-corner" => MarginBox::TopRightCorner,
            "right-top" => MarginBox::RightTop,
            "right-middle" => MarginBox::RightMiddle,
            "right-bottom" => MarginBox::RightBottom,
            "bottom-right-corner" => MarginBox::BottomRightCorner,
            "bottom-right" => MarginBox::BottomRight,
            "bottom-center" => MarginBox::BottomCenter,
            "bottom-left" => MarginBox::BottomLeft,
            "bottom-left-corner" => MarginBox::BottomLeftCorner,
            "left-bottom" => MarginBox::LeftBottom,
            "left-middle" => MarginBox::LeftMiddle,
            "left-top" => MarginBox::LeftTop,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct PageSelector {
    pub name: Option<String>,
    pub first: bool,
    pub left: bool,
    pub right: bool,
    pub blank: bool,
}

impl PageSelector {
    /// CSS Paged Media specificity: named page, then `:first`/`:blank`, then side.
    pub fn specificity(&self) -> u32 {
        (u32::from(self.name.is_some()) << 16)
            + ((u32::from(self.first) + u32::from(self.blank)) << 8)
            + u32::from(self.left)
            + u32::from(self.right)
    }
}

#[derive(Debug)]
pub struct PageRule {
    pub selector: PageSelector,
    pub declarations: Vec<Declaration>,
    pub margins: Vec<(MarginBox, Vec<Declaration>)>,
}

#[derive(Debug, Default)]
pub struct Stylesheet {
    pub style_rules: Vec<StyleRule>,
    pub font_faces: Vec<Vec<Declaration>>,
    pub page_rules: Vec<PageRule>,
}

impl Stylesheet {
    pub fn parse(css: &str) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.consume_rules(&syntax::parse(css));
        sheet
    }

    fn consume_rules(&mut self, tokens: &[Tok]) {
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                Tok::Whitespace | Tok::Semicolon => i += 1,
                Tok::AtKeyword(name) => {
                    let start = i + 1;
                    let mut end = start;
                    while end < tokens.len()
                        && !matches!(tokens[end], Tok::Semicolon | Tok::Block('{', _))
                    {
                        end += 1;
                    }
                    let prelude = syntax::trim(&tokens[start..end]);
                    let block = match tokens.get(end) {
                        Some(Tok::Block('{', inner)) => Some(inner.as_slice()),
                        _ => None,
                    };
                    self.at_rule(name, prelude, block);
                    i = end + 1;
                }
                _ => {
                    let start = i;
                    while i < tokens.len() && !matches!(tokens[i], Tok::Block('{', _)) {
                        i += 1;
                    }
                    let Some(Tok::Block('{', inner)) = tokens.get(i) else {
                        break;
                    };
                    let prelude = &tokens[start..i];
                    i += 1;
                    match selector::parse_list(prelude) {
                        Some(selectors) => {
                            let (declarations, _) = parse_declarations(inner);
                            if !declarations.is_empty() {
                                self.style_rules.push(StyleRule {
                                    selectors,
                                    declarations: Rc::new(declarations),
                                });
                            }
                        }
                        None => log::warn!(
                            "ignored rule with unsupported selector `{}`",
                            syntax::to_css(syntax::trim(prelude))
                        ),
                    }
                }
            }
        }
    }

    fn at_rule(&mut self, name: &str, prelude: &[Tok], block: Option<&[Tok]>) {
        match (name, block) {
            ("font-face", Some(block)) => self.font_faces.push(parse_declarations(block).0),
            ("page", Some(block)) => {
                let (declarations, nested) = parse_declarations(block);
                let margins: Vec<(MarginBox, Vec<Declaration>)> = nested
                    .into_iter()
                    .filter_map(|(keyword, inner)| match MarginBox::from_keyword(&keyword) {
                        Some(kind) => Some((kind, parse_declarations(&inner).0)),
                        None => {
                            log::warn!("ignored unsupported @{keyword} rule inside @page");
                            None
                        }
                    })
                    .collect();
                let selectors = if prelude.is_empty() {
                    vec![PageSelector::default()]
                } else {
                    syntax::split_commas(prelude)
                        .into_iter()
                        .filter_map(parse_page_selector)
                        .collect()
                };
                for selector in selectors {
                    self.page_rules.push(PageRule {
                        selector,
                        declarations: declarations.clone(),
                        margins: margins.clone(),
                    });
                }
            }
            ("media", Some(block)) => {
                if media_matches_print(prelude) {
                    self.consume_rules(block);
                }
            }
            ("charset" | "namespace", _) => {}
            _ => log::warn!("ignored unsupported at-rule @{name}"),
        }
    }
}

/// Evaluates a media query list for the `print` medium. Feature queries are
/// treated as matching: only the media type decides.
fn media_matches_print(prelude: &[Tok]) -> bool {
    if prelude.is_empty() {
        return true;
    }
    syntax::split_commas(prelude).into_iter().any(|query| {
        let mut negate = false;
        for tok in query {
            match tok {
                Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                    "not" => negate = true,
                    "only" | "and" => {}
                    "print" | "all" => return !negate,
                    _ => return negate,
                },
                Tok::Whitespace => {}
                // A bare feature query such as `(min-width: ...)`.
                _ => return !negate,
            }
        }
        !negate
    })
}

fn parse_page_selector(tokens: &[Tok]) -> Option<PageSelector> {
    let mut selector = PageSelector::default();
    let mut i = 0;
    if let Some(Tok::Ident(name)) = tokens.first() {
        selector.name = Some(name.clone());
        i = 1;
    }
    while i < tokens.len() {
        match (&tokens[i], tokens.get(i + 1)) {
            (Tok::Colon, Some(Tok::Ident(pseudo))) => {
                match pseudo.to_ascii_lowercase().as_str() {
                    "first" => selector.first = true,
                    "left" => selector.left = true,
                    "right" => selector.right = true,
                    "blank" => selector.blank = true,
                    _ => return None,
                }
                i += 2;
            }
            _ => return None,
        }
    }
    Some(selector)
}

/// Parses a declaration block. Returns the declarations and any nested
/// at-rules (name, block content) such as `@page` margin boxes.
pub fn parse_declarations(tokens: &[Tok]) -> (Vec<Declaration>, Vec<(String, Vec<Tok>)>) {
    let mut declarations = Vec::new();
    let mut nested = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Tok::Whitespace | Tok::Semicolon => i += 1,
            Tok::AtKeyword(name) => {
                i += 1;
                while i < tokens.len() && !matches!(tokens[i], Tok::Semicolon | Tok::Block('{', _))
                {
                    i += 1;
                }
                if let Some(Tok::Block('{', inner)) = tokens.get(i) {
                    nested.push((name.clone(), inner.clone()));
                }
                i += 1;
            }
            _ => {
                let start = i;
                while i < tokens.len() && tokens[i] != Tok::Semicolon {
                    i += 1;
                }
                if let Some(declaration) = parse_declaration(&tokens[start..i]) {
                    declarations.push(declaration);
                }
            }
        }
    }
    (declarations, nested)
}

fn parse_declaration(tokens: &[Tok]) -> Option<Declaration> {
    let tokens = syntax::trim(tokens);
    let name = tokens.first()?.as_ident()?;
    let after_name = syntax::trim(&tokens[1..]);
    if after_name.first() != Some(&Tok::Colon) {
        return None;
    }
    let mut value = syntax::trim(&after_name[1..]);
    let mut important = false;
    if let [rest @ .., Tok::Delim('!'), last] = value {
        if last.is_ident("important") {
            important = true;
            value = syntax::trim(rest);
        }
    } else if let [rest @ .., Tok::Delim('!'), Tok::Whitespace, last] = value
        && last.is_ident("important")
    {
        important = true;
        value = syntax::trim(rest);
    }
    let name = if name.starts_with("--") {
        name.to_string()
    } else {
        name.to_ascii_lowercase()
    };
    Some(Declaration {
        name,
        value: value.to_vec(),
        important,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_page_rules_with_margin_boxes() {
        let sheet = Stylesheet::parse(
            "@page { size:A4; margin:10mm; @bottom-right { content:\"Page \" counter(page) } }\
             @page cover { margin:0 } @page:first { @top-center {content:none} }",
        );
        assert_eq!(sheet.page_rules.len(), 3);
        assert_eq!(sheet.page_rules[0].declarations.len(), 2);
        assert_eq!(sheet.page_rules[0].margins[0].0, MarginBox::BottomRight);
        assert_eq!(sheet.page_rules[1].selector.name.as_deref(), Some("cover"));
        assert!(sheet.page_rules[2].selector.first);
    }

    #[test]
    fn parses_style_rules_and_importance() {
        let sheet = Stylesheet::parse(
            "p, li { margin:0 0 2mm; color: red !important } bogus::nope { x:y } \
             @media screen { a { color: blue } } @media print { b { color: green } }",
        );
        assert_eq!(sheet.style_rules.len(), 2);
        let decls = &sheet.style_rules[0].declarations;
        assert_eq!(decls[0].name, "margin");
        assert!(decls[1].important);
        assert_eq!(decls[1].value, vec![Tok::Ident("red".into())]);
    }

    #[test]
    fn keeps_custom_property_case() {
        let (decls, _) = parse_declarations(&syntax::parse("--Value-Size: 12pt; FONT-SIZE: 1em"));
        assert_eq!(decls[0].name, "--Value-Size");
        assert_eq!(decls[1].name, "font-size");
    }
}
