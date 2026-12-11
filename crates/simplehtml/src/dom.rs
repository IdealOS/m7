//! html5ever's tree builder writing into a plain arena: nodes in a `Vec`, a
//! handle is an index. This tree lives only while one document is normalized;
//! nothing outside the crate sees it.

use std::borrow::Cow;
use std::cell::{Ref, RefCell};

use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, LocalName, QualName, local_name, ns, parse_document};

pub struct Dom {
    pub nodes: Vec<DomNode>,
    /// The page is in quirks mode (no doctype, or a legacy one), where browsers
    /// read some CSS more loosely.
    pub quirks: bool,
}

pub struct DomNode {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub data: Data,
}

pub enum Data {
    Document,
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
    },
    Text(StrTendril),
    /// Comments, doctypes, processing instructions: kept only so handles stay valid.
    Other,
}

/// The document node's index.
pub const DOCUMENT: usize = 0;

impl Dom {
    pub fn parse(html: &str) -> Dom {
        let sink =
            Sink { dom: RefCell::new(Dom { nodes: vec![DomNode::new(Data::Document)], quirks: false }) };
        parse_document(sink, Default::default()).one(html)
    }

    /// The element's local name, if `i` is an HTML element. Elements in other
    /// namespaces (SVG, MathML) answer `None`.
    pub fn tag(&self, i: usize) -> Option<&LocalName> {
        match &self.nodes[i].data {
            Data::Element { name, .. } if name.ns == ns!(html) => Some(&name.local),
            _ => None,
        }
    }

    /// The local name of an element in another namespace (`svg`, `math`).
    pub fn foreign_name(&self, i: usize) -> Option<&str> {
        match &self.nodes[i].data {
            Data::Element { name, .. } if name.ns != ns!(html) => Some(&name.local),
            _ => None,
        }
    }

    /// An attribute's value, by its local name, without regard to namespace.
    pub fn attr(&self, i: usize, name: &str) -> Option<&str> {
        match &self.nodes[i].data {
            Data::Element { attrs, .. } => {
                attrs.iter().find(|a| &*a.name.local == name).map(|a| a.value.as_ref())
            }
            _ => None,
        }
    }

    /// The first element below `parent` with this tag, in document order.
    pub fn find(&self, parent: usize, tag: &LocalName) -> Option<usize> {
        self.descendants(parent).find(|&i| self.tag(i) == Some(tag))
    }

    /// Every node below `i`, in document order. Iterative, since a hostile
    /// page can nest thousands deep.
    pub fn descendants(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let mut stack: Vec<usize> = self.nodes[i].children.iter().rev().copied().collect();
        std::iter::from_fn(move || {
            let n = stack.pop()?;
            stack.extend(self.nodes[n].children.iter().rev());
            Some(n)
        })
    }

    /// All text inside `i`, in order.
    pub fn text(&self, i: usize, out: &mut String) {
        if let Data::Text(t) = &self.nodes[i].data {
            out.push_str(t);
        }
        for n in self.descendants(i) {
            if let Data::Text(t) = &self.nodes[n].data {
                out.push_str(t);
            }
        }
    }

    pub fn is_element(&self, i: usize, tag: LocalName) -> bool {
        self.tag(i) == Some(&tag)
    }

    pub fn body(&self) -> Option<usize> {
        self.find(DOCUMENT, &local_name!("body"))
    }

    fn detach(&mut self, child: usize) {
        if let Some(p) = self.nodes[child].parent.take() {
            self.nodes[p].children.retain(|&c| c != child);
        }
    }
}

impl DomNode {
    fn new(data: Data) -> DomNode {
        DomNode { parent: None, children: Vec::new(), data }
    }
}

struct Sink {
    dom: RefCell<Dom>,
}

impl Sink {
    fn push(&self, data: Data) -> usize {
        let mut dom = self.dom.borrow_mut();
        dom.nodes.push(DomNode::new(data));
        dom.nodes.len() - 1
    }

    /// Puts `child` into `parent` at `index`, joining text to a text node that
    /// is already beside it.
    fn insert(&self, parent: usize, index: usize, child: NodeOrText<usize>) {
        let node = match child {
            NodeOrText::AppendText(text) => {
                let mut dom = self.dom.borrow_mut();
                if index > 0 {
                    let before = dom.nodes[parent].children[index - 1];
                    if let Data::Text(t) = &mut dom.nodes[before].data {
                        t.push_tendril(&text);
                        return;
                    }
                }
                drop(dom);
                self.push(Data::Text(text))
            }
            NodeOrText::AppendNode(node) => node,
        };
        let mut dom = self.dom.borrow_mut();
        dom.detach(node);
        // Detaching may have moved the place (a node moved within its own parent).
        let index = index.min(dom.nodes[parent].children.len());
        dom.nodes[parent].children.insert(index, node);
        dom.nodes[node].parent = Some(parent);
    }
}

impl TreeSink for Sink {
    type Handle = usize;
    type Output = Dom;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Dom {
        self.dom.into_inner()
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> usize {
        DOCUMENT
    }

    fn elem_name<'a>(&'a self, target: &'a usize) -> Ref<'a, QualName> {
        Ref::map(self.dom.borrow(), |dom| match &dom.nodes[*target].data {
            Data::Element { name, .. } => name,
            // The tree builder asks only about elements it made.
            _ => unreachable!("elem_name of a node that isn't an element"),
        })
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _flags: ElementFlags) -> usize {
        self.push(Data::Element { name, attrs })
    }

    fn create_comment(&self, _text: StrTendril) -> usize {
        self.push(Data::Other)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> usize {
        self.push(Data::Other)
    }

    fn append(&self, parent: &usize, child: NodeOrText<usize>) {
        let end = self.dom.borrow().nodes[*parent].children.len();
        self.insert(*parent, end, child);
    }

    fn append_based_on_parent_node(&self, element: &usize, prev_element: &usize, child: NodeOrText<usize>) {
        if self.dom.borrow().nodes[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public: StrTendril, _system: StrTendril) {}

    // Template contents are never shown, so the template itself holds them.
    fn get_template_contents(&self, target: &usize) -> usize {
        *target
    }

    fn same_node(&self, x: &usize, y: &usize) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.dom.borrow_mut().quirks = mode == QuirksMode::Quirks;
    }

    fn append_before_sibling(&self, sibling: &usize, child: NodeOrText<usize>) {
        let (parent, index) = {
            let dom = self.dom.borrow();
            let Some(parent) = dom.nodes[*sibling].parent else { return };
            let index = dom.nodes[parent].children.iter().position(|c| c == sibling).unwrap_or(0);
            (parent, index)
        };
        self.insert(parent, index, child);
    }

    fn add_attrs_if_missing(&self, target: &usize, add: Vec<Attribute>) {
        let mut dom = self.dom.borrow_mut();
        if let Data::Element { attrs, .. } = &mut dom.nodes[*target].data {
            for a in add {
                if !attrs.iter().any(|b| b.name == a.name) {
                    attrs.push(a);
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &usize) {
        self.dom.borrow_mut().detach(*target);
    }

    fn reparent_children(&self, node: &usize, new_parent: &usize) {
        let mut dom = self.dom.borrow_mut();
        let children = std::mem::take(&mut dom.nodes[*node].children);
        for &c in &children {
            dom.nodes[c].parent = Some(*new_parent);
        }
        dom.nodes[*new_parent].children.extend(children);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(dom: &Dom, i: usize, out: &mut String) {
        match &dom.nodes[i].data {
            Data::Element { name, .. } => {
                out.push('<');
                out.push_str(&name.local);
                out.push('>');
                for &c in &dom.nodes[i].children {
                    outline(dom, c, out);
                }
                out.push_str("</>");
            }
            Data::Text(t) => out.push_str(t),
            Data::Document => {
                for &c in &dom.nodes[i].children {
                    outline(dom, c, out);
                }
            }
            Data::Other => {}
        }
    }

    #[test]
    fn broken_markup_is_repaired_as_browsers_repair_it() {
        let dom = Dom::parse("<p>one<p>two <b>bold <i>both</b> italic</i><table><td>cell</table>");
        let mut out = String::new();
        outline(&dom, DOCUMENT, &mut out);
        assert_eq!(
            out,
            // Without a doctype the page is in quirks mode, where a table may sit in a paragraph.
            "<html><head></><body><p>one</><p>two <b>bold <i>both</></><i> italic</>\
             <table><tbody><tr><td>cell</></></></></></></>"
        );
    }

    #[test]
    fn text_moved_out_of_a_table_lands_before_it() {
        // Foster parenting: stray text in a table goes before the table.
        let dom = Dom::parse("<table>stray<tr><td>x</td></tr></table>");
        let mut out = String::new();
        outline(&dom, dom.body().unwrap(), &mut out);
        assert_eq!(out, "<body>stray<table><tbody><tr><td>x</></></></></>");
    }
}
