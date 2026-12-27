//! An arena DOM built from html5ever's parse tree.
//!
//! The arena keeps the navigation data selector matching needs (element
//! siblings, element index) precomputed, so matching never walks text nodes.

use scraper::Html;

pub type NodeId = usize;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

#[derive(Debug)]
pub struct Element {
    /// Local name; lowercase for HTML elements, case-preserved for SVG.
    pub tag: String,
    pub svg: bool,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, String)>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug)]
pub enum NodeData {
    Document,
    Element(Element),
    Text(String),
}

#[derive(Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    /// Previous and next *element* siblings.
    pub prev_el: Option<NodeId>,
    pub next_el: Option<NodeId>,
    /// 1-based position among element siblings; 0 for non-elements.
    pub el_index: u32,
    /// Number of element siblings, including this one.
    pub el_count: u32,
    pub data: NodeData,
}

#[derive(Debug)]
pub struct Dom {
    pub nodes: Vec<Node>,
}

impl Dom {
    pub fn parse(html: &str) -> Dom {
        let parsed = Html::parse_document(html);
        let mut dom = Dom {
            nodes: vec![Node {
                parent: None,
                children: Vec::new(),
                prev_el: None,
                next_el: None,
                el_index: 0,
                el_count: 0,
                data: NodeData::Document,
            }],
        };
        dom.import(parsed.tree.root(), 0);
        dom.link_siblings();
        dom
    }

    fn import(&mut self, source: ego_tree_node::NodeRef<'_>, parent: NodeId) {
        for child in source.children() {
            let data = match child.value() {
                scraper::Node::Element(el) => {
                    let svg = &*el.name.ns == SVG_NS;
                    NodeData::Element(Element {
                        tag: if svg {
                            el.name().to_string()
                        } else {
                            el.name().to_ascii_lowercase()
                        },
                        svg,
                        id: el.id().map(str::to_string),
                        classes: el.classes().map(str::to_string).collect(),
                        attrs: el
                            .attrs()
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect(),
                    })
                }
                scraper::Node::Text(text) => NodeData::Text(text.to_string()),
                _ => continue,
            };
            let id = self.nodes.len();
            self.nodes.push(Node {
                parent: Some(parent),
                children: Vec::new(),
                prev_el: None,
                next_el: None,
                el_index: 0,
                el_count: 0,
                data,
            });
            self.nodes[parent].children.push(id);
            self.import(child, id);
        }
    }

    fn link_siblings(&mut self) {
        for parent in 0..self.nodes.len() {
            let elements: Vec<NodeId> = self.nodes[parent]
                .children
                .iter()
                .copied()
                .filter(|&c| matches!(self.nodes[c].data, NodeData::Element(_)))
                .collect();
            let count = elements.len() as u32;
            for (i, &id) in elements.iter().enumerate() {
                let node = &mut self.nodes[id];
                node.el_index = i as u32 + 1;
                node.el_count = count;
                node.prev_el = i.checked_sub(1).map(|p| elements[p]);
                node.next_el = elements.get(i + 1).copied();
            }
        }
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.nodes[id].data {
            NodeData::Element(el) => Some(el),
            _ => None,
        }
    }

    pub fn parent_element(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id]
            .parent
            .filter(|&p| matches!(self.nodes[p].data, NodeData::Element(_)))
    }

    pub fn child_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes[id]
            .children
            .iter()
            .copied()
            .filter(|&c| matches!(self.nodes[c].data, NodeData::Element(_)))
    }

    /// The `<html>` element.
    pub fn root_element(&self) -> Option<NodeId> {
        self.child_elements(0).next()
    }

    /// First element with the given tag in document order.
    pub fn find_tag(&self, tag: &str) -> Option<NodeId> {
        (0..self.nodes.len()).find(|&i| self.element(i).is_some_and(|el| el.tag == tag))
    }

    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.collect_text(id, &mut out);
        out
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        match &self.nodes[id].data {
            NodeData::Text(text) => out.push_str(text),
            _ => {
                for &child in &self.nodes[id].children {
                    self.collect_text(child, out);
                }
            }
        }
    }

    /// Serializes an inline `<svg>` subtree to standalone XML.
    pub fn serialize_svg(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.write_xml(id, true, &mut out);
        out
    }

    fn write_xml(&self, id: NodeId, root: bool, out: &mut String) {
        match &self.nodes[id].data {
            NodeData::Text(text) => escape_xml(text, false, out),
            NodeData::Element(el) => {
                out.push('<');
                out.push_str(&el.tag);
                let mut has_xmlns = false;
                for (name, value) in &el.attrs {
                    has_xmlns |= name == "xmlns";
                    // html5ever drops the prefix of `xlink:href`; restore plain `href`.
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    escape_xml(value, true, out);
                    out.push('"');
                }
                if root && !has_xmlns {
                    out.push_str(" xmlns=\"");
                    out.push_str(SVG_NS);
                    out.push('"');
                }
                out.push('>');
                for &child in &self.nodes[id].children {
                    self.write_xml(child, false, out);
                }
                out.push_str("</");
                out.push_str(&el.tag);
                out.push('>');
            }
            NodeData::Document => {}
        }
    }
}

fn escape_xml(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// `scraper` re-exports the tree but not the node handle type under a stable
/// path, so name it once here.
mod ego_tree_node {
    pub type NodeRef<'a> = ego_tree::NodeRef<'a, scraper::Node>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_sibling_links() {
        let dom = Dom::parse("<p>a</p> text <div id=x class='a b'>c</div>");
        let body = dom.find_tag("body").unwrap();
        let kids: Vec<_> = dom.child_elements(body).collect();
        assert_eq!(kids.len(), 2);
        assert_eq!(dom.nodes[kids[0]].next_el, Some(kids[1]));
        assert_eq!(dom.nodes[kids[1]].el_index, 2);
        let div = dom.element(kids[1]).unwrap();
        assert_eq!(div.id.as_deref(), Some("x"));
        assert_eq!(div.classes, vec!["a", "b"]);
    }

    #[test]
    fn serializes_inline_svg() {
        let dom = Dom::parse("<svg viewBox='0 0 1 1'><path d='M0 0'/></svg>");
        let svg = dom.find_tag("svg").unwrap();
        let xml = dom.serialize_svg(svg);
        assert!(xml.starts_with("<svg viewBox=\"0 0 1 1\" xmlns="), "{xml}");
        assert!(xml.contains("<path d=\"M0 0\"></path>"));
    }
}
