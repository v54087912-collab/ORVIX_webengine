use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int, c_void};
use std::slice;

#[repr(C)]
pub struct JsRuntimeRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub struct JsContextRaw {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JsVal {
    pub u: u64,
    pub tag: i64,
}

pub type BwCFuncDataCb = extern "C" fn(
    ctx: *mut JsContextRaw,
    this_val: JsVal,
    argc: c_int,
    argv: *const JsVal,
    magic: c_int,
) -> JsVal;

pub type BwInterruptCb = extern "C" fn(ctx: *mut JsContextRaw, opaque: *mut c_void) -> c_int;

extern "C" {
    pub fn bw_new_runtime() -> *mut JsRuntimeRaw;
    pub fn bw_free_runtime(rt: *mut JsRuntimeRaw);
    pub fn bw_set_memory_limit(rt: *mut JsRuntimeRaw, limit: usize);
    pub fn bw_set_max_stack_size(rt: *mut JsRuntimeRaw, stack_size: usize);
    pub fn bw_set_runtime_opaque(rt: *mut JsRuntimeRaw, opaque: *mut c_void);
    pub fn bw_set_interrupt_handler(
        rt: *mut JsRuntimeRaw,
        handler: Option<BwInterruptCb>,
        opaque: *mut c_void,
    );
    pub fn bw_memory_used_bytes(rt: *mut JsRuntimeRaw) -> usize;

    pub fn bw_new_context(rt: *mut JsRuntimeRaw) -> *mut JsContextRaw;
    pub fn bw_free_context(ctx: *mut JsContextRaw);
    pub fn bw_set_context_opaque(ctx: *mut JsContextRaw, opaque: *mut c_void);
    pub fn bw_get_context_opaque(ctx: *mut JsContextRaw) -> *mut c_void;

    pub fn bw_undefined() -> JsVal;
    pub fn bw_null() -> JsVal;
    pub fn bw_new_bool(ctx: *mut JsContextRaw, val: c_int) -> JsVal;
    pub fn bw_new_int32(ctx: *mut JsContextRaw, val: i32) -> JsVal;
    pub fn bw_new_float64(ctx: *mut JsContextRaw, val: f64) -> JsVal;
    pub fn bw_new_string_len(ctx: *mut JsContextRaw, str: *const c_char, len: usize) -> JsVal;
    pub fn bw_new_object(ctx: *mut JsContextRaw) -> JsVal;
    pub fn bw_new_array(ctx: *mut JsContextRaw) -> JsVal;
    pub fn bw_free_value(ctx: *mut JsContextRaw, val: JsVal);

    pub fn bw_is_exception(val: JsVal) -> c_int;
    pub fn bw_is_null(val: JsVal) -> c_int;
    pub fn bw_is_undefined(val: JsVal) -> c_int;
    pub fn bw_is_object(val: JsVal) -> c_int;

    pub fn bw_to_bool(ctx: *mut JsContextRaw, val: JsVal) -> c_int;
    pub fn bw_to_int32(ctx: *mut JsContextRaw, pres: *mut i32, val: JsVal) -> c_int;
    pub fn bw_to_float64(ctx: *mut JsContextRaw, pres: *mut c_double, val: JsVal) -> c_int;
    pub fn bw_to_cstring_len(ctx: *mut JsContextRaw, plen: *mut usize, val: JsVal) -> *const c_char;
    pub fn bw_free_cstring(ctx: *mut JsContextRaw, ptr: *const c_char);

    pub fn bw_get_global_object(ctx: *mut JsContextRaw) -> JsVal;
    pub fn bw_get_property_str(ctx: *mut JsContextRaw, this_obj: JsVal, prop: *const c_char)
        -> JsVal;
    pub fn bw_set_property_str(
        ctx: *mut JsContextRaw,
        this_obj: JsVal,
        prop: *const c_char,
        val: JsVal,
    ) -> c_int;
    pub fn bw_set_property_uint32(
        ctx: *mut JsContextRaw,
        this_obj: JsVal,
        idx: u32,
        val: JsVal,
    ) -> c_int;

    pub fn bw_eval(
        ctx: *mut JsContextRaw,
        input: *const c_char,
        input_len: usize,
        filename: *const c_char,
        eval_flags: c_int,
    ) -> JsVal;
    pub fn bw_eval_module_with_meta(
        ctx: *mut JsContextRaw,
        input: *const c_char,
        input_len: usize,
        filename: *const c_char,
    ) -> JsVal;
    pub fn bw_eval_compiled(ctx: *mut JsContextRaw, buf: *const u8, buf_len: usize) -> JsVal;
    pub fn bw_call(
        ctx: *mut JsContextRaw,
        func_obj: JsVal,
        this_obj: JsVal,
        argc: c_int,
        argv: *const JsVal,
    ) -> JsVal;
    pub fn bw_is_job_pending(rt: *mut JsRuntimeRaw) -> c_int;
    pub fn bw_execute_pending_job(rt: *mut JsRuntimeRaw, pctx: *mut *mut JsContextRaw) -> c_int;
    pub fn bw_get_exception(ctx: *mut JsContextRaw) -> JsVal;

    pub fn bw_new_c_function_magic(
        ctx: *mut JsContextRaw,
        cb: BwCFuncDataCb,
        name: *const c_char,
        length: c_int,
        magic: c_int,
    ) -> JsVal;

    pub fn bw_eval_flag_global() -> c_int;
    #[allow(dead_code)]
    pub fn bw_eval_flag_module() -> c_int;
    #[allow(dead_code)]
    pub fn bw_eval_flag_module_compile() -> c_int;

    pub fn bw_set_module_loader(
        rt: *mut JsRuntimeRaw,
        normalize: Option<BwModuleNormalizeCb>,
        loader: Option<BwModuleLoaderCb>,
        opaque: *mut c_void,
    );
    pub fn bw_compile_module(
        ctx: *mut JsContextRaw,
        input: *const c_char,
        input_len: usize,
        filename: *const c_char,
    ) -> *mut JsModuleDefRaw;
    pub fn bw_js_strdup(ctx: *mut JsContextRaw, str: *const c_char) -> *mut c_char;
    pub fn bw_throw_reference_error(ctx: *mut JsContextRaw, msg: *const c_char) -> JsVal;
    pub fn bw_is_promise(ctx: *mut JsContextRaw, val: JsVal) -> c_int;
    pub fn bw_promise_state(ctx: *mut JsContextRaw, val: JsVal) -> c_int;
    pub fn bw_promise_result(ctx: *mut JsContextRaw, val: JsVal) -> JsVal;
}

#[repr(C)]
pub struct JsModuleDefRaw {
    _private: [u8; 0],
}

pub type BwModuleLoaderCb = extern "C" fn(
    ctx: *mut JsContextRaw,
    module_name: *const c_char,
    opaque: *mut c_void,
) -> *mut JsModuleDefRaw;

pub type BwModuleNormalizeCb = extern "C" fn(
    ctx: *mut JsContextRaw,
    module_base_name: *const c_char,
    module_name: *const c_char,
    opaque: *mut c_void,
) -> *mut c_char;

/// Safe helper to create a JS string from a Rust `&str`.
pub unsafe fn js_str(ctx: *mut JsContextRaw, s: &str) -> JsVal {
    bw_new_string_len(ctx, s.as_ptr() as *const c_char, s.len())
}

/// Safe helper to convert a JS value to a Rust `String`.
/// Returns `None` if conversion throws an exception (caller should handle/clear exception).
pub unsafe fn js_to_string(ctx: *mut JsContextRaw, val: JsVal) -> Option<String> {
    let mut len: usize = 0;
    let ptr = bw_to_cstring_len(ctx, &mut len, val);
    if ptr.is_null() {
        return None;
    }
    let bytes = slice::from_raw_parts(ptr as *const u8, len);
    let out = String::from_utf8_lossy(bytes).into_owned();
    bw_free_cstring(ctx, ptr);
    Some(out)
}

/// Safe helper to convert a JS value to a Rust `String`, returning empty string on null/undefined.
pub unsafe fn js_to_string_lossy(ctx: *mut JsContextRaw, val: JsVal) -> String {
    if bw_is_null(val) != 0 || bw_is_undefined(val) != 0 {
        return String::new();
    }
    js_to_string(ctx, val).unwrap_or_default()
}

/// Safe helper to read an `i32` from a JS value.
pub unsafe fn js_to_i32(ctx: *mut JsContextRaw, val: JsVal) -> Option<i32> {
    let mut out: i32 = 0;
    if bw_to_int32(ctx, &mut out, val) == 0 {
        Some(out)
    } else {
        None
    }
}

/// Safe helper to read an `f64` from a JS value.
pub unsafe fn js_to_f64(ctx: *mut JsContextRaw, val: JsVal) -> Option<f64> {
    let mut out: c_double = 0.0;
    if bw_to_float64(ctx, &mut out, val) == 0 {
        Some(out)
    } else {
        None
    }
}

/// Extracts and formats the pending exception from `ctx`.
pub unsafe fn take_exception_string(ctx: *mut JsContextRaw) -> String {
    let exc = bw_get_exception(ctx);
    let msg = js_to_string(ctx, exc).unwrap_or_else(|| "unknown JavaScript exception".to_string());
    if bw_is_object(exc) != 0 {
        let stack_key = CStr::from_bytes_with_nul_unchecked(b"stack\0");
        let stack_val = bw_get_property_str(ctx, exc, stack_key.as_ptr());
        if bw_is_undefined(stack_val) == 0 && bw_is_null(stack_val) == 0 {
            if let Some(stack) = js_to_string(ctx, stack_val) {
                if !stack.trim().is_empty() && !msg.contains('\n') {
                    bw_free_value(ctx, stack_val);
                    bw_free_value(ctx, exc);
                    return format!("{}\n{}", msg, stack.trim());
                }
            }
        }
        bw_free_value(ctx, stack_val);
    }
    bw_free_value(ctx, exc);
    msg
}

/// Sets a string property on a JS object.
pub unsafe fn set_prop(ctx: *mut JsContextRaw, obj: JsVal, name: &str, val: JsVal) {
    if let Ok(cname) = CString::new(name) {
        let _ = bw_set_property_str(ctx, obj, cname.as_ptr(), val);
    } else {
        bw_free_value(ctx, val);
    }
}
