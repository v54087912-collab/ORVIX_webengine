use std::collections::HashMap;
use std::os::raw::{c_int, c_void};
use std::slice;
use std::sync::Arc;
use std::time::{Duration, Instant};

use orvix_dom::{
    apply_styles_subtree, apply_styles_with_compiled, CompiledStylesheet, ComputedStyle, Document,
    NodeId, NodeKind,
};
use orvix_net::{HttpClient, NetError, ResourceKind, Url};

use crate::ffi::{
    bw_get_context_opaque, bw_new_array, bw_new_bool, bw_new_c_function_magic, bw_new_float64,
    bw_new_int32, bw_new_object, bw_set_context_opaque, bw_set_property_uint32, bw_undefined, js_str, js_to_f64,
    js_to_i32, js_to_string_lossy, set_prop, JsContextRaw, JsVal,
};
use crate::JsStats;

#[derive(Clone, Debug)]
pub struct TimerEntry {
    pub id: u32,
    pub due: Instant,
    pub interval: Option<Duration>,
}

/// Strictly in-memory per-origin key/value storage (never touches disk).
#[derive(Default, Clone, Debug)]
pub struct StorageStore {
    origins: HashMap<String, Vec<(String, String)>>,
}

impl StorageStore {
    pub fn clear_all(&mut self) {
        self.origins.clear();
    }

    fn bucket(&self, origin: &str) -> &[(String, String)] {
        self.origins
            .get(origin)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    fn bucket_mut(&mut self, origin: &str) -> &mut Vec<(String, String)> {
        self.origins.entry(origin.to_string()).or_default()
    }

    pub fn len(&self, origin: &str) -> usize {
        self.bucket(origin).len()
    }

    pub fn get(&self, origin: &str, key: &str) -> Option<&str> {
        self.bucket(origin)
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, origin: &str, key: &str, value: &str) {
        let entries = self.bucket_mut(origin);
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
            existing.clear();
            existing.push_str(value);
        } else {
            entries.push((key.to_string(), value.to_string()));
        }
    }

    pub fn remove(&mut self, origin: &str, key: &str) {
        if let Some(entries) = self.origins.get_mut(origin) {
            entries.retain(|(k, _)| k != key);
        }
    }

    pub fn clear(&mut self, origin: &str) {
        if let Some(entries) = self.origins.get_mut(origin) {
            entries.clear();
        }
    }

    pub fn key(&self, origin: &str, index: usize) -> Option<&str> {
        self.bucket(origin).get(index).map(|(k, _)| k.as_str())
    }
}

/// Owned state pinned in a `Box` for the entire lifetime of the QuickJS runtime.
pub struct RuntimeState {
    pub deadline: Instant,
    pub timed_out: bool,
}

pub extern "C" fn interrupt_handler(_ctx: *mut JsContextRaw, opaque: *mut c_void) -> c_int {
    if opaque.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(opaque as *mut RuntimeState) };
    if Instant::now() >= state.deadline {
        state.timed_out = true;
        return 1;
    }
    0
}

/// Temporary per-call host borrow attached to `JSContext` opaque.
/// Always cleared back to NULL via `HostGuard::drop`.
pub struct HostState {
    pub doc: *mut Document,
    pub client: *mut HttpClient,
    pub base_url: String,
    pub origin: String,
    pub ready_state: String,
    pub stats: *mut JsStats,
    pub timers: *mut Vec<TimerEntry>,
    pub next_timer_id: *mut u32,
    pub console: *mut Vec<String>,
    pub local_storage: *mut StorageStore,
    pub session_storage: *mut StorageStore,
    pub page_start: Instant,
    pub max_timers: usize,
    pub max_console_entries: usize,
    pub max_scripts: usize,
    pub max_script_bytes: usize,
    pub style_sheets: *const Vec<Arc<CompiledStylesheet>>,
    pub style_viewport_w: f32,
    pub styles_dirty: *mut bool,
    pub dirty_root: *mut Option<NodeId>,
    pub import_map: *const std::collections::HashMap<String, String>,
}

pub struct HostGuard {
    ctx: *mut JsContextRaw,
    _state: Box<HostState>,
}

impl HostGuard {
    pub unsafe fn new(ctx: *mut JsContextRaw, state: HostState) -> Self {
        let mut boxed = Box::new(state);
        bw_set_context_opaque(ctx, (&mut *boxed as *mut HostState).cast::<c_void>());
        Self { ctx, _state: boxed }
    }
}

impl Drop for HostGuard {
    fn drop(&mut self) {
        unsafe {
            bw_set_context_opaque(self.ctx, std::ptr::null_mut());
        }
    }
}

const OP_GET_ELEMENT_BY_ID: c_int = 1;
const OP_QUERY_SELECTOR: c_int = 2;
const OP_QUERY_SELECTOR_ALL: c_int = 3;
const OP_CREATE_ELEMENT: c_int = 4;
const OP_CREATE_TEXT: c_int = 5;
const OP_CREATE_COMMENT: c_int = 6;
const OP_DOCUMENT_ELEMENT: c_int = 7;
const OP_HEAD: c_int = 8;
const OP_BODY: c_int = 9;
const OP_GET_TITLE: c_int = 10;
const OP_SET_TITLE: c_int = 11;
const OP_GET_READY_STATE: c_int = 12;
const OP_NODE_TYPE: c_int = 13;
const OP_TAG_NAME: c_int = 14;
const OP_GET_ATTR: c_int = 15;
const OP_SET_ATTR: c_int = 16;
const OP_REMOVE_ATTR: c_int = 17;
const OP_HAS_ATTR: c_int = 18;
const OP_GET_TEXT: c_int = 19;
const OP_SET_TEXT: c_int = 20;
const OP_GET_INNER_HTML: c_int = 21;
const OP_SET_INNER_HTML: c_int = 22;
const OP_PARENT_NODE: c_int = 23;
const OP_CHILD_NODES: c_int = 24;
const OP_ELEMENT_CHILDREN: c_int = 25;
const OP_NEXT_SIBLING: c_int = 26;
const OP_PREV_SIBLING: c_int = 27;
const OP_APPEND_CHILD: c_int = 28;
const OP_REMOVE_CHILD: c_int = 29;
const OP_REMOVE_NODE: c_int = 30;
const OP_INSERT_BEFORE: c_int = 31;
const OP_REPLACE_CHILD: c_int = 32;
const OP_CLONE_NODE: c_int = 33;
const OP_CONTAINS: c_int = 34;
const OP_MATCHES: c_int = 35;
const OP_CLOSEST: c_int = 36;
const OP_GET_LOCATION_JSON: c_int = 37;
const OP_PARSE_URL_JSON: c_int = 38;
const OP_STORAGE_LEN: c_int = 39;
const OP_STORAGE_GET: c_int = 40;
const OP_STORAGE_SET: c_int = 41;
const OP_STORAGE_REMOVE: c_int = 42;
const OP_STORAGE_CLEAR: c_int = 43;
const OP_STORAGE_KEY: c_int = 44;
const OP_CONSOLE_PUSH: c_int = 45;
const OP_SET_TIMER: c_int = 46;
const OP_CLEAR_TIMER: c_int = 47;
const OP_FETCH: c_int = 48;
const OP_ATTACH_SHADOW: c_int = 49;
const OP_SHADOW_ROOT: c_int = 50;
const OP_GET_ELEMENT_BY_ID_IN: c_int = 51;
const OP_SHADOW_MODE: c_int = 52;
const OP_PERFORMANCE_NOW: c_int = 53;
const OP_GET_ATTR_NAMES: c_int = 54;
const OP_CREATE_DOCUMENT_FRAGMENT: c_int = 55;
const OP_CREATE_HTML_DOCUMENT: c_int = 56;
const OP_GET_COMPUTED_STYLE: c_int = 57;

pub unsafe fn build_host_object(ctx: *mut JsContextRaw) -> JsVal {
    let host = bw_new_object(ctx);
    let defs: &[(&str, c_int, c_int)] = &[
        ("getElementById", 1, OP_GET_ELEMENT_BY_ID),
        ("querySelector", 2, OP_QUERY_SELECTOR),
        ("querySelectorAll", 2, OP_QUERY_SELECTOR_ALL),
        ("createElement", 1, OP_CREATE_ELEMENT),
        ("createText", 1, OP_CREATE_TEXT),
        ("createComment", 1, OP_CREATE_COMMENT),
        ("documentElement", 0, OP_DOCUMENT_ELEMENT),
        ("head", 0, OP_HEAD),
        ("body", 0, OP_BODY),
        ("getTitle", 0, OP_GET_TITLE),
        ("setTitle", 1, OP_SET_TITLE),
        ("getReadyState", 0, OP_GET_READY_STATE),
        ("nodeType", 1, OP_NODE_TYPE),
        ("tagName", 1, OP_TAG_NAME),
        ("getAttr", 2, OP_GET_ATTR),
        ("setAttr", 3, OP_SET_ATTR),
        ("removeAttr", 2, OP_REMOVE_ATTR),
        ("hasAttr", 2, OP_HAS_ATTR),
        ("getText", 1, OP_GET_TEXT),
        ("setText", 2, OP_SET_TEXT),
        ("getInnerHtml", 1, OP_GET_INNER_HTML),
        ("setInnerHtml", 2, OP_SET_INNER_HTML),
        ("parentNode", 1, OP_PARENT_NODE),
        ("childNodes", 1, OP_CHILD_NODES),
        ("elementChildren", 1, OP_ELEMENT_CHILDREN),
        ("nextSibling", 1, OP_NEXT_SIBLING),
        ("prevSibling", 1, OP_PREV_SIBLING),
        ("appendChild", 2, OP_APPEND_CHILD),
        ("removeChild", 2, OP_REMOVE_CHILD),
        ("removeNode", 1, OP_REMOVE_NODE),
        ("insertBefore", 3, OP_INSERT_BEFORE),
        ("replaceChild", 3, OP_REPLACE_CHILD),
        ("cloneNode", 2, OP_CLONE_NODE),
        ("contains", 2, OP_CONTAINS),
        ("matches", 2, OP_MATCHES),
        ("closest", 2, OP_CLOSEST),
        ("getLocationJson", 0, OP_GET_LOCATION_JSON),
        ("parseUrlJson", 2, OP_PARSE_URL_JSON),
        ("storageLen", 1, OP_STORAGE_LEN),
        ("storageGet", 2, OP_STORAGE_GET),
        ("storageSet", 3, OP_STORAGE_SET),
        ("storageRemove", 2, OP_STORAGE_REMOVE),
        ("storageClear", 1, OP_STORAGE_CLEAR),
        ("storageKey", 2, OP_STORAGE_KEY),
        ("consolePush", 2, OP_CONSOLE_PUSH),
        ("setTimer", 2, OP_SET_TIMER),
        ("clearTimer", 1, OP_CLEAR_TIMER),
        ("fetch", 4, OP_FETCH),
        ("attachShadow", 2, OP_ATTACH_SHADOW),
        ("shadowRoot", 1, OP_SHADOW_ROOT),
        ("getElementByIdIn", 2, OP_GET_ELEMENT_BY_ID_IN),
        ("shadowMode", 1, OP_SHADOW_MODE),
        ("performanceNow", 0, OP_PERFORMANCE_NOW),
        ("getAttrNames", 1, OP_GET_ATTR_NAMES),
        ("createDocumentFragment", 0, OP_CREATE_DOCUMENT_FRAGMENT),
        ("createHtmlDocument", 1, OP_CREATE_HTML_DOCUMENT),
        ("getComputedStyle", 2, OP_GET_COMPUTED_STYLE),
    ];

    for &(name, arity, op) in defs {
        let cname = std::ffi::CString::new(name).unwrap();
        let fn_val = bw_new_c_function_magic(ctx, native_dispatch, cname.as_ptr(), arity, op);
        set_prop(ctx, host, name, fn_val);
    }

    host
}

unsafe fn arg(args: &[JsVal], idx: usize) -> JsVal {
    args.get(idx).copied().unwrap_or_else(|| bw_undefined())
}

unsafe fn node_id_arg(ctx: *mut JsContextRaw, args: &[JsVal], idx: usize) -> Option<NodeId> {
    let v = js_to_i32(ctx, arg(args, idx))?;
    if v < 0 {
        None
    } else {
        Some(NodeId(v as usize))
    }
}

unsafe fn make_id_array(ctx: *mut JsContextRaw, ids: &[NodeId]) -> JsVal {
    let arr = bw_new_array(ctx);
    for (i, id) in ids.iter().enumerate() {
        let _ = bw_set_property_uint32(ctx, arr, i as u32, bw_new_int32(ctx, id.0 as i32));
    }
    arr
}

fn lowest_common_ancestor(doc: &Document, a: NodeId, b: NodeId) -> NodeId {
    if a == b {
        return a;
    }
    let mut ancestors_a = Vec::with_capacity(16);
    let mut cur = Some(a);
    while let Some(id) = cur {
        if id == b {
            return b;
        }
        ancestors_a.push(id);
        cur = doc.parent(id);
    }
    let mut cur_b = Some(b);
    while let Some(id) = cur_b {
        if ancestors_a.contains(&id) {
            return id;
        }
        cur_b = doc.parent(id);
    }
    doc.root
}

extern "C" fn native_dispatch(
    ctx: *mut JsContextRaw,
    _this_val: JsVal,
    argc: c_int,
    argv: *const JsVal,
    magic: c_int,
) -> JsVal {
    unsafe {
        let ptr = bw_get_context_opaque(ctx) as *mut HostState;
        if ptr.is_null() {
            return bw_undefined();
        }
        let state = &mut *ptr;
        let args = if argc > 0 && !argv.is_null() {
            slice::from_raw_parts(argv, argc as usize)
        } else {
            &[]
        };
        if matches!(
            magic,
            OP_SET_ATTR
                | OP_REMOVE_ATTR
                | OP_SET_TEXT
                | OP_SET_INNER_HTML
                | OP_APPEND_CHILD
                | OP_REMOVE_CHILD
                | OP_REMOVE_NODE
                | OP_INSERT_BEFORE
                | OP_REPLACE_CHILD
                | OP_ATTACH_SHADOW
        ) && !state.styles_dirty.is_null()
        {
            let was_dirty = *state.styles_dirty;
            *state.styles_dirty = true;
            if !state.dirty_root.is_null() {
                if was_dirty && (*state.dirty_root).is_none() {
                    // Already pending a full-document cascade.
                } else if let Some(mutated) = node_id_arg(ctx, args, 0) {
                    let doc = &*state.doc;
                    let target = if matches!(magic, OP_REMOVE_NODE) {
                        doc.parent(mutated).unwrap_or(doc.root)
                    } else {
                        mutated
                    };
                    *state.dirty_root = Some(match *state.dirty_root {
                        None => target,
                        Some(existing) => lowest_common_ancestor(doc, existing, target),
                    });
                } else {
                    *state.dirty_root = None;
                }
            }
        }

        match magic {
            OP_GET_ELEMENT_BY_ID => {
                let target = js_to_string_lossy(ctx, arg(args, 0));
                let doc = &*state.doc;
                let found = doc
                    .get_element_by_id_within(doc.root, &target)
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, found)
            }
            OP_QUERY_SELECTOR => {
                let root = node_id_arg(ctx, args, 0).unwrap_or((*state.doc).root);
                let sel = js_to_string_lossy(ctx, arg(args, 1));
                let doc = &*state.doc;
                let id = doc
                    .query_selector_within(root, &sel)
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_QUERY_SELECTOR_ALL => {
                let root = node_id_arg(ctx, args, 0).unwrap_or((*state.doc).root);
                let sel = js_to_string_lossy(ctx, arg(args, 1));
                let ids = (*state.doc).query_selector_all_within(root, &sel);
                make_id_array(ctx, &ids)
            }
            OP_CREATE_ELEMENT => {
                let tag = js_to_string_lossy(ctx, arg(args, 0));
                let id = (*state.doc).create_element(&tag);
                bw_new_int32(ctx, id.0 as i32)
            }
            OP_CREATE_TEXT => {
                let text = js_to_string_lossy(ctx, arg(args, 0));
                let id = (*state.doc).create_text(&text);
                bw_new_int32(ctx, id.0 as i32)
            }
            OP_CREATE_COMMENT => {
                let text = js_to_string_lossy(ctx, arg(args, 0));
                let id = (*state.doc).add_node(None, NodeKind::Comment(text));
                bw_new_int32(ctx, id.0 as i32)
            }
            OP_CREATE_DOCUMENT_FRAGMENT => {
                let id = (*state.doc).create_document_fragment();
                bw_new_int32(ctx, id.0 as i32)
            }
            OP_CREATE_HTML_DOCUMENT => {
                let title = js_to_string_lossy(ctx, arg(args, 0));
                let (html, head, body) = (*state.doc).create_html_document(&title);
                let json = format!(
                    "{{\"html\":{},\"head\":{},\"body\":{}}}",
                    html.0, head.0, body.0
                );
                js_str(ctx, &json)
            }
            OP_GET_COMPUTED_STYLE => {
                if !state.styles_dirty.is_null()
                    && *state.styles_dirty
                    && !state.style_sheets.is_null()
                {
                    let sheets = &*state.style_sheets;
                    let refs: Vec<&CompiledStylesheet> =
                        sheets.iter().map(|s| s.as_ref()).collect();
                    let sub_root = if !state.dirty_root.is_null() {
                        (*state.dirty_root).take()
                    } else {
                        None
                    };
                    if let Some(root) = sub_root {
                        apply_styles_subtree(&mut *state.doc, root, &refs, state.style_viewport_w);
                    } else {
                        apply_styles_with_compiled(&mut *state.doc, &refs, state.style_viewport_w);
                    }
                    *state.styles_dirty = false;
                }
                let prop = js_to_string_lossy(ctx, arg(args, 1)).to_ascii_lowercase();
                let value = node_id_arg(ctx, args, 0)
                    .and_then(|id| (*state.doc).get(id).and_then(|n| n.computed()))
                    .map(|style| computed_style_value(style, &prop))
                    .unwrap_or_default();
                js_str(ctx, &value)
            }
            OP_DOCUMENT_ELEMENT => {
                let id = (*state.doc)
                    .document_element()
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_HEAD => {
                let id = (*state.doc).head().map(|n| n.0 as i32).unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_BODY => {
                let id = (*state.doc).body().map(|n| n.0 as i32).unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_GET_TITLE => {
                let t = (*state.doc).title();
                js_str(ctx, &t)
            }
            OP_SET_TITLE => {
                let t = js_to_string_lossy(ctx, arg(args, 0));
                (*state.doc).set_title(&t);
                bw_undefined()
            }
            OP_GET_READY_STATE => js_str(ctx, &state.ready_state),
            OP_NODE_TYPE => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return bw_new_int32(ctx, 0);
                };
                let t = match (*state.doc).get(id).map(|n| &n.kind) {
                    Some(NodeKind::Document) => 9,
                    Some(NodeKind::Element { .. }) => 1,
                    Some(NodeKind::Text(_)) => 3,
                    Some(NodeKind::Comment(_)) => 8,
                    Some(NodeKind::ShadowRoot { .. } | NodeKind::DocumentFragment) => 11,
                    None => 0,
                };
                bw_new_int32(ctx, t)
            }
            OP_TAG_NAME => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return js_str(ctx, "");
                };
                let tag = (*state.doc).tag(id).unwrap_or("");
                js_str(ctx, tag)
            }
            OP_GET_ATTR => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return crate::ffi::bw_null();
                };
                let name = js_to_string_lossy(ctx, arg(args, 1));
                match (*state.doc).attr(id, &name) {
                    Some(v) => js_str(ctx, v),
                    None => crate::ffi::bw_null(),
                }
            }
            OP_SET_ATTR => {
                if let Some(id) = node_id_arg(ctx, args, 0) {
                    let name = js_to_string_lossy(ctx, arg(args, 1));
                    let val = js_to_string_lossy(ctx, arg(args, 2));
                    (*state.doc).set_attr(id, &name, &val);
                }
                bw_undefined()
            }
            OP_REMOVE_ATTR => {
                if let Some(id) = node_id_arg(ctx, args, 0) {
                    let name = js_to_string_lossy(ctx, arg(args, 1));
                    (*state.doc).remove_attr(id, &name);
                }
                bw_undefined()
            }
            OP_HAS_ATTR => {
                let has = match node_id_arg(ctx, args, 0) {
                    Some(id) => {
                        let name = js_to_string_lossy(ctx, arg(args, 1));
                        (*state.doc)
                            .get(id)
                            .map(|n| n.has_attr(&name))
                            .unwrap_or(false)
                    }
                    None => false,
                };
                bw_new_bool(ctx, i32::from(has))
            }
            OP_GET_TEXT => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return js_str(ctx, "");
                };
                let doc = &*state.doc;
                let text = match doc.get(id).map(|n| &n.kind) {
                    Some(NodeKind::Text(t)) | Some(NodeKind::Comment(t)) => t.clone(),
                    Some(NodeKind::Element { tag, .. })
                        if matches!(tag.as_str(), "script" | "style") =>
                    {
                        let mut raw = String::new();
                        for &cid in doc.children(id) {
                            if let Some(NodeKind::Text(t)) = doc.get(cid).map(|n| &n.kind) {
                                raw.push_str(t);
                            }
                        }
                        raw
                    }
                    Some(_) => doc.text_content(id),
                    None => String::new(),
                };
                js_str(ctx, &text)
            }
            OP_SET_TEXT => {
                if let Some(id) = node_id_arg(ctx, args, 0) {
                    let val = js_to_string_lossy(ctx, arg(args, 1));
                    let doc = &mut *state.doc;
                    let is_leaf = matches!(
                        doc.get(id).map(|n| &n.kind),
                        Some(NodeKind::Text(_)) | Some(NodeKind::Comment(_))
                    );
                    if is_leaf {
                        if let Some(node) = doc.get_mut(id) {
                            match &mut node.kind {
                                NodeKind::Text(t) | NodeKind::Comment(t) => *t = val,
                                _ => {}
                            }
                        }
                    } else {
                        doc.clear_children(id);
                        if !val.is_empty() {
                            let tid = doc.create_text(&val);
                            doc.append_child(id, tid);
                        }
                    }
                }
                bw_undefined()
            }
            OP_GET_INNER_HTML => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return js_str(ctx, "");
                };
                let html = (*state.doc).serialize_inner_html(id);
                js_str(ctx, &html)
            }
            OP_SET_INNER_HTML => {
                if let Some(id) = node_id_arg(ctx, args, 0) {
                    let html = js_to_string_lossy(ctx, arg(args, 1));
                    (*state.doc).set_inner_html(id, &html);
                }
                bw_undefined()
            }
            OP_PARENT_NODE => {
                let pid = node_id_arg(ctx, args, 0)
                    .and_then(|id| (*state.doc).parent(id))
                    .map(|p| p.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, pid)
            }
            OP_CHILD_NODES => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return bw_new_array(ctx);
                };
                let kids = (*state.doc).children(id).to_vec();
                make_id_array(ctx, &kids)
            }
            OP_ELEMENT_CHILDREN => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return bw_new_array(ctx);
                };
                let kids = (*state.doc).element_children(id);
                make_id_array(ctx, &kids)
            }
            OP_NEXT_SIBLING => {
                let id = node_id_arg(ctx, args, 0)
                    .and_then(|n| (*state.doc).next_sibling(n))
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_PREV_SIBLING => {
                let id = node_id_arg(ctx, args, 0)
                    .and_then(|n| (*state.doc).prev_sibling(n))
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_APPEND_CHILD => {
                if let (Some(p), Some(c)) =
                    (node_id_arg(ctx, args, 0), node_id_arg(ctx, args, 1))
                {
                    (*state.doc).append_child(p, c);
                }
                bw_undefined()
            }
            OP_REMOVE_CHILD => {
                let ok = if let (Some(p), Some(c)) =
                    (node_id_arg(ctx, args, 0), node_id_arg(ctx, args, 1))
                {
                    (*state.doc).remove_child(p, c)
                } else {
                    false
                };
                bw_new_bool(ctx, i32::from(ok))
            }
            OP_REMOVE_NODE => {
                let ok = node_id_arg(ctx, args, 0)
                    .map(|n| (*state.doc).remove_node(n))
                    .unwrap_or(false);
                bw_new_bool(ctx, i32::from(ok))
            }
            OP_INSERT_BEFORE => {
                let ok = if let (Some(p), Some(n)) =
                    (node_id_arg(ctx, args, 0), node_id_arg(ctx, args, 1))
                {
                    let ref_child = node_id_arg(ctx, args, 2);
                    (*state.doc).insert_before(p, n, ref_child)
                } else {
                    false
                };
                bw_new_bool(ctx, i32::from(ok))
            }
            OP_REPLACE_CHILD => {
                let ok = if let (Some(p), Some(n), Some(o)) = (
                    node_id_arg(ctx, args, 0),
                    node_id_arg(ctx, args, 1),
                    node_id_arg(ctx, args, 2),
                ) {
                    (*state.doc).replace_child(p, n, o)
                } else {
                    false
                };
                bw_new_bool(ctx, i32::from(ok))
            }
            OP_CLONE_NODE => {
                let deep = crate::ffi::bw_to_bool(ctx, arg(args, 1)) > 0;
                let nid = node_id_arg(ctx, args, 0)
                    .and_then(|n| (*state.doc).clone_node(n, deep))
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, nid)
            }
            OP_CONTAINS => {
                let yes = if let (Some(a), Some(d)) =
                    (node_id_arg(ctx, args, 0), node_id_arg(ctx, args, 1))
                {
                    (*state.doc).contains(a, d)
                } else {
                    false
                };
                bw_new_bool(ctx, i32::from(yes))
            }
            OP_MATCHES => {
                let yes = match node_id_arg(ctx, args, 0) {
                    Some(n) => {
                        let sel = js_to_string_lossy(ctx, arg(args, 1));
                        (*state.doc).matches_selector(n, &sel)
                    }
                    None => false,
                };
                bw_new_bool(ctx, i32::from(yes))
            }
            OP_CLOSEST => {
                let id = match node_id_arg(ctx, args, 0) {
                    Some(n) => {
                        let sel = js_to_string_lossy(ctx, arg(args, 1));
                        (*state.doc)
                            .closest(n, &sel)
                            .map(|found| found.0 as i32)
                            .unwrap_or(-1)
                    }
                    None => -1,
                };
                bw_new_int32(ctx, id)
            }
            OP_GET_LOCATION_JSON => {
                let json = url_to_json(&state.base_url);
                js_str(ctx, &json)
            }
            OP_PARSE_URL_JSON => {
                let input = js_to_string_lossy(ctx, arg(args, 0));
                let base = js_to_string_lossy(ctx, arg(args, 1));
                let resolved = if base.is_empty() {
                    Url::parse(&input)
                } else {
                    Url::parse(&base).and_then(|b| b.join(&input))
                };
                match resolved {
                    Ok(u) => js_str(ctx, &url_struct_to_json(&u)),
                    Err(e) => {
                        let json = format!("{{\"error\":\"{}\"}}", json_escape(&e.to_string()));
                        js_str(ctx, &json)
                    }
                }
            }
            OP_STORAGE_LEN => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let store = if is_local {
                    &*state.local_storage
                } else {
                    &*state.session_storage
                };
                bw_new_int32(ctx, store.len(&state.origin) as i32)
            }
            OP_STORAGE_GET => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let key = js_to_string_lossy(ctx, arg(args, 1));
                let store = if is_local {
                    &*state.local_storage
                } else {
                    &*state.session_storage
                };
                match store.get(&state.origin, &key) {
                    Some(v) => js_str(ctx, v),
                    None => bw_undefined(),
                }
            }
            OP_STORAGE_SET => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let key = js_to_string_lossy(ctx, arg(args, 1));
                let val = js_to_string_lossy(ctx, arg(args, 2));
                let store = if is_local {
                    &mut *state.local_storage
                } else {
                    &mut *state.session_storage
                };
                store.set(&state.origin, &key, &val);
                bw_undefined()
            }
            OP_STORAGE_REMOVE => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let key = js_to_string_lossy(ctx, arg(args, 1));
                let store = if is_local {
                    &mut *state.local_storage
                } else {
                    &mut *state.session_storage
                };
                store.remove(&state.origin, &key);
                bw_undefined()
            }
            OP_STORAGE_CLEAR => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let store = if is_local {
                    &mut *state.local_storage
                } else {
                    &mut *state.session_storage
                };
                store.clear(&state.origin);
                bw_undefined()
            }
            OP_STORAGE_KEY => {
                let is_local = crate::ffi::bw_to_bool(ctx, arg(args, 0)) > 0;
                let idx = js_to_i32(ctx, arg(args, 1)).unwrap_or(-1);
                if idx < 0 {
                    return bw_undefined();
                }
                let store = if is_local {
                    &*state.local_storage
                } else {
                    &*state.session_storage
                };
                match store.key(&state.origin, idx as usize) {
                    Some(k) => js_str(ctx, k),
                    None => bw_undefined(),
                }
            }
            OP_CONSOLE_PUSH => {
                let level = js_to_string_lossy(ctx, arg(args, 0));
                let msg = js_to_string_lossy(ctx, arg(args, 1));
                let console = &mut *state.console;
                if state.max_console_entries > 0 {
                    if console.len() >= state.max_console_entries {
                        console.remove(0);
                    }
                    console.push(format!("[{}] {}", level, msg));
                }
                (*state.stats).console_messages += 1;
                bw_undefined()
            }
            OP_SET_TIMER => {
                let delay_ms = js_to_f64(ctx, arg(args, 0)).unwrap_or(0.0).max(0.0) as u64;
                let is_interval = crate::ffi::bw_to_bool(ctx, arg(args, 1)) > 0;
                let timers = &mut *state.timers;
                if timers.len() >= state.max_timers {
                    return bw_new_int32(ctx, 0);
                }
                let next_id = &mut *state.next_timer_id;
                let id = *next_id;
                *next_id = next_id.wrapping_add(1).max(1);
                let dur = Duration::from_millis(delay_ms);
                timers.push(TimerEntry {
                    id,
                    due: Instant::now() + dur,
                    interval: if is_interval {
                        Some(dur.max(Duration::from_millis(1)))
                    } else {
                        None
                    },
                });
                bw_new_int32(ctx, id as i32)
            }
            OP_CLEAR_TIMER => {
                if let Some(id) = js_to_i32(ctx, arg(args, 0)) {
                    if id > 0 {
                        (*state.timers).retain(|t| t.id != id as u32);
                    }
                }
                bw_undefined()
            }
            OP_ATTACH_SHADOW => {
                let Some(id) = node_id_arg(ctx, args, 0) else {
                    return bw_new_int32(ctx, -1);
                };
                let mode_raw = js_to_string_lossy(ctx, arg(args, 1));
                let Some(mode) = orvix_dom::ShadowMode::parse(&mode_raw) else {
                    return bw_new_int32(ctx, -2);
                };
                match (*state.doc).attach_shadow(id, mode) {
                    Some(sr) => bw_new_int32(ctx, sr.0 as i32),
                    None => bw_new_int32(ctx, -1),
                }
            }
            OP_SHADOW_ROOT => {
                let id = node_id_arg(ctx, args, 0)
                    .and_then(|n| (*state.doc).open_shadow_root(n))
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, id)
            }
            OP_GET_ELEMENT_BY_ID_IN => {
                let root = node_id_arg(ctx, args, 0).unwrap_or((*state.doc).root);
                let target = js_to_string_lossy(ctx, arg(args, 1));
                let found = (*state.doc)
                    .get_element_by_id_within(root, &target)
                    .map(|n| n.0 as i32)
                    .unwrap_or(-1);
                bw_new_int32(ctx, found)
            }
            OP_SHADOW_MODE => {
                let mode = node_id_arg(ctx, args, 0)
                    .and_then(|n| (*state.doc).get(n).and_then(|node| node.shadow_mode()))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                js_str(ctx, mode)
            }
            OP_PERFORMANCE_NOW => {
                let ms = state.page_start.elapsed().as_secs_f64() * 1000.0;
                bw_new_float64(ctx, ms)
            }
            OP_GET_ATTR_NAMES => {
                let arr = bw_new_array(ctx);
                if let Some(id) = node_id_arg(ctx, args, 0) {
                    if let Some(node) = (*state.doc).get(id) {
                        if let orvix_dom::NodeKind::Element { attrs, .. } = &node.kind {
                            for (i, (name, _)) in attrs.iter().enumerate() {
                                let _ = bw_set_property_uint32(
                                    ctx,
                                    arr,
                                    i as u32,
                                    js_str(ctx, name),
                                );
                            }
                        }
                    }
                }
                arr
            }
            OP_FETCH => {
                let raw_url = js_to_string_lossy(ctx, arg(args, 0));
                let method = js_to_string_lossy(ctx, arg(args, 1));
                let headers_json = js_to_string_lossy(ctx, arg(args, 2));
                let body_arg = arg(args, 3);
                let body_str = if crate::ffi::bw_is_null(body_arg) != 0
                    || crate::ffi::bw_is_undefined(body_arg) != 0
                {
                    None
                } else {
                    Some(js_to_string_lossy(ctx, body_arg))
                };

                let resolved = resolve_against_base(&state.base_url, &raw_url);
                let headers = parse_header_pairs_json(&headers_json);
                let stats = &mut *state.stats;
                stats.fetch_requests += 1;

                let target_url = match Url::parse(&resolved) {
                    Ok(u) => u,
                    Err(err) => {
                        let json = format!("{{\"error\":\"{}\"}}", json_escape(&err.to_string()));
                        return js_str(ctx, &json);
                    }
                };
                if !matches!(target_url.scheme.as_str(), "http" | "https") {
                    stats.fetch_blocked += 1;
                    let json = format!(
                        "{{\"error\":\"blocked disallowed fetch scheme '{}'\"}}",
                        json_escape(&target_url.scheme)
                    );
                    return js_str(ctx, &json);
                }
                let page_is_loopback = Url::parse(&state.base_url)
                    .ok()
                    .map(|p| matches!(p.scheme.as_str(), "http" | "https") && p.is_local_host())
                    .unwrap_or(false);
                if target_url.is_local_host() && !page_is_loopback {
                    stats.fetch_blocked += 1;
                    let json = format!(
                        "{{\"error\":\"blocked fetch to loopback host '{}' from non-loopback origin\"}}",
                        json_escape(&target_url.host)
                    );
                    return js_str(ctx, &json);
                }

                let client = &mut *state.client;
                let result = client.fetch_with_referer_kind(
                    &method,
                    &resolved,
                    &headers,
                    body_str.as_deref().map(str::as_bytes),
                    if state.base_url.is_empty() {
                        None
                    } else {
                        Some(state.base_url.as_str())
                    },
                    false,
                    ResourceKind::Fetch,
                );

                match result {
                    Ok(resp) => {
                        let mut hdrs_json = String::from("[");
                        for (i, (k, v)) in resp.headers.iter().enumerate() {
                            if i > 0 {
                                hdrs_json.push(',');
                            }
                            hdrs_json.push_str(&format!(
                                "[\"{}\",\"{}\"]",
                                json_escape(k),
                                json_escape(v)
                            ));
                        }
                        hdrs_json.push(']');
                        let status_text = reason_phrase(resp.status);
                        let body_text = resp.text();
                        let json = format!(
                            "{{\"status\":{},\"statusText\":\"{}\",\"url\":\"{}\",\"headers\":{},\"body\":\"{}\"}}",
                            resp.status,
                            json_escape(status_text),
                            json_escape(&resp.url),
                            hdrs_json,
                            json_escape(&body_text),
                        );
                        js_str(ctx, &json)
                    }
                    Err(NetError::Blocked(msg)) => {
                        stats.fetch_blocked += 1;
                        let json = format!(
                            "{{\"error\":\"blocked by privacy policy: {}\"}}",
                            json_escape(&msg)
                        );
                        js_str(ctx, &json)
                    }
                    Err(err) => {
                        let json = format!("{{\"error\":\"{}\"}}", json_escape(&err.to_string()));
                        js_str(ctx, &json)
                    }
                }
            }
            _ => bw_undefined(),
        }
    }
}

pub fn resolve_against_base(base_url: &str, reference: &str) -> String {
    let r = reference.trim();
    if let Ok(base) = Url::parse(base_url) {
        if let Ok(joined) = base.join(r) {
            return joined.to_string();
        }
    }
    orvix_dom::resolve_url(base_url, r)
}

pub fn origin_of(url_str: &str) -> String {
    if let Ok(u) = Url::parse(url_str) {
        if u.scheme == "http" || u.scheme == "https" {
            return u.origin();
        }
        return format!("{}://", u.scheme);
    }
    "null".to_string()
}

fn url_to_json(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(u) => url_struct_to_json(&u),
        Err(_) => format!(
            "{{\"href\":\"{}\",\"protocol\":\"\",\"host\":\"\",\"hostname\":\"\",\"port\":\"\",\"pathname\":\"/\",\"search\":\"\",\"hash\":\"\",\"origin\":\"null\"}}",
            json_escape(raw)
        ),
    }
}

fn url_struct_to_json(u: &Url) -> String {
    let protocol = format!("{}:", u.scheme);
    let host = u.host_header();
    let hostname = u.host.clone();
    let port = u.port.map(|p| p.to_string()).unwrap_or_default();
    let pathname = if u.path.is_empty() {
        "/".to_string()
    } else {
        u.path.clone()
    };
    let search = u
        .query
        .as_ref()
        .map(|q| format!("?{}", q))
        .unwrap_or_default();
    let hash = u
        .fragment
        .as_ref()
        .map(|f| format!("#{}", f))
        .unwrap_or_default();
    let origin = if u.scheme == "http" || u.scheme == "https" {
        u.origin()
    } else {
        "null".to_string()
    };
    let href = u.to_string();
    format!(
        "{{\"href\":\"{}\",\"protocol\":\"{}\",\"host\":\"{}\",\"hostname\":\"{}\",\"port\":\"{}\",\"pathname\":\"{}\",\"search\":\"{}\",\"hash\":\"{}\",\"origin\":\"{}\"}}",
        json_escape(&href),
        json_escape(&protocol),
        json_escape(&host),
        json_escape(&hostname),
        json_escape(&port),
        json_escape(&pathname),
        json_escape(&search),
        json_escape(&hash),
        json_escape(&origin),
    )
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Minimal parser for `[["key","value"], ...]` emitted by `bootstrap.js`.
fn parse_header_pairs_json(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    skip_ws(&mut i);
    if i >= bytes.len() || bytes[i] != b'[' {
        return out;
    }
    i += 1;

    loop {
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] == b']' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] != b'[' {
            break;
        }
        i += 1;
        skip_ws(&mut i);
        let Some(k) = parse_json_string(bytes, &mut i) else {
            break;
        };
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] != b',' {
            break;
        }
        i += 1;
        skip_ws(&mut i);
        let Some(v) = parse_json_string(bytes, &mut i) else {
            break;
        };
        skip_ws(&mut i);
        if i < bytes.len() && bytes[i] == b']' {
            i += 1;
        }
        out.push((k, v));
    }
    out
}

fn computed_style_value(style: &ComputedStyle, prop: &str) -> String {
    match prop {
        "display" => style.display.as_css().to_string(),
        "visibility" => {
            if style.visibility_hidden {
                "hidden".into()
            } else {
                "visible".into()
            }
        }
        "color" => format!("rgb({}, {}, {})", style.color.r, style.color.g, style.color.b),
        "font-size" => format!("{}px", style.font_size),
        "width" => style
            .width
            .map(|w| format!("{w}px"))
            .unwrap_or_else(|| "auto".into()),
        "height" => style
            .height
            .map(|h| format!("{h}px"))
            .unwrap_or_else(|| "auto".into()),
        "overflow" | "overflow-x" | "overflow-y" => {
            if style.overflow_hidden {
                "hidden".into()
            } else {
                "visible".into()
            }
        }
        "opacity" => format!("{}", style.opacity),
        _ => String::new(),
    }
}

fn parse_json_string(bytes: &[u8], i: &mut usize) -> Option<String> {
    if *i >= bytes.len() || bytes[*i] != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < bytes.len() {
        let b = bytes[*i];
        *i += 1;
        match b {
            b'"' => return Some(out),
            b'\\' => {
                if *i >= bytes.len() {
                    return None;
                }
                let esc = bytes[*i];
                *i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0c}'),
                    b'u' => {
                        if *i + 4 > bytes.len() {
                            return None;
                        }
                        let hex = std::str::from_utf8(&bytes[*i..*i + 4]).ok()?;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                        *i += 4;
                    }
                    other => out.push(other as char),
                }
            }
            _ => {
                let start = *i - 1;
                let rest = std::str::from_utf8(&bytes[start..]).ok()?;
                let ch = rest.chars().next()?;
                out.push(ch);
                *i = start + ch.len_utf8();
            }
        }
    }
    None
}
