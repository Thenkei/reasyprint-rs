//! The cascade: rule indexing, matching, and computed styles for elements,
//! pseudo-elements and page contexts.

use std::collections::HashMap;
use std::rc::Rc;

use super::selector::{PseudoElement, Selector};
use super::sheet::{Declaration, MarginBox, PageSelector, Stylesheet};
use super::syntax::{self, Tok};
use super::values::{self, Units};
use super::{logical, props};
use crate::diag;
use crate::dom::{Dom, NodeId};
use crate::style::{Direction, Len, PT_PER_MM, PX, Style};

const UA_CSS: &str = include_str!("ua.css");

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    UserAgent,
    Author,
}

struct IndexedRule {
    selector: Selector,
    declarations: Rc<Vec<Declaration>>,
    origin: Origin,
    order: u32,
}

/// Declarations matched for one element, split by pseudo-element.
#[derive(Default)]
pub struct Matched {
    element: Vec<(u64, Rc<Vec<Declaration>>)>,
    pseudo: Vec<(PseudoElement, u64, Rc<Vec<Declaration>>)>,
}

/// A page rule: its selector, declarations and margin-box declarations.
type PageRuleEntry = (
    PageSelector,
    Vec<Declaration>,
    Vec<(MarginBox, Vec<Declaration>)>,
);

#[derive(Default)]
pub struct Stylist {
    rules: Vec<IndexedRule>,
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
    universal: Vec<usize>,
    pub font_faces: Vec<Vec<Declaration>>,
    page_rules: Vec<PageRuleEntry>,
    pub root_font_size: f32,
}

impl Stylist {
    pub fn new() -> Stylist {
        let mut stylist = Stylist {
            root_font_size: 16.0 * PX,
            ..Stylist::default()
        };
        stylist.add(Stylesheet::parse(UA_CSS), Origin::UserAgent);
        stylist
    }

    pub fn add_author_sheet(&mut self, css: &str) {
        self.add(Stylesheet::parse(css), Origin::Author);
    }

    fn add(&mut self, sheet: Stylesheet, origin: Origin) {
        for rule in sheet.style_rules {
            for selector in rule.selectors {
                let index = self.rules.len();
                let subject = &selector.subject;
                if let Some(id) = &subject.id {
                    self.by_id.entry(id.clone()).or_default().push(index);
                } else if let Some(class) = subject.classes.first() {
                    self.by_class.entry(class.clone()).or_default().push(index);
                } else if let Some(tag) = &subject.tag {
                    self.by_tag.entry(tag.clone()).or_default().push(index);
                } else {
                    self.universal.push(index);
                }
                self.rules.push(IndexedRule {
                    selector,
                    declarations: rule.declarations.clone(),
                    origin,
                    order: index as u32,
                });
            }
        }
        self.font_faces.extend(sheet.font_faces);
        for rule in sheet.page_rules {
            self.page_rules
                .push((rule.selector, rule.declarations, rule.margins));
        }
    }

    /// Collects the declarations applying to `node`, in cascade order.
    pub fn matched(&self, dom: &Dom, node: NodeId) -> Matched {
        let mut out = Matched::default();
        let Some(el) = dom.element(node) else {
            return out;
        };
        let mut candidates: Vec<usize> = self.universal.clone();
        if let Some(list) = el.id.as_ref().and_then(|id| self.by_id.get(id)) {
            candidates.extend(list);
        }
        for class in &el.classes {
            if let Some(list) = self.by_class.get(class) {
                candidates.extend(list);
            }
        }
        let tag_key = if el.svg {
            el.tag.to_ascii_lowercase()
        } else {
            el.tag.clone()
        };
        if let Some(list) = self.by_tag.get(&tag_key) {
            candidates.extend(list);
        }
        // An element with a repeated class would otherwise match a rule twice.
        candidates.sort_unstable();
        candidates.dedup();

        for index in candidates {
            let rule = &self.rules[index];
            if !rule.selector.matches(dom, node) {
                continue;
            }
            let key = (u64::from(rule.origin as u8) << 60)
                | (u64::from(rule.selector.specificity) << 28)
                | u64::from(rule.order);
            match rule.selector.pseudo_element {
                None => out.element.push((key, rule.declarations.clone())),
                Some(pe) => out.pseudo.push((pe, key, rule.declarations.clone())),
            }
        }
        out.element.sort_by_key(|(key, _)| *key);
        out.pseudo.sort_by_key(|(_, key, _)| *key);
        out
    }

    /// Computes the style of an element from its matched rules and inline style.
    pub fn element_style(&self, matched: &Matched, inline: Option<&str>, parent: &Style) -> Style {
        let mut lists: Vec<Rc<Vec<Declaration>>> =
            matched.element.iter().map(|(_, d)| d.clone()).collect();
        if let Some(css) = inline {
            let (declarations, _) = super::sheet::parse_declarations(&syntax::parse(css));
            lists.push(Rc::new(declarations));
        }
        self.compute(parent, &lists)
    }

    /// Computes the style of a pseudo-element, or `None` when no rule targets it.
    pub fn pseudo_style(
        &self,
        matched: &Matched,
        pseudo: PseudoElement,
        element_style: &Style,
    ) -> Option<Style> {
        let lists: Vec<Rc<Vec<Declaration>>> = matched
            .pseudo
            .iter()
            .filter(|(pe, _, _)| *pe == pseudo)
            .map(|(_, _, d)| d.clone())
            .collect();
        (!lists.is_empty()).then(|| self.compute(element_style, &lists))
    }

    /// Applies ordered declaration lists on top of the inherited style.
    fn compute(&self, parent: &Style, lists: &[Rc<Vec<Declaration>>]) -> Style {
        let mut style = Style::inherit(parent);

        // Normal declarations in order, then `!important` ones in order.
        let ordered: Vec<&Declaration> = lists
            .iter()
            .flat_map(|list| list.iter())
            .filter(|d| !d.important)
            .chain(
                lists
                    .iter()
                    .flat_map(|list| list.iter())
                    .filter(|d| d.important),
            )
            .collect();

        // Custom properties first: `var()` may reference any of them.
        let mut custom: Option<HashMap<String, Vec<Tok>>> = None;
        for declaration in &ordered {
            if declaration.name.starts_with("--") {
                custom
                    .get_or_insert_with(|| (*style.custom).clone())
                    .insert(declaration.name.clone(), declaration.value.clone());
            }
        }
        if let Some(custom) = custom {
            style.custom = Rc::new(custom);
        }

        // Font size and direction next: `em` lengths in other properties
        // depend on the font size, and logical properties on the direction.
        for pass in 0..2 {
            for declaration in &ordered {
                let name = declaration.name.as_str();
                if name.starts_with("--") {
                    continue;
                }
                let first_pass = matches!(name, "font-size" | "font" | "direction");
                if pass == 0 && !first_pass {
                    continue;
                }
                let resolved;
                let value = if props::contains_var(&declaration.value) {
                    match props::substitute_vars(&declaration.value, &style, 0) {
                        Some(v) => {
                            resolved = v;
                            &resolved
                        }
                        None => {
                            if pass == 1 {
                                diag::warn(format!(
                                    "unresolved var() in `{name}`; declaration ignored"
                                ));
                            }
                            continue;
                        }
                    }
                } else {
                    &declaration.value
                };
                let rtl = style.direction == Direction::Rtl;
                let ok = match logical::expand(name, value, rtl) {
                    Some(physical) => {
                        // Every part is applied even when one fails, as a
                        // shorthand would set what it could parse.
                        !physical.is_empty()
                            && physical.iter().fold(true, |ok, (name, value)| {
                                props::apply(&mut style, parent, self.root_font_size, name, value)
                                    && ok
                            })
                    }
                    None => props::apply(&mut style, parent, self.root_font_size, name, value),
                };
                if !ok && pass == 1 {
                    diag::warn(format!(
                        "ignored unsupported declaration `{}: {}`",
                        name,
                        syntax::to_css(value)
                    ));
                }
            }
        }
        style
    }

    /// Computes the page context for a page of the given name and position.
    pub fn page_style(&self, name: Option<&str>, first: bool, right: bool) -> PageStyle {
        let mut matching: Vec<(u32, usize)> = self
            .page_rules
            .iter()
            .enumerate()
            .filter(|(_, (selector, _, _))| {
                selector.name.as_deref().is_none_or(|n| Some(n) == name)
                    && (!selector.first || first)
                    && (!selector.left || !right)
                    && (!selector.right || right)
                    && !selector.blank
            })
            .map(|(index, (selector, _, _))| (selector.specificity(), index))
            .collect();
        matching.sort();

        let base = Style::default();
        let lists: Vec<Rc<Vec<Declaration>>> = matching
            .iter()
            .map(|(_, index)| Rc::new(self.page_rules[*index].1.clone()))
            .collect();
        // Page contexts use `margin: 75px` unless the author says otherwise.
        let mut defaults = vec![Rc::new(vec![Declaration {
            name: "margin".into(),
            value: syntax::parse("75px"),
            important: false,
        }])];
        defaults.extend(lists.iter().cloned());
        let style = self.compute(&base, &defaults);

        let mut size = (210.0 * PT_PER_MM, 297.0 * PT_PER_MM);
        for list in &lists {
            for declaration in list.iter().filter(|d| d.name == "size") {
                match parse_page_size(&declaration.value) {
                    Some(parsed) => size = parsed,
                    None => diag::warn(format!(
                        "ignored unsupported page size `{}`",
                        syntax::to_css(&declaration.value)
                    )),
                }
            }
        }

        let mut margin_boxes = Vec::new();
        for kind in MarginBox::ALL {
            let lists: Vec<Rc<Vec<Declaration>>> = matching
                .iter()
                .flat_map(|(_, index)| self.page_rules[*index].2.iter())
                .filter(|(k, _)| *k == kind)
                .map(|(_, declarations)| Rc::new(declarations.clone()))
                .collect();
            if lists.is_empty() {
                continue;
            }
            let mut defaults = vec![Rc::new(margin_box_defaults(kind))];
            defaults.extend(lists);
            margin_boxes.push((kind, Rc::new(self.compute(&style, &defaults))));
        }

        let resolve = |len: Len, base: f32| len.or_zero(base);
        PageStyle {
            width: size.0,
            height: size.1,
            margin: [
                resolve(style.margin[0], size.1),
                resolve(style.margin[1], size.0),
                resolve(style.margin[2], size.1),
                resolve(style.margin[3], size.0),
            ],
            style: Rc::new(style),
            margin_boxes,
        }
    }
}

/// The computed page context: geometry plus the styles of its margin boxes.
#[derive(Clone, Debug)]
pub struct PageStyle {
    pub width: f32,
    pub height: f32,
    /// `[top, right, bottom, left]` in points.
    pub margin: [f32; 4],
    pub style: Rc<Style>,
    pub margin_boxes: Vec<(MarginBox, Rc<Style>)>,
}

impl PageStyle {
    pub fn content_width(&self) -> f32 {
        (self.width - self.margin[1] - self.margin[3]).max(0.0)
    }

    pub fn content_height(&self) -> f32 {
        (self.height - self.margin[0] - self.margin[2]).max(0.0)
    }
}

/// Default alignment of each margin box, per CSS Paged Media.
fn margin_box_defaults(kind: MarginBox) -> Vec<Declaration> {
    let (text_align, vertical_align) = match kind {
        MarginBox::TopLeftCorner | MarginBox::BottomLeftCorner => ("right", "middle"),
        MarginBox::TopRightCorner | MarginBox::BottomRightCorner => ("left", "middle"),
        MarginBox::TopLeft | MarginBox::BottomLeft => ("left", "middle"),
        MarginBox::TopCenter | MarginBox::BottomCenter => ("center", "middle"),
        MarginBox::TopRight | MarginBox::BottomRight => ("right", "middle"),
        MarginBox::LeftTop | MarginBox::RightTop => ("center", "top"),
        MarginBox::LeftMiddle | MarginBox::RightMiddle => ("center", "middle"),
        MarginBox::LeftBottom | MarginBox::RightBottom => ("center", "bottom"),
    };
    let declaration = |name: &str, value: &str| Declaration {
        name: name.into(),
        value: syntax::parse(value),
        important: false,
    };
    vec![
        declaration("display", "block"),
        declaration("margin", "0"),
        declaration("text-align", text_align),
        declaration("vertical-align", vertical_align),
    ]
}

fn parse_page_size(value: &[Tok]) -> Option<(f32, f32)> {
    let units = Units {
        em: 16.0 * PX,
        rem: 16.0 * PX,
    };
    let mut lengths = Vec::new();
    let mut named: Option<(f32, f32)> = None;
    let mut landscape = None;
    for tok in value.iter().filter(|t| **t != Tok::Whitespace) {
        match tok {
            Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "landscape" => landscape = Some(true),
                "portrait" => landscape = Some(false),
                "auto" => {}
                "a5" => named = Some((148.0, 210.0)),
                "a4" => named = Some((210.0, 297.0)),
                "a3" => named = Some((297.0, 420.0)),
                "b5" => named = Some((176.0, 250.0)),
                "b4" => named = Some((250.0, 353.0)),
                "jis-b5" => named = Some((182.0, 257.0)),
                "jis-b4" => named = Some((257.0, 364.0)),
                "letter" => named = Some((215.9, 279.4)),
                "legal" => named = Some((215.9, 355.6)),
                "ledger" => named = Some((279.4, 431.8)),
                _ => return None,
            },
            _ => lengths.push(values::length(tok, units)?),
        }
    }
    let (mut w, mut h) = match (lengths.as_slice(), named) {
        ([w], None) => (*w, *w),
        ([w, h], None) => (*w, *h),
        ([], Some((w, h))) => (w * PT_PER_MM, h * PT_PER_MM),
        ([], None) => (210.0 * PT_PER_MM, 297.0 * PT_PER_MM),
        _ => return None,
    };
    match landscape {
        Some(true) if h > w => std::mem::swap(&mut w, &mut h),
        Some(false) if w > h => std::mem::swap(&mut w, &mut h),
        _ => {}
    }
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Color, Display, TextAlign};

    fn style_of(html: &str, css: &str, tag: &str) -> Style {
        let dom = Dom::parse(html);
        let mut stylist = Stylist::new();
        stylist.add_author_sheet(css);
        let mut chain = Vec::new();
        let mut current = dom.find_tag(tag);
        while let Some(node) = current {
            chain.push(node);
            current = dom.parent_element(node);
        }
        let mut style = Style::default();
        for node in chain.into_iter().rev() {
            let matched = stylist.matched(&dom, node);
            let inline = dom.element(node).and_then(|el| el.attr("style"));
            style = stylist.element_style(&matched, inline, &style);
        }
        style
    }

    #[test]
    fn specificity_order_and_importance() {
        let css = "p { color: red } .x { color: blue } p.x { color: green } p { color: black !important }";
        assert_eq!(style_of("<p class=x>t</p>", css, "p").color, Color::BLACK);
        let css = "#a { color: blue } p.x.x { color: green }";
        assert_eq!(
            style_of("<p id=a class=x>t</p>", css, "p").color,
            Color::rgb(0, 0, 255)
        );
    }

    #[test]
    fn inline_style_wins_and_em_uses_own_font_size() {
        let s = style_of(
            "<p style='font-size:20pt; margin-top:2em'>t</p>",
            "p { margin-top: 1pt; font-size: 10pt }",
            "p",
        );
        assert_eq!(s.font_size, 20.0);
        assert_eq!(s.margin[0], Len::Abs(40.0));
    }

    #[test]
    fn ua_defaults_and_inheritance() {
        let s = style_of(
            "<body><div><b>t</b></div></body>",
            "body { color: #123456; text-align: center }",
            "b",
        );
        assert_eq!(s.font_weight, 700);
        assert_eq!(s.color, Color::rgb(0x12, 0x34, 0x56));
        assert_eq!(s.text_align, TextAlign::Center);
        assert_eq!(s.display, Display::Inline);
        assert_eq!(
            style_of("<title>x</title>", "", "title").display,
            Display::None
        );
    }

    #[test]
    fn custom_properties_inherit() {
        let s = style_of(
            "<section style='--value-size:12pt'><b>t</b></section>",
            "b { font: 500 var(--value-size)/1.22 Brand }",
            "b",
        );
        assert_eq!(s.font_size, 12.0);
        assert_eq!(s.font_weight, 500);
    }

    #[test]
    fn page_styles() {
        let mut stylist = Stylist::new();
        stylist.add_author_sheet(
            "@page { size:A4; margin:24mm 12mm 35mm; @bottom-left { content:\"x\"; font:500 6pt/8pt Brand } }\
             @page cover { margin:0; @bottom-left { content:none } } @page :first { margin-top: 10mm }",
        );
        let page = stylist.page_style(None, false, true);
        assert!((page.width - 595.276).abs() < 0.01);
        assert!((page.margin[0] - 24.0 * PT_PER_MM).abs() < 0.01);
        assert!((page.margin[3] - 12.0 * PT_PER_MM).abs() < 0.01);
        assert_eq!(page.margin_boxes.len(), 1);
        assert_eq!(page.margin_boxes[0].1.font_size, 6.0);
        let cover = stylist.page_style(Some("cover"), false, true);
        assert_eq!(cover.margin, [0.0; 4]);
        assert_eq!(cover.margin_boxes[0].1.content, crate::style::Content::None);
        let first = stylist.page_style(None, true, true);
        assert!((first.margin[0] - 10.0 * PT_PER_MM).abs() < 0.01);
        assert_eq!(
            parse_page_size(&syntax::parse("A4 landscape")).map(|s| s.0 > s.1),
            Some(true)
        );
    }
}
