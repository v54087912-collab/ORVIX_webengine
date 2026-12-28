use crate::css::{matches_selector_list, parse_selector_list, ComputedStyle};

/// Compact handle referencing a node inside a [`Document`] arena.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub usize);

/// Shadow root encapsulation mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShadowMode {
    Open,
    Closed,
}

impl ShadowMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Some(ShadowMode::Open),
            "closed" => Some(ShadowMode::Closed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ShadowMode::Open => "open",
            ShadowMode::Closed => "closed",
        }
    }
}

/// Payload stored at each DOM node.
#[derive(Clone, Debug)]
pub enum NodeKind {
    Document,
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        computed: Box<ComputedStyle>,
    },
    Text(String),
    Comment(String),
    /// Shadow root attached to a host element. Not listed in the host's light-DOM children.
    ShadowRoot { mode: ShadowMode },
    /// Lightweight container used by `document.createDocumentFragment()`.
    DocumentFragment,
}

/// Single node in the arena DOM.
#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub kind: NodeKind,
    /// Shadow root attached to this element, if any.
    pub shadow_root: Option<NodeId>,
}

impl Node {
    #[inline]
    pub fn is_element(&self) -> bool {
        matches!(self.kind, NodeKind::Element { .. })
    }

    #[inline]
    pub fn is_shadow_root(&self) -> bool {
        matches!(self.kind, NodeKind::ShadowRoot { .. })
    }

    #[inline]
    pub fn shadow_mode(&self) -> Option<ShadowMode> {
        match self.kind {
            NodeKind::ShadowRoot { mode } => Some(mode),
            _ => None,
        }
    }

    #[inline]
    pub fn tag(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Element { tag, .. } => Some(tag.as_str()),
            _ => None,
        }
    }

    #[inline]
    pub fn attr(&self, name: &str) -> Option<&str> {
        match &self.kind {
            NodeKind::Element { attrs, .. } => attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    #[inline]
    pub fn has_attr(&self, name: &str) -> bool {
        self.attr(name).is_some()
    }

    #[inline]
    pub fn computed(&self) -> Option<&ComputedStyle> {
        match &self.kind {
            NodeKind::Element { computed, .. } => Some(computed),
            _ => None,
        }
    }

    #[inline]
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text(t) => Some(t.as_str()),
            _ => None,
        }
    }
}

/// Arena-based DOM tree.
use std::collections::HashMap;

const TAG_SCRIPT: u64 = 1 << 0;
const TAG_STYLE: u64 = 1 << 1;
const TAG_LINK: u64 = 1 << 2;
const TAG_BASE: u64 = 1 << 3;
const TAG_FORM: u64 = 1 << 4;
const TAG_IMG: u64 = 1 << 5;
const TAG_SVG: u64 = 1 << 6;
const TAG_TABLE: u64 = 1 << 7;
const TAG_IFRAME: u64 = 1 << 8;

#[inline]
fn tag_bit(tag: &str) -> u64 {
    if tag.eq_ignore_ascii_case("script") {
        TAG_SCRIPT
    } else if tag.eq_ignore_ascii_case("style") {
        TAG_STYLE
    } else if tag.eq_ignore_ascii_case("link") {
        TAG_LINK
    } else if tag.eq_ignore_ascii_case("base") {
        TAG_BASE
    } else if tag.eq_ignore_ascii_case("form") {
        TAG_FORM
    } else if tag.eq_ignore_ascii_case("img") {
        TAG_IMG
    } else if tag.eq_ignore_ascii_case("svg") {
        TAG_SVG
    } else if tag.eq_ignore_ascii_case("table") {
        TAG_TABLE
    } else if tag.eq_ignore_ascii_case("iframe") {
        TAG_IFRAME
    } else {
        0
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub nodes: Vec<Node>,
    pub root: NodeId,
    tag_mask: u64,
    id_index: HashMap<String, NodeId>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Creates an empty document containing only the root `Document` node.
    pub fn new() -> Self {
        let root_id = NodeId(0);
        let root_node = Node {
            id: root_id,
            parent: None,
            children: Vec::new(),
            kind: NodeKind::Document,
            shadow_root: None,
        };
        Self {
            nodes: vec![root_node],
            root: root_id,
            tag_mask: 0,
            id_index: HashMap::new(),
        }
    }

    /// Creates a document with pre-allocated arena capacity to reduce reallocations while parsing.
    pub fn with_capacity(capacity: usize) -> Self {
        let mut nodes = Vec::with_capacity(capacity.max(1));
        let root_id = NodeId(0);
        nodes.push(Node {
            id: root_id,
            parent: None,
            children: Vec::new(),
            kind: NodeKind::Document,
            shadow_root: None,
        });
        Self {
            nodes,
            root: root_id,
            tag_mask: 0,
            id_index: HashMap::new(),
        }
    }

    /// Inserts a new node into the arena, attaching it as a child of `parent` if given.
    pub fn add_node(&mut self, parent: Option<NodeId>, kind: NodeKind) -> NodeId {
        let id = NodeId(self.nodes.len());
        if let NodeKind::Element { ref tag, ref attrs, .. } = kind {
            self.tag_mask |= tag_bit(tag);
            if let Some((_, val)) = attrs.iter().find(|(k, _)| k == "id") {
                if !val.is_empty() {
                    self.id_index.entry(val.clone()).or_insert(id);
                }
            }
        }
        self.nodes.push(Node {
            id,
            parent,
            children: Vec::new(),
            kind,
            shadow_root: None,
        });
        if let Some(pid) = parent {
            if let Some(pnode) = self.nodes.get_mut(pid.0) {
                pnode.children.push(id);
            }
        }
        id
    }

    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.0)
    }

    #[inline]
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.0)
    }

    #[inline]
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.nodes
            .get(id.0)
            .map(|n| n.children.as_slice())
            .unwrap_or(&[])
    }

    #[inline]
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id.0).and_then(|n| n.parent)
    }

    #[inline]
    pub fn tag(&self, id: NodeId) -> Option<&str> {
        self.get(id).and_then(Node::tag)
    }

    #[inline]
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.get(id).and_then(|n| n.attr(name))
    }

    /// Sets (or replaces) an attribute on an element node. Name is stored lowercase.
    pub fn set_attr(&mut self, id: NodeId, name: &str, value: &str) {
        let key = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            name.to_ascii_lowercase()
        } else {
            name.to_string()
        };
        let is_id = key == "id";
        if let Some(node) = self.nodes.get_mut(id.0) {
            if let NodeKind::Element { attrs, .. } = &mut node.kind {
                if let Some((_, existing)) = attrs.iter_mut().find(|(k, _)| *k == key) {
                    if is_id && self.id_index.get(existing.as_str()) == Some(&id) {
                        let old = existing.clone();
                        self.id_index.remove(&old);
                    }
                    existing.clear();
                    existing.push_str(value);
                } else {
                    attrs.push((key, value.to_string()));
                }
            }
        }
        if is_id && !value.is_empty() {
            self.id_index.insert(value.to_string(), id);
        }
    }

    /// Removes an attribute from an element node if present.
    pub fn remove_attr(&mut self, id: NodeId, name: &str) {
        let is_id = name.eq_ignore_ascii_case("id");
        let mut removed_id: Option<String> = None;
        if let Some(node) = self.nodes.get_mut(id.0) {
            if let NodeKind::Element { attrs, .. } = &mut node.kind {
                if is_id {
                    if let Some((_, old)) = attrs.iter().find(|(k, _)| k == "id") {
                        removed_id = Some(old.clone());
                    }
                }
                attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            }
        }
        if let Some(old) = removed_id {
            if self.id_index.get(&old) == Some(&id) {
                self.id_index.remove(&old);
            }
        }
    }

    /// Creates a detached element node with a lowercased tag name and default style.
    pub fn create_element(&mut self, tag: &str) -> NodeId {
        self.add_node(
            None,
            NodeKind::Element {
                tag: tag.to_ascii_lowercase(),
                attrs: Vec::new(),
                computed: Box::new(ComputedStyle::default()),
            },
        )
    }

    /// Creates a detached text node.
    pub fn create_text(&mut self, text: &str) -> NodeId {
        self.add_node(None, NodeKind::Text(text.to_string()))
    }

    /// Creates a detached document fragment.
    pub fn create_document_fragment(&mut self) -> NodeId {
        self.add_node(None, NodeKind::DocumentFragment)
    }

    fn is_fragment(&self, id: NodeId) -> bool {
        matches!(
            self.get(id).map(|n| &n.kind),
            Some(NodeKind::DocumentFragment)
        )
    }

    /// Creates a detached HTML document skeleton and returns `(html, head, body)`.
    pub fn create_html_document(&mut self, title: &str) -> (NodeId, NodeId, NodeId) {
        let html = self.create_element("html");
        let head = self.create_element("head");
        let body = self.create_element("body");
        self.append_child(html, head);
        self.append_child(html, body);
        if !title.is_empty() {
            let title_el = self.create_element("title");
            let txt = self.create_text(title);
            self.append_child(title_el, txt);
            self.append_child(head, title_el);
        }
        (html, head, body)
    }

    /// Returns `true` if `ancestor` is valid and equals `descendant` or is an ancestor of it.
    pub fn contains(&self, ancestor: NodeId, descendant: NodeId) -> bool {
        if self.get(ancestor).is_none() || self.get(descendant).is_none() {
            return false;
        }
        let mut cur = Some(descendant);
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.parent(id);
        }
        false
    }

    /// Appends `child` as the last child of `parent`, detaching it from any previous parent.
    /// Safely ignores invalid ids, self-parenting, root adoption, cycles, and non-container parents.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        if self.is_fragment(child) {
            let kids = self.children(child).to_vec();
            for kid in kids {
                self.append_child(parent, kid);
            }
            return;
        }
        if !self.can_reparent(parent, child) {
            return;
        }
        self.remove_node(child);
        if let Some(pnode) = self.nodes.get_mut(parent.0) {
            pnode.children.push(child);
        }
        if let Some(cnode) = self.nodes.get_mut(child.0) {
            cnode.parent = Some(parent);
        }
    }

    /// Removes `child` from `parent` if it is a direct child of `parent`.
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let pos = match self
            .nodes
            .get(parent.0)
            .and_then(|p| p.children.iter().position(|&c| c == child))
        {
            Some(i) => i,
            None => return false,
        };
        self.nodes[parent.0].children.remove(pos);
        if let Some(cnode) = self.nodes.get_mut(child.0) {
            cnode.parent = None;
        }
        true
    }

    /// Detaches `node` from its current parent, returning `true` if it had one.
    pub fn remove_node(&mut self, node: NodeId) -> bool {
        match self.parent(node) {
            Some(pid) => self.remove_child(pid, node),
            None => false,
        }
    }

    /// Inserts `new_child` into `parent` before `ref_child` (or at the end if `None`).
    /// Returns `true` if the insertion succeeded.
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        new_child: NodeId,
        ref_child: Option<NodeId>,
    ) -> bool {
        if self.is_fragment(new_child) {
            let kids = self.children(new_child).to_vec();
            let mut ok = true;
            for kid in kids {
                ok &= self.insert_before(parent, kid, ref_child);
            }
            return ok;
        }
        if !self.can_reparent(parent, new_child) {
            return false;
        }
        let Some(rc) = ref_child else {
            self.append_child(parent, new_child);
            return true;
        };
        let is_ref_child = self
            .nodes
            .get(parent.0)
            .map(|p| p.children.contains(&rc))
            .unwrap_or(false);
        if !is_ref_child {
            return false;
        }
        if rc == new_child {
            return true;
        }
        self.remove_node(new_child);
        let idx = match self
            .nodes
            .get(parent.0)
            .and_then(|p| p.children.iter().position(|&c| c == rc))
        {
            Some(i) => i,
            None => return false,
        };
        self.nodes[parent.0].children.insert(idx, new_child);
        if let Some(cnode) = self.nodes.get_mut(new_child.0) {
            cnode.parent = Some(parent);
        }
        true
    }

    /// Replaces `old_child` (which must be a direct child of `parent`) with `new_child`.
    pub fn replace_child(&mut self, parent: NodeId, new_child: NodeId, old_child: NodeId) -> bool {
        if !self.can_reparent(parent, new_child) {
            return false;
        }
        let has_old = self
            .nodes
            .get(parent.0)
            .map(|p| p.children.contains(&old_child))
            .unwrap_or(false);
        if !has_old {
            return false;
        }
        if new_child == old_child {
            return true;
        }
        self.remove_node(new_child);
        let idx = match self
            .nodes
            .get(parent.0)
            .and_then(|p| p.children.iter().position(|&c| c == old_child))
        {
            Some(i) => i,
            None => return false,
        };
        self.nodes[parent.0].children[idx] = new_child;
        if let Some(old_node) = self.nodes.get_mut(old_child.0) {
            old_node.parent = None;
        }
        if let Some(new_node) = self.nodes.get_mut(new_child.0) {
            new_node.parent = Some(parent);
        }
        true
    }

    /// Detaches all direct children from `parent`.
    pub fn clear_children(&mut self, parent: NodeId) {
        let children = match self.nodes.get_mut(parent.0) {
            Some(p) => std::mem::take(&mut p.children),
            None => return,
        };
        for child in children {
            if let Some(cnode) = self.nodes.get_mut(child.0) {
                cnode.parent = None;
            }
        }
    }

    /// Clones `node` (and its descendants if `deep` is `true`) into detached arena nodes.
    pub fn clone_node(&mut self, node: NodeId, deep: bool) -> Option<NodeId> {
        let root_kind = self.get(node)?.kind.clone();
        let cloned_root = self.add_node(None, root_kind);
        if !deep {
            return Some(cloned_root);
        }
        let mut stack: Vec<(NodeId, NodeId)> = vec![(node, cloned_root)];
        while let Some((src_id, dst_id)) = stack.pop() {
            if let Some(src_sr) = self.shadow_root(src_id) {
                if let Some(mode) = self.get(src_sr).and_then(Node::shadow_mode) {
                    if let Some(dst_sr) = self.attach_shadow(dst_id, mode) {
                        stack.push((src_sr, dst_sr));
                    }
                }
            }
            let children: Vec<NodeId> = self.children(src_id).to_vec();
            for src_child in children {
                let Some(child_kind) = self.get(src_child).map(|n| n.kind.clone()) else {
                    continue;
                };
                let dst_child = self.add_node(Some(dst_id), child_kind);
                stack.push((src_child, dst_child));
            }
        }
        Some(cloned_root)
    }

    /// Returns the next sibling of `node`, if any.
    pub fn next_sibling(&self, node: NodeId) -> Option<NodeId> {
        let pid = self.parent(node)?;
        let siblings = self.children(pid);
        let idx = siblings.iter().position(|&id| id == node)?;
        siblings.get(idx + 1).copied()
    }

    /// Returns the previous sibling of `node`, if any.
    pub fn prev_sibling(&self, node: NodeId) -> Option<NodeId> {
        let pid = self.parent(node)?;
        let siblings = self.children(pid);
        let idx = siblings.iter().position(|&id| id == node)?;
        if idx == 0 {
            None
        } else {
            siblings.get(idx - 1).copied()
        }
    }

    /// Returns all direct child nodes of `parent` that are elements.
    pub fn element_children(&self, parent: NodeId) -> Vec<NodeId> {
        self.children(parent)
            .iter()
            .copied()
            .filter(|&id| self.get(id).map(Node::is_element).unwrap_or(false))
            .collect()
    }

    /// Returns the root `<html>` element if present.
    pub fn document_element(&self) -> Option<NodeId> {
        self.children(self.root)
            .iter()
            .copied()
            .find(|&id| self.tag(id) == Some("html"))
            .or_else(|| self.find_all_by_tag("html").into_iter().next())
    }

    /// Returns the `<head>` element if present.
    pub fn head(&self) -> Option<NodeId> {
        if let Some(html) = self.document_element() {
            if let Some(h) = self
                .children(html)
                .iter()
                .copied()
                .find(|&id| self.tag(id) == Some("head"))
            {
                return Some(h);
            }
        }
        self.find_all_by_tag("head").into_iter().next()
    }

    /// Returns the `<body>` element if present.
    pub fn body(&self) -> Option<NodeId> {
        if let Some(html) = self.document_element() {
            if let Some(b) = self
                .children(html)
                .iter()
                .copied()
                .find(|&id| self.tag(id) == Some("body"))
            {
                return Some(b);
            }
        }
        self.find_all_by_tag("body").into_iter().next()
    }

    fn can_reparent(&self, parent: NodeId, child: NodeId) -> bool {
        if parent == child || child == self.root {
            return false;
        }
        let Some(pnode) = self.get(parent) else {
            return false;
        };
        if !matches!(
            pnode.kind,
            NodeKind::Document
                | NodeKind::Element { .. }
                | NodeKind::ShadowRoot { .. }
                | NodeKind::DocumentFragment
        ) {
            return false;
        }
        if self.get(child).is_none() {
            return false;
        }
        !self.contains(child, parent)
    }

    /// Returns `true` if `node` is an element matching the CSS selector list.
    pub fn matches_selector(&self, node: NodeId, selector: &str) -> bool {
        let parsed = parse_selector_list(selector);
        if parsed.is_empty() {
            return false;
        }
        self.get(node).map(Node::is_element).unwrap_or(false)
            && matches_selector_list(self, node, &parsed)
    }

    /// Walks from `node` upward through ancestors, returning the first element matching `selector`.
    pub fn closest(&self, node: NodeId, selector: &str) -> Option<NodeId> {
        let parsed = parse_selector_list(selector);
        if parsed.is_empty() {
            return None;
        }
        let mut cur = Some(node);
        while let Some(id) = cur {
            if self.get(id).map(Node::is_element).unwrap_or(false)
                && matches_selector_list(self, id, &parsed)
            {
                return Some(id);
            }
            cur = self.parent(id);
        }
        None
    }

    /// Returns the first descendant element of `root` matching `selector`, if any.
    pub fn query_selector_within(&self, root: NodeId, selector: &str) -> Option<NodeId> {
        self.query_selector_all_within(root, selector)
            .into_iter()
            .next()
    }

    /// Returns all descendant elements of `root` (excluding `root` itself) matching `selector`.
    pub fn query_selector_all_within(&self, root: NodeId, selector: &str) -> Vec<NodeId> {
        let parsed = parse_selector_list(selector);
        if parsed.is_empty() || self.get(root).is_none() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut stack: Vec<NodeId> = self.children(root).iter().rev().copied().collect();
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if node.is_element() && matches_selector_list(self, cur, &parsed) {
                results.push(cur);
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        results
    }

    /// Sets the document title, updating the first `<title>` element or creating one.
    pub fn set_title(&mut self, title: &str) {
        if let Some(tid) = self.find_all_by_tag("title").into_iter().next() {
            self.clear_children(tid);
            let txt = self.create_text(title);
            self.append_child(tid, txt);
            return;
        }
        let container = if let Some(h) = self.head() {
            h
        } else {
            let head = self.create_element("head");
            let parent = self.document_element().unwrap_or(self.root);
            let first = self.children(parent).first().copied();
            self.insert_before(parent, head, first);
            head
        };
        let title_el = self.create_element("title");
        let txt = self.create_text(title);
        self.append_child(title_el, txt);
        self.append_child(container, title_el);
    }

    /// Serializes the direct and nested children of `node` as HTML markup.
    pub fn serialize_inner_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        let parent_is_raw = self
            .tag(node)
            .map(crate::html::is_raw_text_element)
            .unwrap_or(false);
        for &child in self.children(node) {
            self.serialize_node(child, parent_is_raw, &mut out);
        }
        out
    }

    fn serialize_node(&self, id: NodeId, in_raw_text: bool, out: &mut String) {
        let Some(node) = self.get(id) else {
            return;
        };
        match &node.kind {
            NodeKind::Document => {
                for &child in &node.children {
                    self.serialize_node(child, false, out);
                }
            }
            NodeKind::Text(t) => {
                if in_raw_text {
                    out.push_str(t);
                } else {
                    escape_html_text(t, out);
                }
            }
            NodeKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => {
                for &child in &node.children {
                    self.serialize_node(child, false, out);
                }
            }
            NodeKind::Element { tag, attrs, .. } => {
                out.push('<');
                out.push_str(tag);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    escape_html_attr(v, out);
                    out.push('"');
                }
                out.push('>');
                if crate::html::is_void_element(tag) {
                    return;
                }
                let child_raw = matches!(tag.as_str(), "script" | "style");
                for &child in &node.children {
                    self.serialize_node(child, child_raw, out);
                }
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
        }
    }

    /// Replaces all children of `node` with the nodes produced by parsing `html` as a fragment.
    pub fn set_inner_html(&mut self, node: NodeId, html: &str) {
        let Some(kind) = self.get(node).map(|n| &n.kind) else {
            return;
        };
        if !matches!(
            kind,
            NodeKind::Document
                | NodeKind::Element { .. }
                | NodeKind::ShadowRoot { .. }
                | NodeKind::DocumentFragment
        ) {
            return;
        }
        self.clear_children(node);
        let frag = crate::html::parse_html_fragment(html);
        let mut stack: Vec<(NodeId, NodeId)> = Vec::new();
        for &top_child in frag.children(frag.root) {
            let Some(child_kind) = frag.get(top_child).map(|n| n.kind.clone()) else {
                continue;
            };
            let new_id = self.add_node(Some(node), child_kind);
            stack.push((top_child, new_id));
        }
        while let Some((src_id, dst_id)) = stack.pop() {
            for &src_child in frag.children(src_id) {
                let Some(child_kind) = frag.get(src_child).map(|n| n.kind.clone()) else {
                    continue;
                };
                let dst_child = self.add_node(Some(dst_id), child_kind);
                stack.push((src_child, dst_child));
            }
        }
        self.upgrade_declarative_shadow_roots();
    }

    /// Returns the trimmed, whitespace-collapsed text of the first `<title>` element.
    pub fn title(&self) -> String {
        for node in &self.nodes {
            if node.tag() == Some("title") {
                let mut raw = String::new();
                for &child in &node.children {
                    if let Some(Node {
                        kind: NodeKind::Text(t),
                        ..
                    }) = self.get(child)
                    {
                        raw.push_str(t);
                    }
                }
                return collapse_whitespace(&raw);
            }
        }
        String::new()
    }

    /// Returns the `href` of the first `<base href="...">` element, if any.
    pub fn base_url(&self) -> Option<String> {
        if (self.tag_mask & TAG_BASE) == 0 {
            return None;
        }
        for id in self.find_all(|n| n.tag() == Some("base")) {
            if let Some(href) = self.attr(id, "href") {
                let trimmed = href.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }

    /// Returns concatenated descendant text starting at `id`, skipping `<script>`, `<style>`,
    /// and `<template>` subtrees (and skipping `<head>` when starting at the document root).
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        let skip_head = id == self.root;
        let mut stack: Vec<NodeId> = vec![id];
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            match &node.kind {
                NodeKind::Text(t) => out.push_str(t),
                NodeKind::Element { tag, .. } => {
                    if matches!(tag.as_str(), "script" | "style" | "template") {
                        continue;
                    }
                    if skip_head && tag == "head" {
                        continue;
                    }
                    for &child in node.children.iter().rev() {
                        stack.push(child);
                    }
                }
                NodeKind::Document => {
                    for &child in node.children.iter().rev() {
                        stack.push(child);
                    }
                }
                NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment => {
                    for &child in node.children.iter().rev() {
                        stack.push(child);
                    }
                }
                NodeKind::Comment(_) => {}
            }
        }
        out
    }

    /// Returns all nodes in document order matching `predicate`.
    pub fn find_all<F>(&self, predicate: F) -> Vec<NodeId>
    where
        F: Fn(&Node) -> bool,
    {
        let mut results = Vec::new();
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if predicate(node) {
                results.push(cur);
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        results
    }

    /// Like [`find_all`], but also walks open shadow trees (composed / agent view).
    pub fn find_all_composed<F>(&self, predicate: F) -> Vec<NodeId>
    where
        F: Fn(&Node) -> bool,
    {
        let mut results = Vec::new();
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if predicate(node) {
                results.push(cur);
            }
            if let Some(sr) = node.shadow_root {
                if self
                    .get(sr)
                    .and_then(Node::shadow_mode)
                    == Some(ShadowMode::Open)
                {
                    stack.push(sr);
                }
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        results
    }

    /// Convenience helper returning composed-tree element nodes with the given tag name.
    pub fn find_all_by_tag_composed(&self, tag: &str) -> Vec<NodeId> {
        let target = tag.to_ascii_lowercase();
        self.find_all_composed(|n| n.tag() == Some(target.as_str()))
    }

    /// Children used for layout and agent extraction: open shadow tree if present, otherwise light DOM.
    pub fn composed_children(&self, id: NodeId) -> Vec<NodeId> {
        if let Some(sr) = self.open_shadow_root(id) {
            return self.children(sr).to_vec();
        }
        self.children(id).to_vec()
    }

    /// Returns the shadow root attached to `host`, regardless of mode.
    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.get(host).and_then(|n| n.shadow_root)
    }

    /// Returns the shadow root only when it was attached with `mode: "open"`.
    pub fn open_shadow_root(&self, host: NodeId) -> Option<NodeId> {
        let sr = self.shadow_root(host)?;
        match self.get(sr).and_then(Node::shadow_mode) {
            Some(ShadowMode::Open) => Some(sr),
            _ => None,
        }
    }

    /// Attaches a shadow root to `host`. Returns `None` if the host is invalid or already has a shadow root.
    pub fn attach_shadow(&mut self, host: NodeId, mode: ShadowMode) -> Option<NodeId> {
        let Some(node) = self.get(host) else {
            return None;
        };
        if !node.is_element() || node.shadow_root.is_some() {
            return None;
        }
        let sr = self.add_node(None, NodeKind::ShadowRoot { mode });
        if let Some(sr_node) = self.nodes.get_mut(sr.0) {
            sr_node.parent = Some(host);
        }
        if let Some(host_node) = self.nodes.get_mut(host.0) {
            host_node.shadow_root = Some(sr);
        }
        Some(sr)
    }

    /// Returns true if `id` is inside a shadow tree (including the shadow root itself).
    pub fn in_shadow_tree(&self, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(nid) = cur {
            if self.get(nid).map(Node::is_shadow_root).unwrap_or(false) {
                return true;
            }
            cur = self.parent(nid);
        }
        false
    }

    /// Returns true if `node` is reachable from `root` through light-DOM parent links.
    fn is_connected_light_descendant(&self, node: NodeId, root: NodeId) -> bool {
        let mut cur = Some(node);
        while let Some(nid) = cur {
            if nid == root {
                return true;
            }
            if self.get(nid).map(Node::is_shadow_root).unwrap_or(false) {
                return false;
            }
            cur = self.parent(nid);
        }
        false
    }

    /// `getElementById` scoped to a document or shadow root (does not pierce nested shadows).
    pub fn get_element_by_id_within(&self, root: NodeId, target: &str) -> Option<NodeId> {
        if target.is_empty() {
            return None;
        }
        let search_root = if root == self.root {
            if let Some(&candidate) = self.id_index.get(target) {
                if let Some(node) = self.get(candidate) {
                    if node.is_element()
                        && node.attr("id") == Some(target)
                        && self.is_connected_light_descendant(candidate, self.root)
                    {
                        return Some(candidate);
                    }
                }
            }
            self.root
        } else {
            root
        };
        let mut stack: Vec<NodeId> = self.children(search_root).iter().rev().copied().collect();
        if search_root != self.root {
            if let Some(node) = self.get(search_root) {
                if node.is_element() && node.attr("id") == Some(target) {
                    return Some(search_root);
                }
            }
        }
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if node.is_element() && node.attr("id") == Some(target) {
                return Some(cur);
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        None
    }

    /// Query selector that pierces open shadow roots. Used by agent click/fill/submit selectors.
    pub fn query_selector_all_composed(&self, selector: &str) -> Vec<NodeId> {
        let parsed = parse_selector_list(selector);
        if parsed.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if node.is_element() && matches_selector_list(self, cur, &parsed) {
                results.push(cur);
            }
            if let Some(sr) = self.open_shadow_root(cur) {
                stack.push(sr);
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        results
    }

    /// Converts `<template shadowrootmode="open|closed">` into attached shadow roots.
    pub fn upgrade_declarative_shadow_roots(&mut self) {
        loop {
            let templates: Vec<NodeId> = self
                .nodes
                .iter()
                .filter(|n| n.tag() == Some("template") && n.attr("shadowrootmode").is_some())
                .map(|n| n.id)
                .collect();
            if templates.is_empty() {
                break;
            }
            let mut progressed = false;
            for tid in templates {
                let Some(mode_raw) = self.attr(tid, "shadowrootmode").map(str::to_string) else {
                    continue;
                };
                let Some(mode) = ShadowMode::parse(&mode_raw) else {
                    continue;
                };
                let Some(host) = self.parent(tid) else {
                    continue;
                };
                if !self.get(host).map(Node::is_element).unwrap_or(false) {
                    continue;
                }
                if self.shadow_root(host).is_some() {
                    self.remove_node(tid);
                    progressed = true;
                    continue;
                }
                let Some(sr) = self.attach_shadow(host, mode) else {
                    continue;
                };
                let kids: Vec<NodeId> = self.children(tid).to_vec();
                for child in kids {
                    self.append_child(sr, child);
                }
                self.remove_node(tid);
                progressed = true;
            }
            if !progressed {
                break;
            }
        }
    }

    /// Returns true if any element node in the arena has the given tag name (case-insensitive).
    pub fn has_tag(&self, tag: &str) -> bool {
        let bit = tag_bit(tag);
        if bit != 0 {
            return (self.tag_mask & bit) != 0;
        }
        self.nodes
            .iter()
            .any(|n| n.tag().map(|t| t.eq_ignore_ascii_case(tag)).unwrap_or(false))
    }

    pub fn find_all_by_tag(&self, tag: &str) -> Vec<NodeId> {
        let bit = tag_bit(tag);
        if bit != 0 && (self.tag_mask & bit) == 0 {
            return Vec::new();
        }
        let target = if tag.bytes().any(|b| b.is_ascii_uppercase()) {
            tag.to_ascii_lowercase()
        } else {
            return self.find_all(|n| n.tag() == Some(tag));
        };
        self.find_all(|n| n.tag() == Some(target.as_str()))
    }

    /// Returns the first element matching the CSS selector list, if any.
    pub fn query_selector(&self, selector: &str) -> Option<NodeId> {
        self.query_selector_all(selector).into_iter().next()
    }

    /// Queries the document with a CSS selector list supporting:
    /// tag, `*`, `#id`, `.class`, `tag.class`, `[attr]`, `[attr=val]`,
    /// descendant combinator (whitespace), child combinator (`>`), and comma lists.
    pub fn query_selector_all(&self, selector: &str) -> Vec<NodeId> {
        let parsed = parse_selector_list(selector);
        if parsed.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(cur) = stack.pop() {
            let Some(node) = self.get(cur) else {
                continue;
            };
            if node.is_element() && matches_selector_list(self, cur, &parsed) {
                results.push(cur);
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        results
    }
}

fn escape_html_text(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn escape_html_attr(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// Collapses runs of ASCII/Unicode whitespace into single spaces and trims ends.
pub(crate) fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_ws = true;
    for ch in input.chars() {
        if ch.is_whitespace() || ch == '\u{00a0}' {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::html::parse_html;

    #[test]
    fn arena_helpers_and_title_base() {
        let doc = parse_html(
            r#"<!doctype html><html><head>
            <title>  Hello   World  </title>
            <base href="https://example.com/dir/">
            </head><body><p id="p1" class="lead intro">Text</p></body></html>"#,
        );
        assert_eq!(doc.title(), "Hello World");
        assert_eq!(doc.base_url().as_deref(), Some("https://example.com/dir/"));
        let p = doc.query_selector("#p1").expect("should find #p1");
        assert_eq!(doc.tag(p), Some("p"));
        assert_eq!(doc.attr(p, "class"), Some("lead intro"));
        assert_eq!(doc.attr(p, "CLASS"), Some("lead intro"));
        assert!(doc.parent(p).is_some());
    }

    #[test]
    fn query_selector_variants() {
        let doc = parse_html(
            r#"<div>
                <ul class="nav">
                    <li class="item active"><a href="/a" data-id="1">A</a></li>
                    <li class="item"><a href="/b" data-id="2">B</a></li>
                </ul>
                <section id="main">
                    <p class="note">One</p>
                    <span class="note">Two</span>
                </section>
            </div>"#,
        );
        assert_eq!(doc.query_selector_all("a").len(), 2);
        assert_eq!(doc.query_selector_all("#main").len(), 1);
        assert_eq!(doc.query_selector_all(".item").len(), 2);
        assert_eq!(doc.query_selector_all(".item.active").len(), 1);
        assert_eq!(doc.query_selector_all("p.note").len(), 1);
        assert_eq!(doc.query_selector_all("[data-id]").len(), 2);
        assert_eq!(doc.query_selector_all(r#"[data-id="2"]"#).len(), 1);
        assert_eq!(doc.query_selector_all("[data-id=1]").len(), 1);
        assert_eq!(doc.query_selector_all("ul.nav a").len(), 2);
        assert_eq!(doc.query_selector_all("p.note, span.note").len(), 2);
        assert_eq!(doc.query_selector_all("#main > p").len(), 1);
        assert_eq!(doc.query_selector_all("#main > a").len(), 0);
    }

    #[test]
    fn text_content_ignores_script_and_style() {
        let doc = parse_html(
            r#"<html><head><title>T</title><style>body{color:red}</style></head>
            <body>Hi<script>alert("xss")</script> there</body></html>"#,
        );
        let text = doc.text_content(doc.root);
        assert!(text.contains("Hi"));
        assert!(text.contains("there"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("color:red"));
        assert!(!text.contains('T'));
    }

    #[test]
    fn mutation_helpers_and_cycle_guards() {
        let mut doc = parse_html(r#"<html><head><title>Old</title></head><body><div id="root"><p id="a">A</p><p id="b">B</p></div></body></html>"#);
        let root_div = doc.query_selector("#root").unwrap();
        let a = doc.query_selector("#a").unwrap();
        let b = doc.query_selector("#b").unwrap();

        assert!(doc.document_element().is_some());
        assert!(doc.head().is_some());
        assert!(doc.body().is_some());
        assert_eq!(doc.next_sibling(a), Some(b));
        assert_eq!(doc.prev_sibling(b), Some(a));
        assert_eq!(doc.prev_sibling(a), None);
        assert_eq!(doc.next_sibling(b), None);

        let c = doc.create_element("SPAN");
        assert_eq!(doc.tag(c), Some("span"));
        let txt = doc.create_text("C");
        doc.append_child(c, txt);
        assert!(doc.insert_before(root_div, c, Some(b)));
        assert_eq!(doc.element_children(root_div), vec![a, c, b]);

        // Cycle & invalid guards
        assert!(doc.contains(root_div, c));
        assert!(doc.contains(a, a));
        doc.append_child(c, root_div); // must be ignored (cycle)
        assert_eq!(doc.element_children(root_div), vec![a, c, b]);
        assert!(!doc.insert_before(c, root_div, None));
        assert!(!doc.replace_child(c, root_div, txt));

        // Replace & remove
        let d = doc.create_element("em");
        assert!(doc.replace_child(root_div, d, c));
        assert_eq!(doc.parent(c), None);
        assert_eq!(doc.element_children(root_div), vec![a, d, b]);
        assert!(doc.remove_node(d));
        assert_eq!(doc.element_children(root_div), vec![a, b]);
        assert!(doc.remove_child(root_div, a));
        assert!(!doc.remove_child(root_div, a));

        // Clone (shallow vs deep)
        let cloned_shallow = doc.clone_node(b, false).unwrap();
        assert_eq!(doc.children(cloned_shallow).len(), 0);
        let cloned_deep = doc.clone_node(b, true).unwrap();
        assert_eq!(doc.text_content(cloned_deep), "B");

        // set_title
        doc.set_title("New Title");
        assert_eq!(doc.title(), "New Title");
        let mut no_head = parse_html("<p>bare</p>");
        no_head.set_title("Created");
        assert_eq!(no_head.title(), "Created");
        assert!(no_head.head().is_some());
    }

    #[test]
    fn selectors_within_closest_and_inner_html() {
        let mut doc = parse_html(
            r#"<div id="outer" class="card"><section id="s1"><p class="hi">One</p></section><section id="s2"><p class="hi">Two</p></section></div>"#,
        );
        let s1 = doc.query_selector("#s1").unwrap();
        let outer = doc.query_selector("#outer").unwrap();
        let p1 = doc.query_selector_within(s1, "p.hi").unwrap();
        assert_eq!(doc.text_content(p1), "One");
        assert_eq!(doc.query_selector_all_within(s1, "p.hi").len(), 1);
        assert_eq!(doc.query_selector_all_within(outer, "p.hi").len(), 2);
        assert!(doc.matches_selector(p1, "section p.hi"));
        assert!(!doc.matches_selector(p1, "div.missing"));
        assert_eq!(doc.closest(p1, ".card"), Some(outer));
        assert_eq!(doc.closest(p1, "p.hi"), Some(p1));
        assert_eq!(doc.closest(p1, ".nonexistent"), None);

        doc.set_inner_html(s1, r#"<b data-k="1&amp;2">Hi &lt;world&gt;</b><br><script>a<b</script>"#);
        let ser = doc.serialize_inner_html(s1);
        assert_eq!(ser, r#"<b data-k="1&amp;2">Hi &lt;world&gt;</b><br><script>a<b</script>"#);

        let frag = crate::html::parse_html_fragment("<span>x</span><span>y</span>");
        assert_eq!(frag.element_children(frag.root).len(), 2);
        assert!(frag.document_element().is_none());
    }

    #[test]
    fn attach_shadow_open_and_closed() {
        let mut doc = parse_html(r#"<div id="host"></div>"#);
        let host = doc.query_selector("#host").unwrap();
        let open = doc.attach_shadow(host, crate::dom::ShadowMode::Open).unwrap();
        assert_eq!(doc.open_shadow_root(host), Some(open));
        assert!(doc.attach_shadow(host, crate::dom::ShadowMode::Open).is_none());

        let mut closed_doc = parse_html(r#"<div id="host"></div>"#);
        let host2 = closed_doc.query_selector("#host").unwrap();
        let closed = closed_doc
            .attach_shadow(host2, crate::dom::ShadowMode::Closed)
            .unwrap();
        assert_eq!(closed_doc.shadow_root(host2), Some(closed));
        assert_eq!(closed_doc.open_shadow_root(host2), None);
    }

    #[test]
    fn declarative_shadow_root_is_upgraded() {
        let doc = parse_html(
            r#"<div id="host"><template shadowrootmode="open"><form id="f"><input name="q"></form></template><p>light</p></div>"#,
        );
        let host = doc.query_selector("#host").unwrap();
        let sr = doc.open_shadow_root(host).expect("open shadow root");
        assert!(doc.query_selector("#f").is_none(), "light DOM query must not pierce shadow");
        assert!(doc.query_selector_all_composed("#f").iter().any(|&id| doc.attr(id, "id") == Some("f")));
        let form = doc.get_element_by_id_within(sr, "f").expect("shadow form");
        assert_eq!(doc.tag(form), Some("form"));
        assert!(doc.find_all_by_tag_composed("input").len() >= 1);
        assert_eq!(doc.children(host).len(), 1, "template is consumed; light <p> remains");
    }
}
