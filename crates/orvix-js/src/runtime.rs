use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orvix_dom::{CompiledStylesheet, Document, NodeId, NodeKind};
use orvix_net::{HttpClient, NetError, ResourceKind, Url};

use crate::ffi::{
    bw_call, bw_compile_module, bw_eval, bw_eval_compiled, bw_eval_flag_global,
    bw_eval_module_with_meta, bw_free_context, bw_free_runtime, bw_free_value,
    bw_get_context_opaque, bw_get_global_object, bw_get_property_str, bw_is_exception,
    bw_is_job_pending, bw_is_promise, bw_js_strdup, bw_execute_pending_job, bw_memory_used_bytes,
    bw_new_bool, bw_new_context, bw_new_int32, bw_new_runtime, bw_promise_result, bw_promise_state,
    bw_set_interrupt_handler, bw_set_max_stack_size, bw_set_memory_limit, bw_set_module_loader,
    bw_set_runtime_opaque, bw_throw_reference_error, bw_to_bool, bw_undefined, js_str,
    js_to_string_lossy, take_exception_string, JsContextRaw, JsModuleDefRaw, JsRuntimeRaw, JsVal,
};
use crate::host::{
    build_host_object, interrupt_handler, origin_of, resolve_against_base, HostGuard, HostState,
    RuntimeState, StorageStore, TimerEntry,
};
use crate::{JsConfig, JsError, JsStats};

const BOOTSTRAP_JS: &str = include_str!("bootstrap.js");
const BOOTSTRAP_BC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bootstrap.bc"));

pub struct JsRuntime {
    config: JsConfig,
    rt: *mut JsRuntimeRaw,
    ctx: *mut JsContextRaw,
    rt_state: Box<RuntimeState>,
    dispatch_fn: JsVal,
    invoke_timer_fn: JsVal,
    timers: Vec<TimerEntry>,
    next_timer_id: u32,
    console: Vec<String>,
    local_storage: StorageStore,
    session_storage: StorageStore,
    stats: JsStats,
    ready_state: String,
    page_start: Instant,
    style_sheets: Vec<Arc<CompiledStylesheet>>,
    style_viewport_w: f32,
    styles_dirty: bool,
    dirty_root: Option<NodeId>,
    import_map: HashMap<String, String>,
}

impl JsRuntime {
    pub fn new(config: JsConfig) -> Result<Self, JsError> {
        unsafe {
            let rt = bw_new_runtime();
            if rt.is_null() {
                return Err(JsError::InitFailed("JS_NewRuntime returned null".into()));
            }
            bw_set_memory_limit(rt, config.memory_limit_bytes);
            bw_set_max_stack_size(rt, config.stack_limit_bytes);

            let mut rt_state = Box::new(RuntimeState {
                deadline: Instant::now() + Duration::from_millis(config.timeout_ms.max(1)),
                timed_out: false,
            });
            let state_ptr = (&mut *rt_state as *mut RuntimeState).cast::<c_void>();
            bw_set_runtime_opaque(rt, state_ptr);
            bw_set_interrupt_handler(rt, Some(interrupt_handler), state_ptr);
            bw_set_module_loader(
                rt,
                Some(module_normalize),
                Some(module_loader),
                std::ptr::null_mut(),
            );

            let mut runtime = Self {
                config,
                rt,
                ctx: std::ptr::null_mut(),
                rt_state,
                dispatch_fn: bw_undefined(),
                invoke_timer_fn: bw_undefined(),
                timers: Vec::new(),
                next_timer_id: 1,
                console: Vec::new(),
                local_storage: StorageStore::default(),
                session_storage: StorageStore::default(),
                stats: JsStats::default(),
                ready_state: "loading".to_string(),
                page_start: Instant::now(),
                style_sheets: Vec::new(),
                style_viewport_w: 1024.0,
                styles_dirty: false,
                dirty_root: None,
                import_map: HashMap::new(),
            };
            runtime.init_context()?;
            Ok(runtime)
        }
    }

    /// Provide compiled stylesheets so `getComputedStyle()` can cascade lazily on demand.
    pub fn set_compiled_stylesheets(
        &mut self,
        sheets: Vec<Arc<CompiledStylesheet>>,
        viewport_w: f32,
        dirty: bool,
    ) {
        self.style_sheets = sheets;
        self.style_viewport_w = viewport_w;
        self.styles_dirty = dirty;
        self.dirty_root = None;
    }

    /// Returns true if DOM mutations (or initial deferred styling) require a CSS cascade.
    pub fn styles_dirty(&self) -> bool {
        self.styles_dirty
    }

    /// Returns the lowest common dirty subtree root if incremental restyle is possible.
    pub fn dirty_root(&self) -> Option<NodeId> {
        self.dirty_root
    }

    /// Creates a fresh clean JS realm (used on navigation so pages cannot leak globals/listeners).
    pub fn reset(&mut self) -> Result<(), JsError> {
        unsafe {
            self.free_context();
        }
        self.timers.clear();
        self.next_timer_id = 1;
        self.stats = JsStats::default();
        self.ready_state = "loading".to_string();
        self.page_start = Instant::now();
        self.style_sheets.clear();
        self.styles_dirty = false;
        self.dirty_root = None;
        self.import_map.clear();
        self.init_context()
    }

    fn init_context(&mut self) -> Result<(), JsError> {
        unsafe {
            let ctx = bw_new_context(self.rt);
            if ctx.is_null() {
                return Err(JsError::InitFailed("JS_NewContext returned null".into()));
            }
            self.ctx = ctx;
            self.reset_deadline();

            let mut factory = bw_eval_compiled(ctx, BOOTSTRAP_BC.as_ptr(), BOOTSTRAP_BC.len());
            if bw_is_exception(factory) != 0 {
                let _ = take_exception_string(ctx);
                let fname = CStr::from_bytes_with_nul_unchecked(b"orvix:bootstrap\0");
                factory = bw_eval(
                    ctx,
                    BOOTSTRAP_JS.as_ptr().cast(),
                    BOOTSTRAP_JS.len(),
                    fname.as_ptr(),
                    bw_eval_flag_global(),
                );
            }
            if bw_is_exception(factory) != 0 {
                let err = self.classify_exception(ctx);
                self.free_context();
                return Err(err);
            }

            let host_obj = build_host_object(ctx);
            let global = bw_get_global_object(ctx);
            let args = [host_obj];
            let api = bw_call(ctx, factory, global, 1, args.as_ptr());
            bw_free_value(ctx, host_obj);
            bw_free_value(ctx, factory);
            bw_free_value(ctx, global);

            if bw_is_exception(api) != 0 {
                let err = self.classify_exception(ctx);
                self.free_context();
                return Err(err);
            }

            let dispatch_key = CStr::from_bytes_with_nul_unchecked(b"dispatchEvent\0");
            let timer_key = CStr::from_bytes_with_nul_unchecked(b"invokeTimer\0");
            self.dispatch_fn = bw_get_property_str(ctx, api, dispatch_key.as_ptr());
            self.invoke_timer_fn = bw_get_property_str(ctx, api, timer_key.as_ptr());
            bw_free_value(ctx, api);

            Ok(())
        }
    }

    unsafe fn free_context(&mut self) {
        if !self.ctx.is_null() {
            bw_free_value(self.ctx, self.dispatch_fn);
            bw_free_value(self.ctx, self.invoke_timer_fn);
            self.dispatch_fn = bw_undefined();
            self.invoke_timer_fn = bw_undefined();
            bw_free_context(self.ctx);
            self.ctx = std::ptr::null_mut();
        }
    }

    fn reset_deadline(&mut self) {
        self.rt_state.timed_out = false;
        self.rt_state.deadline =
            Instant::now() + Duration::from_millis(self.config.timeout_ms.max(1));
    }

    unsafe fn classify_exception(&mut self, ctx: *mut JsContextRaw) -> JsError {
        if self.rt_state.timed_out {
            // Clear pending exception so runtime remains usable for subsequent calls.
            let _ = take_exception_string(ctx);
            self.rt_state.timed_out = false;
            return JsError::Timeout;
        }
        let msg = take_exception_string(ctx);
        let lower = msg.to_ascii_lowercase();
        let used = self.memory_used_bytes();
        let limit = self.config.memory_limit_bytes;
        let near_limit = limit > 0 && used.saturating_mul(100) >= limit.saturating_mul(85);
        if lower.contains("out of memory")
            || (near_limit && (lower.trim() == "null" || lower.trim().is_empty()))
        {
            JsError::MemoryLimit
        } else {
            JsError::SyntaxOrRuntime(msg)
        }
    }

    unsafe fn make_host_guard(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
    ) -> HostGuard {
        let origin = origin_of(base_url);
        HostGuard::new(
            self.ctx,
            HostState {
                doc: doc as *mut Document,
                client: client as *mut HttpClient,
                base_url: base_url.to_string(),
                origin,
                ready_state: self.ready_state.clone(),
                stats: &mut self.stats as *mut JsStats,
                timers: &mut self.timers as *mut Vec<TimerEntry>,
                next_timer_id: &mut self.next_timer_id as *mut u32,
                console: &mut self.console as *mut Vec<String>,
                local_storage: &mut self.local_storage as *mut StorageStore,
                session_storage: &mut self.session_storage as *mut StorageStore,
                page_start: self.page_start,
                max_timers: self.config.max_timers,
                max_console_entries: self.config.max_console_entries,
                max_scripts: self.config.max_scripts,
                max_script_bytes: self.config.max_script_bytes,
                style_sheets: &self.style_sheets as *const Vec<Arc<CompiledStylesheet>>,
                style_viewport_w: self.style_viewport_w,
                styles_dirty: &mut self.styles_dirty as *mut bool,
                dirty_root: &mut self.dirty_root as *mut Option<NodeId>,
                import_map: &self.import_map as *const HashMap<String, String>,
            },
        )
    }

    unsafe fn drain_microtasks(&mut self) -> Result<(), JsError> {
        let mut job_ctx: *mut JsContextRaw = std::ptr::null_mut();
        while bw_is_job_pending(self.rt) != 0 {
            if Instant::now() >= self.rt_state.deadline {
                self.rt_state.timed_out = true;
                return Err(JsError::Timeout);
            }
            let rc = bw_execute_pending_job(self.rt, &mut job_ctx);
            if rc < 0 {
                let err_ctx = if job_ctx.is_null() {
                    self.ctx
                } else {
                    job_ctx
                };
                return Err(self.classify_exception(err_ctx));
            }
        }
        Ok(())
    }

    unsafe fn eval_inner(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        code: &str,
        filename: &str,
    ) -> Result<String, JsError> {
        if code.len() > self.config.max_script_bytes {
            return Err(JsError::ScriptBlocked(format!(
                "script exceeded max size ({} > {} bytes)",
                code.len(),
                self.config.max_script_bytes
            )));
        }
        self.reset_deadline();
        let _guard = self.make_host_guard(doc, client, base_url);
        let c_file = CString::new(filename).unwrap_or_else(|_| CString::new("<script>").unwrap());
        let val = bw_eval(
            self.ctx,
            code.as_ptr().cast(),
            code.len(),
            c_file.as_ptr(),
            bw_eval_flag_global(),
        );
        if bw_is_exception(val) != 0 {
            return Err(self.classify_exception(self.ctx));
        }
        let result_str = js_to_string_lossy(self.ctx, val);
        bw_free_value(self.ctx, val);
        if let Err(err) = self.drain_microtasks() {
            return Err(err);
        }
        Ok(result_str)
    }

    unsafe fn eval_module_inner(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        code: &str,
        filename: &str,
    ) -> Result<(), JsError> {
        if code.len() > self.config.max_script_bytes {
            return Err(JsError::ScriptBlocked(format!(
                "script exceeded max size ({} > {} bytes)",
                code.len(),
                self.config.max_script_bytes
            )));
        }
        self.reset_deadline();
        let _guard = self.make_host_guard(doc, client, base_url);
        let c_file = CString::new(filename).unwrap_or_else(|_| CString::new("<module>").unwrap());
        let val = bw_eval_module_with_meta(
            self.ctx,
            code.as_ptr().cast(),
            code.len(),
            c_file.as_ptr(),
        );
        if bw_is_exception(val) != 0 {
            return Err(self.classify_exception(self.ctx));
        }
        if let Err(err) = self.settle_module_result(val) {
            return Err(err);
        }
        if let Err(err) = self.drain_microtasks() {
            return Err(err);
        }
        Ok(())
    }

    unsafe fn settle_module_result(&mut self, val: JsVal) -> Result<(), JsError> {
        if bw_is_promise(self.ctx, val) == 0 {
            bw_free_value(self.ctx, val);
            return Ok(());
        }
        // Drain jobs so the module promise can settle.
        let drain = self.drain_microtasks();
        let state = bw_promise_state(self.ctx, val);
        if state == 2 {
            // rejected
            let result = bw_promise_result(self.ctx, val);
            let msg = js_to_string_lossy(self.ctx, result);
            bw_free_value(self.ctx, result);
            bw_free_value(self.ctx, val);
            let _ = drain;
            return Err(JsError::SyntaxOrRuntime(if msg.is_empty() {
                "module evaluation rejected".into()
            } else {
                msg
            }));
        }
        bw_free_value(self.ctx, val);
        drain
    }

    /// Evaluates arbitrary JS code in the current page realm and returns the stringified result.
    pub fn eval(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        code: &str,
    ) -> Result<String, JsError> {
        let res = unsafe { self.eval_inner(doc, client, base_url, code, "<eval>") };
        self.stats.memory_used_bytes = self.memory_used_bytes();
        if let Err(ref e) = res {
            self.stats.last_error = Some(e.to_string());
        }
        res
    }

    /// Executes inline and external `<script>` elements in document order, respecting `defer`
    /// and enforcing `orvix-net` privacy/blocklist checks on external scripts.
    pub fn execute_page_scripts(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
    ) -> JsStats {
        let scripts = doc.find_all_by_tag("script");
        let mut normal: Vec<(Option<String>, String)> = Vec::new();
        let mut deferred: Vec<(Option<String>, String)> = Vec::new();
        let mut modules: Vec<(Option<String>, String)> = Vec::new();

        for sid in scripts {
            let Some(node) = doc.get(sid) else {
                continue;
            };
            let type_attr = node.attr("type").unwrap_or("").trim();
            if type_attr.eq_ignore_ascii_case("importmap") {
                let mut raw_map = String::new();
                for &cid in &node.children {
                    if let Some(NodeKind::Text(t)) = doc.get(cid).map(|n| &n.kind) {
                        raw_map.push_str(t);
                    }
                }
                parse_import_map_into(&raw_map, &mut self.import_map);
                continue;
            }
            let is_module = is_module_script_type(type_attr);
            if !is_module && !is_executable_script_type(type_attr) {
                continue;
            }
            if !is_module && node.has_attr("nomodule") {
                continue;
            }
            let is_defer = node.has_attr("defer");
            let src_attr = node.attr("src").map(|s| s.trim().to_string());
            let mut inline_code = String::new();
            if src_attr.as_deref().unwrap_or("").is_empty() {
                for &cid in &node.children {
                    if let Some(NodeKind::Text(t)) = doc.get(cid).map(|n| &n.kind) {
                        inline_code.push_str(t);
                    }
                }
            }
            let entry = (
                src_attr.filter(|s| !s.is_empty()),
                inline_code,
            );
            if is_module {
                modules.push(entry);
            } else if is_defer && entry.0.is_some() {
                deferred.push(entry);
            } else {
                normal.push(entry);
            }
        }

        let all_scripts = normal.into_iter().chain(deferred);
        for (idx, (src, inline)) in all_scripts.enumerate() {
            if self.stats.scripts_run >= self.config.max_scripts {
                self.stats.scripts_blocked += 1;
                self.stats.last_error = Some(format!(
                    "script limit reached (max {})",
                    self.config.max_scripts
                ));
                break;
            }

            let (code, label) = match src {
                Some(ref raw_src) => {
                    match self.load_script_source(client, base_url, raw_src) {
                        Ok(pair) => pair,
                        Err(()) => continue,
                    }
                }
                None => (inline, format!("<inline-script-{}>", idx)),
            };

            if code.trim().is_empty() {
                continue;
            }

            self.stats.scripts_run += 1;
            if let Err(err) = unsafe { self.eval_inner(doc, client, base_url, &code, &label) } {
                self.stats.scripts_failed += 1;
                self.stats.last_error = Some(err.to_string());
            }
        }

        // Module scripts are deferred: run after classic scripts, in document order.
        for (idx, (src, inline)) in modules.into_iter().enumerate() {
            if self.stats.scripts_run >= self.config.max_scripts {
                self.stats.scripts_blocked += 1;
                self.stats.last_error = Some(format!(
                    "script limit reached (max {})",
                    self.config.max_scripts
                ));
                break;
            }

            let (code, label) = match src {
                Some(ref raw_src) => {
                    match self.load_script_source(client, base_url, raw_src) {
                        Ok(pair) => pair,
                        Err(()) => continue,
                    }
                }
                None => {
                    let label = if base_url.is_empty() {
                        format!("<inline-module-{}>", idx)
                    } else {
                        format!("{}#inline-module-{}", strip_url_fragment(base_url), idx)
                    };
                    (inline, label)
                }
            };

            if code.trim().is_empty() {
                continue;
            }

            self.stats.scripts_run += 1;
            if let Err(err) = unsafe { self.eval_module_inner(doc, client, base_url, &code, &label) }
            {
                self.stats.scripts_failed += 1;
                self.stats.last_error = Some(err.to_string());
            }
        }

        // Fire DOMContentLoaded on document (bubbles to window)
        self.ready_state = "interactive".to_string();
        let _ = self.dispatch_event_key(doc, client, base_url, 0, "DOMContentLoaded", true, false);

        // Fire load on window
        self.ready_state = "complete".to_string();
        let _ = self.dispatch_event_key(doc, client, base_url, -1, "load", false, false);

        // Fire immediately-due timers (including requestAnimationFrame) so framework
        // render ticks run during page load without a separate wait_timers call.
        let _ = self.flush_timers(doc, client, base_url, 0);

        self.stats.memory_used_bytes = self.memory_used_bytes();
        self.stats.clone()
    }

    /// Dispatches a bubbling, cancelable `click` event on `node_id`.
    /// Returns `true` if `preventDefault()` was called.
    pub fn dispatch_click(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        node_id: NodeId,
    ) -> Result<bool, JsError> {
        let not_cancelled =
            self.dispatch_event_key(doc, client, base_url, node_id.0 as i32, "click", true, true)?;
        self.stats.memory_used_bytes = self.memory_used_bytes();
        Ok(!not_cancelled)
    }

    /// Dispatches bubbling `input` and `change` events on `node_id`.
    pub fn dispatch_input(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        node_id: NodeId,
    ) -> Result<(), JsError> {
        self.dispatch_event_key(doc, client, base_url, node_id.0 as i32, "input", true, false)?;
        self.dispatch_event_key(doc, client, base_url, node_id.0 as i32, "change", true, false)?;
        self.stats.memory_used_bytes = self.memory_used_bytes();
        Ok(())
    }

    /// Dispatches a bubbling, cancelable `submit` event on `form_id`.
    /// Returns `true` if `preventDefault()` was called.
    pub fn dispatch_submit(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        form_id: NodeId,
    ) -> Result<bool, JsError> {
        let not_cancelled =
            self.dispatch_event_key(doc, client, base_url, form_id.0 as i32, "submit", true, true)?;
        self.stats.memory_used_bytes = self.memory_used_bytes();
        Ok(!not_cancelled)
    }

    /// Returns `true` if the event was NOT cancelled (standard DOM `dispatchEvent` return value).
    fn dispatch_event_key(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        target_key: i32,
        event_type: &str,
        bubbles: bool,
        cancelable: bool,
    ) -> Result<bool, JsError> {
        self.stats.events_dispatched += 1;
        unsafe {
            self.reset_deadline();
            let _guard = self.make_host_guard(doc, client, base_url);
            let ev_type = js_str(self.ctx, event_type);
            let args = [
                bw_new_int32(self.ctx, target_key),
                ev_type,
                bw_new_bool(self.ctx, i32::from(bubbles)),
                bw_new_bool(self.ctx, i32::from(cancelable)),
            ];
            let res = bw_call(self.ctx, self.dispatch_fn, bw_undefined(), 4, args.as_ptr());
            bw_free_value(self.ctx, ev_type);

            if bw_is_exception(res) != 0 {
                let err = self.classify_exception(self.ctx);
                self.stats.last_error = Some(err.to_string());
                return Err(err);
            }
            let not_cancelled = bw_to_bool(self.ctx, res) != 0;
            bw_free_value(self.ctx, res);
            if let Err(err) = self.drain_microtasks() {
                self.stats.last_error = Some(err.to_string());
                return Err(err);
            }
            Ok(not_cancelled)
        }
    }

    fn load_script_source(
        &mut self,
        client: &mut HttpClient,
        base_url: &str,
        raw_src: &str,
    ) -> Result<(String, String), ()> {
        let resolved = resolve_against_base(base_url, raw_src);
        let referer = if base_url.is_empty() {
            None
        } else {
            Some(base_url)
        };
        match client.fetch_subresource_kind(&resolved, referer, ResourceKind::Script) {
            Ok(resp) => {
                if resp.body.len() > self.config.max_script_bytes {
                    self.stats.scripts_blocked += 1;
                    self.stats.last_error = Some(format!(
                        "script too large: {} ({} bytes)",
                        resolved,
                        resp.body.len()
                    ));
                    return Err(());
                }
                if !script_response_is_javascript(&resp.content_type, &resp.body) {
                    self.stats.scripts_failed += 1;
                    self.stats.last_error = Some(format!(
                        "script '{}': response is not JavaScript ({})",
                        resolved, resp.content_type
                    ));
                    return Err(());
                }
                Ok((resp.text(), resolved))
            }
            Err(NetError::Blocked(msg)) => {
                self.stats.scripts_blocked += 1;
                self.stats.last_error = Some(format!("blocked script: {}", msg));
                Err(())
            }
            Err(err) => {
                self.stats.scripts_failed += 1;
                self.stats.last_error = Some(format!("failed script '{}': {}", resolved, err));
                Err(())
            }
        }
    }

    /// Sleeps up to `max_wait_ms` if timers are pending and executes due callbacks in deadline order.
    /// Returns the number of timer callbacks fired.
    pub fn flush_timers(
        &mut self,
        doc: &mut Document,
        client: &mut HttpClient,
        base_url: &str,
        max_wait_ms: u64,
    ) -> usize {
        let end = Instant::now() + Duration::from_millis(max_wait_ms);
        let mut fired = 0usize;
        let max_firings = 256usize;

        while fired < max_firings {
            if self.timers.is_empty() {
                break;
            }
            let Some((next_idx, next_due)) = self
                .timers
                .iter()
                .enumerate()
                .min_by_key(|(_, t)| t.due)
                .map(|(i, t)| (i, t.due))
            else {
                break;
            };

            let now = Instant::now();
            if next_due > now {
                if next_due > end {
                    break;
                }
                let wait = next_due - now;
                std::thread::sleep(wait.min(Duration::from_millis(20)));
                continue;
            }

            let entry = self.timers.remove(next_idx);
            if let Some(interval) = entry.interval {
                self.timers.push(TimerEntry {
                    id: entry.id,
                    due: Instant::now() + interval,
                    interval: Some(interval),
                });
            }

            fired += 1;
            unsafe {
                self.reset_deadline();
                let _guard = self.make_host_guard(doc, client, base_url);
                let args = [bw_new_int32(self.ctx, entry.id as i32)];
                let res = bw_call(
                    self.ctx,
                    self.invoke_timer_fn,
                    bw_undefined(),
                    1,
                    args.as_ptr(),
                );
                if bw_is_exception(res) != 0 {
                    let err = self.classify_exception(self.ctx);
                    self.stats.last_error = Some(err.to_string());
                } else {
                    bw_free_value(self.ctx, res);
                    if let Err(err) = self.drain_microtasks() {
                        self.stats.last_error = Some(err.to_string());
                    }
                }
            }
        }

        self.stats.memory_used_bytes = self.memory_used_bytes();
        fired
    }

    pub fn console_logs(&self) -> &[String] {
        &self.console
    }

    pub fn clear_console(&mut self) {
        self.console.clear();
    }

    pub fn clear_storage(&mut self) {
        self.local_storage.clear_all();
        self.session_storage.clear_all();
    }

    pub fn stats(&self) -> JsStats {
        let mut s = self.stats.clone();
        s.memory_used_bytes = self.memory_used_bytes();
        s
    }

    pub fn has_pending_timers(&self) -> bool {
        !self.timers.is_empty()
    }

    fn memory_used_bytes(&self) -> usize {
        if self.rt.is_null() {
            0
        } else {
            unsafe { bw_memory_used_bytes(self.rt) }
        }
    }
}

impl Drop for JsRuntime {
    fn drop(&mut self) {
        unsafe {
            self.free_context();
            if !self.rt.is_null() {
                bw_set_interrupt_handler(self.rt, None, std::ptr::null_mut());
                bw_set_runtime_opaque(self.rt, std::ptr::null_mut());
                bw_free_runtime(self.rt);
                self.rt = std::ptr::null_mut();
            }
        }
    }
}

fn script_response_is_javascript(content_type: &str, body: &[u8]) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime == "text/html" || mime == "application/xhtml+xml" {
        return false;
    }
    let trimmed = body
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(15)
        .collect::<Vec<u8>>();
    if trimmed.starts_with(b"<!DOCTYPE")
        || trimmed.starts_with(b"<!doctype")
        || trimmed.starts_with(b"<html")
        || trimmed.starts_with(b"<HTML")
    {
        return false;
    }
    true
}

fn is_executable_script_type(raw: &str) -> bool {
    if raw.is_empty() {
        return true;
    }
    let lower = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
            | "text/jscript"
            | "text/x-javascript"
            | "application/x-javascript"
    )
}

fn is_module_script_type(raw: &str) -> bool {
    raw.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("module")
}

fn strip_url_fragment(url: &str) -> &str {
    url.split_once('#').map(|(u, _)| u).unwrap_or(url)
}

fn safe_cstring(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| {
        let cleaned: String = s.chars().filter(|&c| c != '\0').collect();
        CString::new(cleaned).unwrap_or_else(|_| CString::new("").unwrap())
    })
}

fn same_origin_or_file(page_url: &str, module_url: &str) -> bool {
    let page = Url::parse(strip_url_fragment(page_url)).ok();
    let module = Url::parse(strip_url_fragment(module_url)).ok();
    match (page, module) {
        (Some(p), Some(m)) => {
            if p.scheme == "file" && m.scheme == "file" {
                return true;
            }
            if !matches!(p.scheme.as_str(), "http" | "https")
                || !matches!(m.scheme.as_str(), "http" | "https")
            {
                return false;
            }
            p.same_origin(&m)
        }
        _ => false,
    }
}

extern "C" fn module_normalize(
    ctx: *mut JsContextRaw,
    module_base_name: *const c_char,
    module_name: *const c_char,
    _opaque: *mut c_void,
) -> *mut c_char {
    unsafe {
        let base = if module_base_name.is_null() {
            ""
        } else {
            CStr::from_ptr(module_base_name).to_str().unwrap_or("")
        };
        let name = if module_name.is_null() {
            ""
        } else {
            CStr::from_ptr(module_name).to_str().unwrap_or("")
        };
        let (effective_base, mapped_name) = {
            let ptr = bw_get_context_opaque(ctx) as *mut HostState;
            let eff = if base.contains("://") {
                strip_url_fragment(base).to_string()
            } else if !ptr.is_null() {
                strip_url_fragment(&(*ptr).base_url).to_string()
            } else {
                String::new()
            };
            let mapped = if !ptr.is_null() && !(*ptr).import_map.is_null() {
                lookup_import_map(&*(*ptr).import_map, name)
            } else {
                None
            };
            (eff, mapped)
        };
        let target_name = mapped_name.as_deref().unwrap_or(name);
        let resolved = if target_name.starts_with("./")
            || target_name.starts_with("../")
            || target_name.starts_with('/')
            || target_name.contains("://")
            || target_name.starts_with('.')
        {
            if !effective_base.is_empty() {
                resolve_against_base(&effective_base, target_name)
            } else {
                target_name.to_string()
            }
        } else {
            target_name.to_string()
        };
        let c_res = safe_cstring(&resolved);
        bw_js_strdup(ctx, c_res.as_ptr())
    }
}

extern "C" fn module_loader(
    ctx: *mut JsContextRaw,
    module_name: *const c_char,
    _opaque: *mut c_void,
) -> *mut JsModuleDefRaw {
    unsafe {
        let name = if module_name.is_null() {
            ""
        } else {
            CStr::from_ptr(module_name).to_str().unwrap_or("")
        };
        let ptr = bw_get_context_opaque(ctx) as *mut HostState;
        if ptr.is_null() {
            let msg = safe_cstring(&format!(
                "could not load module '{}': host unavailable",
                name
            ));
            let _ = bw_throw_reference_error(ctx, msg.as_ptr());
            return std::ptr::null_mut();
        }
        let state = &mut *ptr;
        let normalized_name = if !name.contains("://")
            && (name.starts_with('/') || name.starts_with("./") || name.starts_with("../"))
            && !state.base_url.is_empty()
        {
            resolve_against_base(strip_url_fragment(&state.base_url), name)
        } else {
            name.to_string()
        };
        let name = normalized_name.as_str();
        if (*state.stats).scripts_run >= state.max_scripts {
            let msg = safe_cstring(&format!(
                "blocked module import '{}': script limit ({}) reached",
                name, state.max_scripts
            ));
            let _ = bw_throw_reference_error(ctx, msg.as_ptr());
            (*state.stats).scripts_blocked += 1;
            return std::ptr::null_mut();
        }
        if !same_origin_or_file(&state.base_url, name) {
            let msg = safe_cstring(&format!(
                "blocked cross-origin module import '{}'",
                name
            ));
            let _ = bw_throw_reference_error(ctx, msg.as_ptr());
            (*state.stats).scripts_blocked += 1;
            return std::ptr::null_mut();
        }
        let client = &mut *state.client;
        let referer = if state.base_url.is_empty() {
            None
        } else {
            Some(state.base_url.as_str())
        };
        let source = match client.fetch_subresource_kind(name, referer, ResourceKind::Script) {
            Ok(resp) => {
                if resp.body.len() > state.max_script_bytes {
                    let msg = safe_cstring(&format!(
                        "blocked module import '{}': exceeds max_script_bytes ({})",
                        name, state.max_script_bytes
                    ));
                    let _ = bw_throw_reference_error(ctx, msg.as_ptr());
                    (*state.stats).scripts_blocked += 1;
                    return std::ptr::null_mut();
                }
                resp.text()
            }
            Err(err) => {
                let msg = safe_cstring(&format!("could not load module '{}': {}", name, err));
                let _ = bw_throw_reference_error(ctx, msg.as_ptr());
                return std::ptr::null_mut();
            }
        };
        (*state.stats).scripts_run += 1;
        let c_name = if name.is_empty() {
            safe_cstring("<module>")
        } else {
            safe_cstring(name)
        };
        bw_compile_module(ctx, source.as_ptr().cast(), source.len(), c_name.as_ptr())
    }
}

fn lookup_import_map(map: &HashMap<String, String>, spec: &str) -> Option<String> {
    if let Some(exact) = map.get(spec) {
        return Some(exact.clone());
    }
    let mut best_prefix = "";
    let mut best_target = "";
    for (k, v) in map {
        if k.ends_with('/') && spec.starts_with(k.as_str()) && k.len() > best_prefix.len() {
            best_prefix = k.as_str();
            best_target = v.as_str();
        }
    }
    if !best_prefix.is_empty() {
        Some(format!("{}{}", best_target, &spec[best_prefix.len()..]))
    } else {
        None
    }
}

/// Minimal zero-dependency extractor for `"imports": { "key": "value" }` inside `<script type="importmap">`.
fn parse_import_map_into(raw: &str, out: &mut HashMap<String, String>) {
    let bytes = raw.as_bytes();
    let Some(idx) = raw.find("\"imports\"") else {
        return;
    };
    let mut i = idx + "\"imports\"".len();
    while i < bytes.len() && bytes[i] != b'{' {
        i += 1;
    }
    if i >= bytes.len() {
        return;
    }
    i += 1;

    fn read_json_str(b: &[u8], p: &mut usize) -> Option<String> {
        while *p < b.len() && b[*p].is_ascii_whitespace() {
            *p += 1;
        }
        if *p >= b.len() || b[*p] != b'"' {
            return None;
        }
        *p += 1;
        let mut s = String::new();
        while *p < b.len() {
            let ch = b[*p];
            *p += 1;
            if ch == b'\\' && *p < b.len() {
                let esc = b[*p];
                *p += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    _ => s.push(esc as char),
                }
            } else if ch == b'"' {
                return Some(s);
            } else {
                s.push(ch as char);
            }
        }
        None
    }

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        let Some(key) = read_json_str(bytes, &mut i) else {
            break;
        };
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b':') {
            i += 1;
        }
        let Some(val) = read_json_str(bytes, &mut i) else {
            break;
        };
        if !key.is_empty() && !val.is_empty() {
            out.insert(key, val);
        }
    }
}
