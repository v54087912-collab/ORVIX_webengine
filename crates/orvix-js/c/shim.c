#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "quickjs.h"

/* Ensure our Rust ABI struct matches QuickJS JSValue layout on this target. */
#if defined(JS_NAN_BOXING)
typedef struct bw_jsval {
    uint64_t u;
    int64_t tag;
} bw_jsval;
static inline bw_jsval bw_pack(JSValue v) {
    bw_jsval out;
    out.u = (uint64_t)v;
    out.tag = (int64_t)JS_VALUE_GET_TAG(v);
    return out;
}
static inline JSValue bw_unpack(bw_jsval v) {
    return (JSValue)v.u;
}
#else
typedef struct bw_jsval {
    uint64_t u;
    int64_t tag;
} bw_jsval;
_Static_assert(sizeof(JSValue) == sizeof(bw_jsval), "JSValue must be 16 bytes");
static inline bw_jsval bw_pack(JSValue v) {
    bw_jsval out;
    memcpy(&out, &v, sizeof(out));
    return out;
}
static inline JSValue bw_unpack(bw_jsval v) {
    JSValue out;
    memcpy(&out, &v, sizeof(out));
    return out;
}
#endif

typedef bw_jsval (*bw_c_func_data_cb)(
    JSContext *ctx,
    bw_jsval this_val,
    int argc,
    const bw_jsval *argv,
    int magic
);

typedef int (*bw_interrupt_cb)(JSContext *ctx, void *opaque);

/* --- Runtime & Context --- */

JSRuntime *bw_new_runtime(void) {
    return JS_NewRuntime();
}

void bw_free_runtime(JSRuntime *rt) {
    JS_FreeRuntime(rt);
}

void bw_set_memory_limit(JSRuntime *rt, size_t limit) {
    JS_SetMemoryLimit(rt, limit);
}

void bw_set_max_stack_size(JSRuntime *rt, size_t stack_size) {
    JS_SetMaxStackSize(rt, stack_size);
}

void bw_set_runtime_opaque(JSRuntime *rt, void *opaque) {
    JS_SetRuntimeOpaque(rt, opaque);
}

void *bw_get_runtime_opaque(JSRuntime *rt) {
    return JS_GetRuntimeOpaque(rt);
}

void bw_set_interrupt_handler(JSRuntime *rt, bw_interrupt_cb handler, void *opaque) {
    JS_SetInterruptHandler(rt, handler, opaque);
}

size_t bw_memory_used_bytes(JSRuntime *rt) {
    JSMemoryUsage s;
    JS_ComputeMemoryUsage(rt, &s);
    return (size_t)s.memory_used_size;
}

void bw_run_gc(JSRuntime *rt) {
    JS_RunGC(rt);
}

JSContext *bw_new_context(JSRuntime *rt) {
    return JS_NewContext(rt);
}

void bw_free_context(JSContext *ctx) {
    JS_FreeContext(ctx);
}

void bw_set_context_opaque(JSContext *ctx, void *opaque) {
    JS_SetContextOpaque(ctx, opaque);
}

void *bw_get_context_opaque(JSContext *ctx) {
    return JS_GetContextOpaque(ctx);
}

/* --- Value Constructors & Lifetime --- */

bw_jsval bw_undefined(void) {
    return bw_pack(JS_UNDEFINED);
}

bw_jsval bw_null(void) {
    return bw_pack(JS_NULL);
}

bw_jsval bw_exception(void) {
    return bw_pack(JS_EXCEPTION);
}

bw_jsval bw_new_bool(JSContext *ctx, int val) {
    return bw_pack(JS_NewBool(ctx, val));
}

bw_jsval bw_new_int32(JSContext *ctx, int32_t val) {
    return bw_pack(JS_NewInt32(ctx, val));
}

bw_jsval bw_new_float64(JSContext *ctx, double val) {
    return bw_pack(JS_NewFloat64(ctx, val));
}

bw_jsval bw_new_string_len(JSContext *ctx, const char *str, size_t len) {
    return bw_pack(JS_NewStringLen(ctx, str, len));
}

bw_jsval bw_new_object(JSContext *ctx) {
    return bw_pack(JS_NewObject(ctx));
}

bw_jsval bw_new_array(JSContext *ctx) {
    return bw_pack(JS_NewArray(ctx));
}

bw_jsval bw_dup_value(JSContext *ctx, bw_jsval val) {
    return bw_pack(JS_DupValue(ctx, bw_unpack(val)));
}

void bw_free_value(JSContext *ctx, bw_jsval val) {
    JS_FreeValue(ctx, bw_unpack(val));
}

/* --- Value Predicates & Conversions --- */

int bw_get_tag(bw_jsval val) {
    return JS_VALUE_GET_TAG(bw_unpack(val));
}

int bw_is_exception(bw_jsval val) {
    return JS_IsException(bw_unpack(val));
}

int bw_is_null(bw_jsval val) {
    return JS_IsNull(bw_unpack(val));
}

int bw_is_undefined(bw_jsval val) {
    return JS_IsUndefined(bw_unpack(val));
}

int bw_is_bool(bw_jsval val) {
    return JS_IsBool(bw_unpack(val));
}

int bw_is_number(bw_jsval val) {
    return JS_IsNumber(bw_unpack(val));
}

int bw_is_string(bw_jsval val) {
    return JS_IsString(bw_unpack(val));
}

int bw_is_object(bw_jsval val) {
    return JS_IsObject(bw_unpack(val));
}

int bw_is_function(JSContext *ctx, bw_jsval val) {
    return JS_IsFunction(ctx, bw_unpack(val));
}

int bw_to_bool(JSContext *ctx, bw_jsval val) {
    return JS_ToBool(ctx, bw_unpack(val));
}

int bw_to_int32(JSContext *ctx, int32_t *pres, bw_jsval val) {
    return JS_ToInt32(ctx, pres, bw_unpack(val));
}

int bw_to_float64(JSContext *ctx, double *pres, bw_jsval val) {
    return JS_ToFloat64(ctx, pres, bw_unpack(val));
}

const char *bw_to_cstring_len(JSContext *ctx, size_t *plen, bw_jsval val) {
    return JS_ToCStringLen(ctx, plen, bw_unpack(val));
}

void bw_free_cstring(JSContext *ctx, const char *ptr) {
    JS_FreeCString(ctx, ptr);
}

/* --- Properties --- */

bw_jsval bw_get_global_object(JSContext *ctx) {
    return bw_pack(JS_GetGlobalObject(ctx));
}

bw_jsval bw_get_property_str(JSContext *ctx, bw_jsval this_obj, const char *prop) {
    return bw_pack(JS_GetPropertyStr(ctx, bw_unpack(this_obj), prop));
}

int bw_set_property_str(JSContext *ctx, bw_jsval this_obj, const char *prop, bw_jsval val) {
    return JS_SetPropertyStr(ctx, bw_unpack(this_obj), prop, bw_unpack(val));
}

int bw_set_property_uint32(JSContext *ctx, bw_jsval this_obj, uint32_t idx, bw_jsval val) {
    return JS_SetPropertyUint32(ctx, bw_unpack(this_obj), idx, bw_unpack(val));
}

/* --- Eval, Call & Jobs --- */

bw_jsval bw_eval(JSContext *ctx, const char *input, size_t input_len, const char *filename, int eval_flags) {
    /* QuickJS JS_Eval requires input[input_len] == '\0'. */
    char *buf = (char *)malloc(input_len + 1);
    if (!buf) {
        return bw_pack(JS_ThrowOutOfMemory(ctx));
    }
    if (input_len > 0) {
        memcpy(buf, input, input_len);
    }
    buf[input_len] = '\0';
    JSValue res = JS_Eval(ctx, buf, input_len, filename, eval_flags);
    free(buf);
    return bw_pack(res);
}

bw_jsval bw_call(JSContext *ctx, bw_jsval func_obj, bw_jsval this_obj, int argc, const bw_jsval *argv) {
    JSValue stack_args[16];
    JSValue *args = stack_args;
    if (argc > 16) {
        args = (JSValue *)malloc(sizeof(JSValue) * (size_t)argc);
        if (!args) {
            return bw_pack(JS_ThrowOutOfMemory(ctx));
        }
    }
    for (int i = 0; i < argc; i++) {
        args[i] = bw_unpack(argv[i]);
    }
    JSValue res = JS_Call(ctx, bw_unpack(func_obj), bw_unpack(this_obj), argc, args);
    if (argc > 16) {
        free(args);
    }
    return bw_pack(res);
}

int bw_is_job_pending(JSRuntime *rt) {
    return JS_IsJobPending(rt);
}

int bw_execute_pending_job(JSRuntime *rt, JSContext **pctx) {
    return JS_ExecutePendingJob(rt, pctx);
}

bw_jsval bw_get_exception(JSContext *ctx) {
    return bw_pack(JS_GetException(ctx));
}

/* --- Exceptions --- */

bw_jsval bw_throw_type_error(JSContext *ctx, const char *msg) {
    return bw_pack(JS_ThrowTypeError(ctx, "%s", msg));
}

bw_jsval bw_throw_error(JSContext *ctx, const char *msg) {
    return bw_pack(JS_ThrowInternalError(ctx, "%s", msg));
}

/* --- Native Function Bridge --- */

static JSValue bw_c_trampoline(
    JSContext *ctx,
    JSValueConst this_val,
    int argc,
    JSValueConst *argv,
    int magic,
    JSValue *func_data
) {
    int64_t fn_ptr_val = 0;
    if (JS_ToInt64(ctx, &fn_ptr_val, func_data[0]) != 0 || fn_ptr_val == 0) {
        return JS_ThrowInternalError(ctx, "invalid host callback");
    }
    bw_c_func_data_cb cb = (bw_c_func_data_cb)(uintptr_t)(uint64_t)fn_ptr_val;

    bw_jsval stack_args[16];
    bw_jsval *args = stack_args;
    if (argc > 16) {
        args = (bw_jsval *)malloc(sizeof(bw_jsval) * (size_t)argc);
        if (!args) {
            return JS_ThrowOutOfMemory(ctx);
        }
    }
    for (int i = 0; i < argc; i++) {
        args[i] = bw_pack(argv[i]);
    }
    bw_jsval res = cb(ctx, bw_pack(this_val), argc, args, magic);
    if (argc > 16) {
        free(args);
    }
    return bw_unpack(res);
}

bw_jsval bw_new_c_function_magic(
    JSContext *ctx,
    bw_c_func_data_cb cb,
    const char *name,
    int length,
    int magic
) {
    (void)name;
    JSValue ptr_val = JS_NewInt64(ctx, (int64_t)(uintptr_t)cb);
    JSValue fn = JS_NewCFunctionData(ctx, bw_c_trampoline, length, magic, 1, &ptr_val);
    JS_FreeValue(ctx, ptr_val);
    return bw_pack(fn);
}

bw_jsval bw_eval_compiled(JSContext *ctx, const uint8_t *buf, size_t buf_len) {
    JSValue obj = JS_ReadObject(ctx, buf, buf_len, JS_READ_OBJ_BYTECODE);
    if (JS_IsException(obj)) {
        return bw_pack(obj);
    }
    return bw_pack(JS_EvalFunction(ctx, obj));
}

int bw_eval_flag_global(void) {
    return JS_EVAL_TYPE_GLOBAL;
}

int bw_eval_flag_compile_only(void) {
    return JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY;
}

int bw_eval_flag_module(void) {
    return JS_EVAL_TYPE_MODULE;
}

int bw_eval_flag_module_compile(void) {
    return JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY;
}

typedef JSModuleDef *(*bw_module_loader_cb)(JSContext *ctx, const char *module_name, void *opaque);
typedef char *(*bw_module_normalize_cb)(
    JSContext *ctx,
    const char *module_base_name,
    const char *module_name,
    void *opaque
);

void bw_set_module_loader(
    JSRuntime *rt,
    bw_module_normalize_cb normalize,
    bw_module_loader_cb loader,
    void *opaque
) {
    JS_SetModuleLoaderFunc(rt, normalize, loader, opaque);
}

static JSValue bw_import_meta_resolve(
    JSContext *ctx,
    JSValueConst this_val,
    int argc,
    JSValueConst *argv
) {
    if (argc < 1) {
        return JS_ThrowTypeError(ctx, "import.meta.resolve requires a specifier");
    }
    JSValue url_val = JS_GetPropertyStr(ctx, this_val, "url");
    JSValue global = JS_GetGlobalObject(ctx);
    JSValue url_ctor = JS_GetPropertyStr(ctx, global, "URL");
    JSValue args[2] = { argv[0], url_val };
    JSValue url_obj = JS_CallConstructor(ctx, url_ctor, 2, args);
    JS_FreeValue(ctx, url_ctor);
    JS_FreeValue(ctx, global);
    JS_FreeValue(ctx, url_val);
    if (JS_IsException(url_obj)) {
        return url_obj;
    }
    JSValue href = JS_GetPropertyStr(ctx, url_obj, "href");
    JS_FreeValue(ctx, url_obj);
    return href;
}

static void bw_populate_import_meta(JSContext *ctx, JSModuleDef *m, const char *filename) {
    if (!m || !filename || !*filename) {
        return;
    }
    JSValue meta = JS_GetImportMeta(ctx, m);
    if (JS_IsException(meta)) {
        return;
    }
    JS_SetPropertyStr(ctx, meta, "url", JS_NewString(ctx, filename));
    JS_SetPropertyStr(ctx, meta, "resolve", JS_NewCFunction(ctx, bw_import_meta_resolve, "resolve", 1));
    JS_FreeValue(ctx, meta);
}

JSModuleDef *bw_compile_module(JSContext *ctx, const char *input, size_t input_len, const char *filename) {
    char *buf = (char *)malloc(input_len + 1);
    if (!buf) {
        JS_ThrowOutOfMemory(ctx);
        return NULL;
    }
    if (input_len > 0) {
        memcpy(buf, input, input_len);
    }
    buf[input_len] = '\0';
    JSValue obj = JS_Eval(ctx, buf, input_len, filename, JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    free(buf);
    if (JS_IsException(obj)) {
        return NULL;
    }
    JSModuleDef *m = (JSModuleDef *)JS_VALUE_GET_PTR(obj);
    bw_populate_import_meta(ctx, m, filename);
    JS_FreeValue(ctx, obj);
    return m;
}

bw_jsval bw_eval_module_with_meta(
    JSContext *ctx,
    const char *input,
    size_t input_len,
    const char *filename
) {
    char *buf = (char *)malloc(input_len + 1);
    if (!buf) {
        return bw_pack(JS_ThrowOutOfMemory(ctx));
    }
    if (input_len > 0) {
        memcpy(buf, input, input_len);
    }
    buf[input_len] = '\0';
    JSValue obj = JS_Eval(
        ctx,
        buf,
        input_len,
        filename,
        JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY
    );
    free(buf);
    if (JS_IsException(obj)) {
        return bw_pack(obj);
    }
    JSModuleDef *m = (JSModuleDef *)JS_VALUE_GET_PTR(obj);
    bw_populate_import_meta(ctx, m, filename);
    return bw_pack(JS_EvalFunction(ctx, obj));
}

char *bw_js_strdup(JSContext *ctx, const char *str) {
    if (!str) {
        return NULL;
    }
    size_t len = strlen(str);
    char *out = (char *)js_malloc(ctx, len + 1);
    if (!out) {
        return NULL;
    }
    memcpy(out, str, len + 1);
    return out;
}

bw_jsval bw_throw_reference_error(JSContext *ctx, const char *msg) {
    return bw_pack(JS_ThrowReferenceError(ctx, "%s", msg));
}

int bw_is_promise(JSContext *ctx, bw_jsval val) {
    (void)ctx;
    return JS_IsPromise(bw_unpack(val)) ? 1 : 0;
}

int bw_promise_state(JSContext *ctx, bw_jsval val) {
    return (int)JS_PromiseState(ctx, bw_unpack(val));
}

bw_jsval bw_promise_result(JSContext *ctx, bw_jsval val) {
    return bw_pack(JS_PromiseResult(ctx, bw_unpack(val)));
}

int bw_eval_flag_strict(void) {
    return JS_EVAL_FLAG_STRICT;
}
