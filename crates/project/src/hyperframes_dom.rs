//! Minimal HTML5 tree adapter for the bounded HyperFrames inspector.
//! No CSS selectors, browser runtime, or upstream implementation is embedded.
use ego_tree::{NodeId, Tree};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, QualName};
use std::borrow::Cow;
use std::cell::{Ref, RefCell};

pub(super) struct Html {
    pub tree: Tree<Node>,
}

pub(super) enum Node {
    Document,
    Fragment,
    Element(Element),
    Text(StrTendril),
    Comment(()),
    Doctype(()),
    ProcessingInstruction(()),
}

pub(super) struct Element {
    name: QualName,
    // Preserve parser order, including distinct qualified attributes with equal local names.
    attrs: Vec<Attribute>,
}

impl Node {
    pub fn as_element(&self) -> Option<&Element> {
        match self {
            Self::Element(element) => Some(element),
            _ => None,
        }
    }
}
impl Element {
    pub fn name(&self) -> &str {
        self.name.local.as_ref()
    }
    pub fn attrs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attrs
            .iter()
            .map(|a| (a.name.local.as_ref(), a.value.as_ref()))
    }
    pub fn attr(&self, key: &str) -> Option<&str> {
        // Unqualified HTML attribute lookup matches the previous inspection API.
        self.attrs
            .iter()
            .find(|a| a.name.ns.as_ref().is_empty() && a.name.local.as_ref() == key)
            .map(|a| a.value.as_ref())
    }
}

impl Html {
    pub fn parse_document(source: &str) -> Self {
        let sink = DomSink(RefCell::new(Self {
            tree: Tree::new(Node::Document),
        }));
        html5ever::parse_document(sink, Default::default()).one(source)
    }
}

struct DomSink(RefCell<Html>);
impl TreeSink for DomSink {
    type Handle = NodeId;
    type Output = Html;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Html {
        self.0.into_inner()
    }
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> NodeId {
        self.0.borrow().tree.root().id()
    }
    fn same_node(&self, a: &NodeId, b: &NodeId) -> bool {
        a == b
    }
    fn elem_name<'a>(&'a self, node: &'a NodeId) -> Ref<'a, QualName> {
        Ref::map(self.0.borrow(), |html| {
            match html.tree.get(*node).unwrap().value() {
                Node::Element(element) => &element.name,
                _ => unreachable!("HTML5 parser requested a non-element name"),
            }
        })
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        let mut html = self.0.borrow_mut();
        let mut node = html.tree.orphan(Node::Element(Element { name, attrs }));
        // Match the inspector's established traversal: the template fragment is a child.
        if flags.template {
            node.append(Node::Fragment);
        }
        node.id()
    }
    fn create_comment(&self, _: StrTendril) -> NodeId {
        self.0.borrow_mut().tree.orphan(Node::Comment(())).id()
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> NodeId {
        self.0
            .borrow_mut()
            .tree
            .orphan(Node::ProcessingInstruction(()))
            .id()
    }
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {
        self.0
            .borrow_mut()
            .tree
            .root_mut()
            .append(Node::Doctype(()));
    }
    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        let mut html = self.0.borrow_mut();
        let mut parent = html.tree.get_mut(*parent).unwrap();
        match child {
            NodeOrText::AppendNode(id) => {
                parent.append_id(id);
            }
            NodeOrText::AppendText(text) => {
                // Adjacent text must remain a single DOM node across tokenizer chunks.
                if let Some(mut last) = parent.last_child()
                    && let Node::Text(existing) = last.value()
                {
                    existing.push_tendril(&text);
                    return;
                }
                parent.append(Node::Text(text));
            }
        }
    }
    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        let mut html = self.0.borrow_mut();
        if let NodeOrText::AppendNode(id) = &child {
            html.tree.get_mut(*id).unwrap().detach();
        }
        let mut sibling = html.tree.get_mut(*sibling).unwrap();
        if sibling.parent().is_none() {
            return;
        }
        match child {
            NodeOrText::AppendNode(id) => {
                sibling.insert_id_before(id);
            }
            NodeOrText::AppendText(text) => {
                // Foster-parented adjacent text is merged before the target node.
                if let Some(mut previous) = sibling.prev_sibling()
                    && let Node::Text(existing) = previous.value()
                {
                    existing.push_tendril(&text);
                    return;
                }
                sibling.insert_before(Node::Text(text));
            }
        }
    }
    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        previous: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        let has_parent = self
            .0
            .borrow()
            .tree
            .get(*element)
            .unwrap()
            .parent()
            .is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }
    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.0
            .borrow()
            .tree
            .get(*target)
            .unwrap()
            .first_child()
            .unwrap()
            .id()
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        let mut html = self.0.borrow_mut();
        let mut target = html.tree.get_mut(*target).unwrap();
        let Node::Element(element) = target.value() else {
            unreachable!()
        };
        for attr in attrs {
            // Match qualified names, preserving the original attribute's position and value.
            if !element
                .attrs
                .iter()
                .any(|existing| existing.name == attr.name)
            {
                element.attrs.push(attr);
            }
        }
    }
    fn remove_from_parent(&self, target: &NodeId) {
        self.0.borrow_mut().tree.get_mut(*target).unwrap().detach();
    }
    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        self.0
            .borrow_mut()
            .tree
            .get_mut(*new_parent)
            .unwrap()
            .reparent_from_id_append(*node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn html5_recovery_templates_and_attribute_order() {
        let html = Html::parse_document(
            "<!doctype html><DIV B='2' a='1'><template><span>ok &amp; go</span></template></DIV>",
        );
        let nodes: Vec<_> = html.tree.root().descendants().collect();
        let div = nodes
            .iter()
            .find_map(|n| n.value().as_element().filter(|e| e.name() == "div"))
            .unwrap();
        assert_eq!(
            div.attrs().collect::<Vec<_>>(),
            vec![("b", "2"), ("a", "1")]
        );
        let template = nodes
            .iter()
            .find(|n| {
                n.value()
                    .as_element()
                    .is_some_and(|e| e.name() == "template")
            })
            .unwrap();
        assert!(matches!(
            template.first_child().unwrap().value(),
            Node::Fragment
        ));
        assert!(
            nodes
                .iter()
                .any(|n| matches!(n.value(), Node::Text(t) if t.as_ref() == "ok & go"))
        );
    }
    #[test]
    fn table_foster_parenting_preserves_text_order() {
        let html = Html::parse_document("<table>outside<tr><td>inside</td></tr></table>");
        let nodes: Vec<_> = html.tree.root().descendants().collect();
        let outside = nodes
            .iter()
            .position(|n| matches!(n.value(), Node::Text(t) if t.as_ref() == "outside"))
            .unwrap();
        let table = nodes
            .iter()
            .position(|n| n.value().as_element().is_some_and(|e| e.name() == "table"))
            .unwrap();
        assert!(outside < table);
        assert_eq!(
            nodes[outside].parent().unwrap().id(),
            nodes[table].parent().unwrap().id()
        );
    }
}
