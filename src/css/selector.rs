//! Selector parsing, specificity and matching against the arena DOM.

use super::syntax::{self, Tok};
use crate::dom::{Dom, NodeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    Before,
    After,
    Marker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    NextSibling,
    SubsequentSibling,
}

#[derive(Debug, Clone)]
pub enum AttrOp {
    Exists,
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Debug, Clone)]
pub struct AttrSelector {
    pub name: String,
    pub op: AttrOp,
    pub value: String,
}

#[derive(Debug, Clone)]
pub enum Pseudo {
    FirstChild,
    LastChild,
    OnlyChild,
    /// `an+b`, counted from the start or (when `from_end`) the end; `of_type`
    /// restricts the count to siblings sharing the element's tag.
    Nth {
        a: i32,
        b: i32,
        from_end: bool,
        of_type: bool,
    },
    Root,
    Empty,
    Link,
    /// `:dir(ltr)` / `:dir(rtl)`, true for `rtl`: the directionality the
    /// HTML `dir` attribute gives the element (HTML §3.2.6.4), not the CSS
    /// `direction` property.
    Dir(bool),
    Not(Vec<Selector>),
    /// `:is()`, `:where()` and `:matches()`.
    Is(Vec<Selector>),
    Has(Vec<(Combinator, Selector)>),
    /// A pseudo-class that can never match in paged output (`:hover`, ...).
    Never,
}

#[derive(Debug, Clone, Default)]
pub struct Compound {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<AttrSelector>,
    pub pseudos: Vec<Pseudo>,
}

/// A complex selector stored right to left: `parts[0]` is the subject and each
/// following entry is reached through the combinator stored beside it.
#[derive(Debug, Clone)]
pub struct Selector {
    pub subject: Compound,
    pub ancestors: Vec<(Combinator, Compound)>,
    pub pseudo_element: Option<PseudoElement>,
    pub specificity: u32,
}

/// Parses a comma-separated selector list. Returns `None` when any selector is
/// invalid, which invalidates the whole rule as CSS requires.
pub fn parse_list(tokens: &[Tok]) -> Option<Vec<Selector>> {
    let parts = syntax::split_commas(tokens);
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        out.push(parse_complex(part)?.1);
    }
    (!out.is_empty()).then_some(out)
}

/// Parses a forgiving list (used by `:is()`/`:not()`): invalid entries are dropped.
fn parse_forgiving(tokens: &[Tok]) -> Vec<Selector> {
    syntax::split_commas(tokens)
        .into_iter()
        .filter_map(|part| parse_complex(part).map(|(_, s)| s))
        .collect()
}

fn parse_relative_list(tokens: &[Tok]) -> Vec<(Combinator, Selector)> {
    syntax::split_commas(tokens)
        .into_iter()
        .filter_map(|part| {
            let (lead, sel) = parse_complex(part)?;
            Some((lead.unwrap_or(Combinator::Descendant), sel))
        })
        .collect()
}

/// Parses one complex selector, returning an optional leading combinator
/// (only meaningful for relative selectors inside `:has()`).
fn parse_complex(tokens: &[Tok]) -> Option<(Option<Combinator>, Selector)> {
    let tokens = syntax::trim(tokens);
    if tokens.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut leading = None;
    if let Some(c) = combinator_at(tokens, i) {
        leading = Some(c);
        i += 1;
        while tokens.get(i) == Some(&Tok::Whitespace) {
            i += 1;
        }
    }

    // Left to right: (combinator leading to this compound, compound).
    let mut chain: Vec<(Option<Combinator>, Compound)> = Vec::new();
    let mut pseudo_element = None;
    let mut pending: Option<Combinator> = None;
    while i < tokens.len() {
        let (compound, pe, next) = parse_compound(tokens, i)?;
        if pseudo_element.is_some() {
            // Nothing may follow a pseudo-element.
            return None;
        }
        pseudo_element = pe;
        chain.push((pending.take(), compound));
        i = next;

        let mut saw_space = false;
        while tokens.get(i) == Some(&Tok::Whitespace) {
            saw_space = true;
            i += 1;
        }
        if i >= tokens.len() {
            break;
        }
        if let Some(c) = combinator_at(tokens, i) {
            pending = Some(c);
            i += 1;
            while tokens.get(i) == Some(&Tok::Whitespace) {
                i += 1;
            }
        } else if saw_space {
            pending = Some(Combinator::Descendant);
        } else {
            return None;
        }
    }
    if pending.is_some() || chain.is_empty() {
        return None;
    }

    let mut specificity = chain
        .iter()
        .map(|(_, c)| compound_specificity(c))
        .sum::<u32>();
    if pseudo_element.is_some() {
        specificity += 1;
    }
    let (subject_comb, subject) = chain.pop()?;
    let mut ancestors = Vec::with_capacity(chain.len());
    let mut comb = subject_comb;
    while let Some((next_comb, compound)) = chain.pop() {
        ancestors.push((comb?, compound));
        comb = next_comb;
    }
    Some((
        leading,
        Selector {
            subject,
            ancestors,
            pseudo_element,
            specificity,
        },
    ))
}

fn combinator_at(tokens: &[Tok], i: usize) -> Option<Combinator> {
    match tokens.get(i)? {
        Tok::Delim('>') => Some(Combinator::Child),
        Tok::Delim('+') => Some(Combinator::NextSibling),
        Tok::Delim('~') => Some(Combinator::SubsequentSibling),
        _ => None,
    }
}

fn parse_compound(
    tokens: &[Tok],
    mut i: usize,
) -> Option<(Compound, Option<PseudoElement>, usize)> {
    let mut compound = Compound::default();
    let mut pseudo_element = None;
    let start = i;
    loop {
        match tokens.get(i) {
            Some(Tok::Ident(name)) if i == start => {
                compound.tag = Some(name.to_ascii_lowercase());
                i += 1;
            }
            Some(Tok::Delim('*')) if i == start => i += 1,
            Some(Tok::Hash(id)) => {
                compound.id = Some(id.clone());
                i += 1;
            }
            Some(Tok::Delim('.')) => {
                let name = tokens.get(i + 1)?.as_ident()?;
                compound.classes.push(name.to_string());
                i += 2;
            }
            Some(Tok::Block('[', inner)) => {
                compound.attrs.push(parse_attr(inner)?);
                i += 1;
            }
            Some(Tok::Colon) => {
                if tokens.get(i + 1) == Some(&Tok::Colon) {
                    let name = tokens.get(i + 2)?.as_ident()?.to_ascii_lowercase();
                    pseudo_element = Some(match name.as_str() {
                        "before" => PseudoElement::Before,
                        "after" => PseudoElement::After,
                        "marker" => PseudoElement::Marker,
                        _ => return None,
                    });
                    i += 3;
                    continue;
                }
                match tokens.get(i + 1)? {
                    Tok::Ident(name) => {
                        let name = name.to_ascii_lowercase();
                        match name.as_str() {
                            // CSS 2 single-colon pseudo-elements.
                            "before" => pseudo_element = Some(PseudoElement::Before),
                            "after" => pseudo_element = Some(PseudoElement::After),
                            _ => compound.pseudos.push(simple_pseudo(&name)?),
                        }
                    }
                    Tok::Function(name, args) => {
                        compound.pseudos.push(functional_pseudo(name, args)?);
                    }
                    _ => return None,
                }
                i += 2;
            }
            _ => break,
        }
    }
    (i > start).then_some((compound, pseudo_element, i))
}

fn simple_pseudo(name: &str) -> Option<Pseudo> {
    let nth = |a, b, from_end, of_type| Pseudo::Nth {
        a,
        b,
        from_end,
        of_type,
    };
    Some(match name {
        "first-child" => Pseudo::FirstChild,
        "last-child" => Pseudo::LastChild,
        "only-child" => Pseudo::OnlyChild,
        "first-of-type" => nth(0, 1, false, true),
        "last-of-type" => nth(0, 1, true, true),
        "root" => Pseudo::Root,
        "empty" => Pseudo::Empty,
        "link" | "any-link" => Pseudo::Link,
        "hover" | "active" | "focus" | "focus-visible" | "focus-within" | "visited" | "target"
        | "checked" | "disabled" | "enabled" => Pseudo::Never,
        _ => return None,
    })
}

fn functional_pseudo(name: &str, args: &[Tok]) -> Option<Pseudo> {
    let nth = |from_end, of_type| {
        parse_nth(args).map(|(a, b)| Pseudo::Nth {
            a,
            b,
            from_end,
            of_type,
        })
    };
    match name {
        "not" => Some(Pseudo::Not(parse_forgiving(args))),
        "dir" => match syntax::trim(args) {
            [Tok::Ident(dir)] if dir.eq_ignore_ascii_case("ltr") => Some(Pseudo::Dir(false)),
            [Tok::Ident(dir)] if dir.eq_ignore_ascii_case("rtl") => Some(Pseudo::Dir(true)),
            _ => None,
        },
        "is" | "where" | "matches" => Some(Pseudo::Is(parse_forgiving(args))),
        "has" => Some(Pseudo::Has(parse_relative_list(args))),
        "nth-child" => nth(false, false),
        "nth-last-child" => nth(true, false),
        "nth-of-type" => nth(false, true),
        "nth-last-of-type" => nth(true, true),
        _ => None,
    }
}

/// Parses the `an+b` microsyntax.
fn parse_nth(args: &[Tok]) -> Option<(i32, i32)> {
    // Rebuild the text from tokens: the tokenizer folds the sign of `+1` into
    // the number, so restore it when it follows the `n`.
    let mut text = String::new();
    for tok in syntax::trim(args) {
        match tok {
            Tok::Whitespace => {}
            Tok::Number(n) => {
                if *n >= 0.0 && text.ends_with('n') {
                    text.push('+');
                }
                text.push_str(&(*n as i32).to_string());
            }
            Tok::Dimension(n, unit) => {
                text.push_str(&(*n as i32).to_string());
                text.push_str(unit);
            }
            Tok::Ident(s) => text.push_str(&s.to_ascii_lowercase()),
            Tok::Delim(c) => text.push(*c),
            _ => return None,
        }
    }
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    match text.find('n') {
        None => text.parse().ok().map(|b| (0, b)),
        Some(n_pos) => {
            let a = match &text[..n_pos] {
                "" | "+" => 1,
                "-" => -1,
                other => other.parse().ok()?,
            };
            let rest = &text[n_pos + 1..];
            let b = if rest.is_empty() {
                0
            } else {
                rest.trim_start_matches('+').parse().ok()?
            };
            Some((a, b))
        }
    }
}

fn parse_attr(inner: &[Tok]) -> Option<AttrSelector> {
    let inner = syntax::trim(inner);
    let name = inner.first()?.as_ident()?.to_ascii_lowercase();
    let rest = syntax::trim(&inner[1..]);
    if rest.is_empty() {
        return Some(AttrSelector {
            name,
            op: AttrOp::Exists,
            value: String::new(),
        });
    }
    let (op, consumed) = match (rest.first()?, rest.get(1)) {
        (Tok::Delim('='), _) => (AttrOp::Equals, 1),
        (Tok::Delim('~'), Some(Tok::Delim('='))) => (AttrOp::Includes, 2),
        (Tok::Delim('|'), Some(Tok::Delim('='))) => (AttrOp::DashMatch, 2),
        (Tok::Delim('^'), Some(Tok::Delim('='))) => (AttrOp::Prefix, 2),
        (Tok::Delim('$'), Some(Tok::Delim('='))) => (AttrOp::Suffix, 2),
        (Tok::Delim('*'), Some(Tok::Delim('='))) => (AttrOp::Substring, 2),
        _ => return None,
    };
    let value = match syntax::trim(&rest[consumed..]).first()? {
        Tok::Str(s) | Tok::Ident(s) => s.clone(),
        Tok::Number(n) => n.to_string(),
        _ => return None,
    };
    Some(AttrSelector { name, op, value })
}

const ID: u32 = 1 << 20;
const CLASS: u32 = 1 << 10;
const TYPE: u32 = 1;

fn compound_specificity(c: &Compound) -> u32 {
    let mut total = 0;
    if c.id.is_some() {
        total += ID;
    }
    total += CLASS * (c.classes.len() + c.attrs.len()) as u32;
    if c.tag.is_some() {
        total += TYPE;
    }
    for pseudo in &c.pseudos {
        total += match pseudo {
            Pseudo::Not(list) | Pseudo::Is(list) => {
                list.iter().map(|s| s.specificity).max().unwrap_or(0)
            }
            Pseudo::Has(list) => list.iter().map(|(_, s)| s.specificity).max().unwrap_or(0),
            _ => CLASS,
        };
    }
    total
}

impl Selector {
    /// Whether `node` is the subject of this selector (pseudo-element ignored).
    pub fn matches(&self, dom: &Dom, node: NodeId) -> bool {
        matches_compound(&self.subject, dom, node) && self.matches_ancestors(dom, node, 0)
    }

    fn matches_ancestors(&self, dom: &Dom, node: NodeId, index: usize) -> bool {
        let Some((combinator, compound)) = self.ancestors.get(index) else {
            return true;
        };
        match combinator {
            Combinator::Child => dom.parent_element(node).is_some_and(|p| {
                matches_compound(compound, dom, p) && self.matches_ancestors(dom, p, index + 1)
            }),
            Combinator::Descendant => {
                let mut current = dom.parent_element(node);
                while let Some(p) = current {
                    if matches_compound(compound, dom, p)
                        && self.matches_ancestors(dom, p, index + 1)
                    {
                        return true;
                    }
                    current = dom.parent_element(p);
                }
                false
            }
            Combinator::NextSibling => dom.nodes[node].prev_el.is_some_and(|p| {
                matches_compound(compound, dom, p) && self.matches_ancestors(dom, p, index + 1)
            }),
            Combinator::SubsequentSibling => {
                let mut current = dom.nodes[node].prev_el;
                while let Some(p) = current {
                    if matches_compound(compound, dom, p)
                        && self.matches_ancestors(dom, p, index + 1)
                    {
                        return true;
                    }
                    current = dom.nodes[p].prev_el;
                }
                false
            }
        }
    }
}

fn matches_compound(c: &Compound, dom: &Dom, node: NodeId) -> bool {
    let Some(el) = dom.element(node) else {
        return false;
    };
    if let Some(tag) = &c.tag {
        let same = if el.svg {
            el.tag.eq_ignore_ascii_case(tag)
        } else {
            el.tag == *tag
        };
        if !same {
            return false;
        }
    }
    if let Some(id) = &c.id
        && el.id.as_deref() != Some(id.as_str())
    {
        return false;
    }
    if !c
        .classes
        .iter()
        .all(|class| el.classes.iter().any(|k| k == class))
    {
        return false;
    }
    for attr in &c.attrs {
        let Some(actual) = el.attr(&attr.name) else {
            return false;
        };
        let expected = attr.value.as_str();
        let ok = match attr.op {
            AttrOp::Exists => true,
            AttrOp::Equals => actual == expected,
            AttrOp::Includes => actual.split_ascii_whitespace().any(|w| w == expected),
            AttrOp::DashMatch => {
                actual == expected
                    || actual
                        .strip_prefix(expected)
                        .is_some_and(|rest| rest.starts_with('-'))
            }
            AttrOp::Prefix => !expected.is_empty() && actual.starts_with(expected),
            AttrOp::Suffix => !expected.is_empty() && actual.ends_with(expected),
            AttrOp::Substring => !expected.is_empty() && actual.contains(expected),
        };
        if !ok {
            return false;
        }
    }
    c.pseudos.iter().all(|p| matches_pseudo(p, dom, node))
}

fn matches_pseudo(pseudo: &Pseudo, dom: &Dom, node: NodeId) -> bool {
    let n = &dom.nodes[node];
    match pseudo {
        Pseudo::FirstChild => n.el_index == 1,
        Pseudo::LastChild => n.el_index == n.el_count,
        Pseudo::OnlyChild => n.el_count == 1,
        Pseudo::Nth {
            a,
            b,
            from_end,
            of_type,
        } => {
            let index = if *of_type {
                let tag = &dom.element(node).expect("element").tag;
                let mut count = 1;
                let mut current = if *from_end { n.next_el } else { n.prev_el };
                while let Some(s) = current {
                    if dom.element(s).is_some_and(|e| &e.tag == tag) {
                        count += 1;
                    }
                    current = if *from_end {
                        dom.nodes[s].next_el
                    } else {
                        dom.nodes[s].prev_el
                    };
                }
                count
            } else if *from_end {
                (n.el_count - n.el_index + 1) as i32
            } else {
                n.el_index as i32
            };
            nth_matches(*a, *b, index)
        }
        Pseudo::Root => dom.parent_element(node).is_none(),
        Pseudo::Empty => n.children.iter().all(|&c| match &dom.nodes[c].data {
            crate::dom::NodeData::Text(t) => t.is_empty(),
            _ => false,
        }),
        Pseudo::Link => dom.element(node).is_some_and(|el| {
            matches!(el.tag.as_str(), "a" | "area" | "link") && el.attr("href").is_some()
        }),
        Pseudo::Not(list) => !list.iter().any(|s| s.matches(dom, node)),
        Pseudo::Is(list) => list.iter().any(|s| s.matches(dom, node)),
        Pseudo::Has(list) => list
            .iter()
            .any(|(comb, sel)| has_match(*comb, sel, dom, node)),
        Pseudo::Dir(rtl) => is_rtl(dom, node) == *rtl,
        Pseudo::Never => false,
    }
}

/// The directionality of an element from the `dir` attributes of itself and
/// its ancestors: `auto` (and a `<bdi>` without one) takes the direction of
/// the first strong character of its text, and a document with none is
/// left to right.
fn is_rtl(dom: &Dom, node: NodeId) -> bool {
    let mut current = Some(node);
    while let Some(id) = current {
        if let Some(el) = dom.element(id) {
            let dir = el.attr("dir").map(str::trim);
            let auto = match dir {
                Some(dir) if dir.eq_ignore_ascii_case("rtl") => return true,
                Some(dir) if dir.eq_ignore_ascii_case("ltr") => return false,
                Some(dir) => dir.eq_ignore_ascii_case("auto"),
                None => el.tag == "bdi",
            };
            if auto {
                let text = dom.text_content(id);
                return unicode_bidi::get_base_direction(text.as_str())
                    == unicode_bidi::Direction::Rtl;
            }
        }
        current = dom.parent_element(id);
    }
    false
}

fn nth_matches(a: i32, b: i32, index: i32) -> bool {
    if a == 0 {
        return index == b;
    }
    let diff = index - b;
    diff % a == 0 && diff / a >= 0
}

/// Relative selector matching for `:has()`.
///
/// The candidate set is scoped by the leading combinator. Compounds to the
/// left of the candidate are not re-anchored to `anchor`, which only matters
/// for multi-compound arguments such as `:has(> a b)`.
fn has_match(comb: Combinator, sel: &Selector, dom: &Dom, anchor: NodeId) -> bool {
    match comb {
        Combinator::Child => dom.child_elements(anchor).any(|c| sel.matches(dom, c)),
        Combinator::Descendant => any_descendant(dom, anchor, &|n| sel.matches(dom, n)),
        Combinator::NextSibling => dom.nodes[anchor]
            .next_el
            .is_some_and(|s| sel.matches(dom, s)),
        Combinator::SubsequentSibling => {
            let mut current = dom.nodes[anchor].next_el;
            while let Some(s) = current {
                if sel.matches(dom, s) {
                    return true;
                }
                current = dom.nodes[s].next_el;
            }
            false
        }
    }
}

fn any_descendant(dom: &Dom, node: NodeId, pred: &dyn Fn(NodeId) -> bool) -> bool {
    dom.child_elements(node)
        .any(|c| pred(c) || any_descendant(dom, c, pred))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_match(html: &str, selector: &str) -> Vec<String> {
        let dom = Dom::parse(html);
        let list = parse_list(&syntax::parse(selector)).expect("valid selector");
        (0..dom.nodes.len())
            .filter(|&n| list.iter().any(|s| s.matches(&dom, n)))
            .filter_map(|n| dom.element(n))
            .map(|el| match &el.id {
                Some(id) => format!("{}#{}", el.tag, id),
                None => el.tag.clone(),
            })
            .collect()
    }

    const DOC: &str = "<div class='a'><p id=p1>x</p><p id=p2>y</p><span id=s>z</span></div>\
                       <table id=t><tfoot><tr><td id=c1></td><td id=c2></td></tr></tfoot></table>\
                       <h2 id=h></h2><ul id=u></ul>";

    #[test]
    fn combinators() {
        assert_eq!(first_match(DOC, ".a > p + p"), vec!["p#p2"]);
        assert_eq!(first_match(DOC, "div span"), vec!["span#s"]);
        assert_eq!(first_match(DOC, "p ~ span"), vec!["span#s"]);
    }

    #[test]
    fn structural_pseudos() {
        assert_eq!(first_match(DOC, "p:first-child"), vec!["p#p1"]);
        assert_eq!(first_match(DOC, "td:nth-child(2)"), vec!["td#c2"]);
        assert_eq!(first_match(DOC, "td:not(:last-child)"), vec!["td#c1"]);
        assert_eq!(first_match(DOC, ".a :last-child"), vec!["span#s"]);
    }

    #[test]
    fn functional_pseudos() {
        assert_eq!(first_match(DOC, "table:has(tfoot)"), vec!["table#t"]);
        assert_eq!(first_match(DOC, "p:has(+ span)"), vec!["p#p2"]);
        assert_eq!(first_match(DOC, ":is(h1,h2) + :is(ul,ol)"), vec!["ul#u"]);
    }

    #[test]
    fn specificity_and_pseudo_elements() {
        let list = parse_list(&syntax::parse(
            "#frais h2::after, ul li::marker, :is(h1,#x)",
        ))
        .unwrap();
        assert_eq!(list[0].pseudo_element, Some(PseudoElement::After));
        assert_eq!(list[0].specificity, ID + 2 * TYPE);
        assert_eq!(list[1].pseudo_element, Some(PseudoElement::Marker));
        assert_eq!(list[1].specificity, 3 * TYPE);
        assert_eq!(list[2].specificity, ID);
        assert!(parse_list(&syntax::parse("a >")).is_none());
        assert!(parse_list(&syntax::parse("a::bogus")).is_none());
    }

    #[test]
    fn nth_microsyntax() {
        assert_eq!(parse_nth(&syntax::parse("2n + 1")), Some((2, 1)));
        assert_eq!(parse_nth(&syntax::parse("-n+3")), Some((-1, 3)));
        assert_eq!(parse_nth(&syntax::parse("odd")), Some((2, 1)));
        assert_eq!(parse_nth(&syntax::parse("4")), Some((0, 4)));
    }
}
