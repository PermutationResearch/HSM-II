// QuickJS values and callbacks stay in C. Blood owns files, the continuation
// protocol and when a new checkpoint may replace a previous one.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <quickjs.h>

typedef struct {
    JSRuntime *rt;
    JSContext *ctx;
    uint8_t *bytes;
    size_t len;
    uint64_t branches;
} Machine;

static JSValue pause_call(JSContext *ctx, JSValueConst receiver, int argc,
                          JSValueConst *argv) {
    (void)receiver;
    (void)argc;
    (void)argv;
    return JS_SuspendCall(ctx);
}

static JSValue print_call(JSContext *ctx, JSValueConst receiver, int argc,
                          JSValueConst *argv) {
    (void)receiver;
    for (int i = 0; i < argc; i++) {
        size_t n;
        const char *s = JS_ToCStringLen(ctx, &n, argv[i]);
        if (!s) return JS_EXCEPTION;
        if (i) putchar(' ');
        fwrite(s, 1, n, stdout);
        JS_FreeCString(ctx, s);
    }
    putchar('\n');
    return JS_UNDEFINED;
}

// Ordered table shared by the writer and reader of this snapshot format.
static const void *const callbacks[] = {pause_call, print_call};
static const JSSnapshotHost host = {.natives = callbacks, .native_count = 2};

void dq_close(Machine *m) {
    if (m->ctx) {
        js_free(m->ctx, m->bytes);
        JS_FreeContext(m->ctx);
    }
    if (m->rt) JS_FreeRuntime(m->rt);
    free(m);
}

static int report(JSContext *ctx) {
    JSValue ex = JS_GetException(ctx);
    const char *text = JS_ToCString(ctx, ex);
    fprintf(stderr, "durable-js: %s\n", text ? text : "runtime error");
    if (text) JS_FreeCString(ctx, text);
    JS_FreeValue(ctx, ex);
    return -1;
}

Machine *dq_open(const uint8_t *data, size_t len, const uint8_t *delta, size_t delta_len) {
    Machine *m = calloc(1, sizeof(*m));
    if (!m) return NULL;
    m->rt = JS_NewRuntime();
    if (!m->rt) goto fail;
    if (len) {
        JSSnapshotResult result;
        char err[256] = {0};
        if (JS_ReadSnapshot(m->rt, data, len, delta_len ? delta : NULL, delta_len,
                            &host, &result, err, sizeof(err))) {
            fprintf(stderr, "durable-js: restore failed: %s\n", err);
            goto fail;
        }
        if (result.context_count == 1 && result.root_count == 0) {
            m->ctx = result.contexts[0];
        } else {
            for (int i = 0; i < result.root_count; i++)
                JS_FreeValueRT(m->rt, result.roots[i]);
            for (int i = 0; i < result.context_count; i++)
                JS_FreeContext(result.contexts[i]);
        }
        JS_FreeSnapshotResult(m->rt, &result);
        if (!m->ctx) goto fail;
    } else {
        JSContext *ctx = m->ctx = JS_NewContext(m->rt);
        if (!ctx) goto fail;
        JSValue global = JS_GetGlobalObject(ctx);
        int ok = JS_SetPropertyStr(ctx, global, "pause", JS_NewCFunction(ctx, pause_call, "pause", 0)) >= 0 &&
                 JS_SetPropertyStr(ctx, global, "print", JS_NewCFunction(ctx, print_call, "print", 1)) >= 0;
        JS_FreeValue(ctx, global);
        if (!ok) goto fail;
    }
    return m;
fail:
    dq_close(m);
    return NULL;
}

int dq_suspended(Machine *m) { return JS_IsSuspended(m->rt); }

static int on_interrupt(JSRuntime *rt, void *opaque) {
    Machine *m = opaque;
    if (JS_GetProgramBranchCount(m->ctx) >= m->branches)
        JS_RequestSuspend(rt);
    return 0;
}

void dq_slice(Machine *m, uint64_t branches) {
    m->branches = branches;
    JS_SetInterruptHandler(m->rt, on_interrupt, m);
}

static int finish(Machine *m, JSValue value) {
    if (JS_IsException(value)) return JS_IsSuspended(m->rt) ? 0 : report(m->ctx);
    JS_FreeValue(m->ctx, value);
    JSContext *ctx;
    int status;
    while ((status = JS_ExecutePendingJob(m->rt, &ctx)) > 0) {}
    return status < 0 ? report(ctx) : 0;
}

static int evaluate(Machine *m, const char *src, size_t len, int typescript, int repl) {
    // JS_Eval requires a trailing zero, including for a nonterminated Blood slice.
    char *copy = malloc(len + 1);
    if (!copy) return -1;
    if (len) memcpy(copy, src, len);
    copy[len] = 0;
    const char *filename = repl ? "<repl>" : (typescript ? "input.ts" : "input.js");
    JSValue value = JS_Eval(m->ctx, copy, len, filename,
                            JS_EVAL_TYPE_GLOBAL | (typescript ? JS_EVAL_FLAG_TYPESCRIPT : 0));
    free(copy);
    if (repl && !JS_IsException(value) && !JS_IsUndefined(value)) {
        JSValue printed = print_call(m->ctx, JS_UNDEFINED, 1, &value);
        JS_FreeValue(m->ctx, value);
        value = printed;
    }
    fflush(stdout);
    return finish(m, value);
}

int dq_eval(Machine *m, const char *src, size_t len, int typescript) {
    return evaluate(m, src, len, typescript, 0);
}

int dq_cell(Machine *m, const char *src, size_t len) {
    return evaluate(m, src, len, 1, 1);
}

int dq_resume(Machine *m, const char *value, size_t len, int supplied) {
    if (!supplied) return finish(m, JS_Resume(m->ctx));
    JSValue arg = JS_NewStringLen(m->ctx, len ? value : "", len);
    if (JS_IsException(arg)) return report(m->ctx);
    return finish(m, JS_ResumeWith(m->ctx, arg, 0));
}

size_t dq_snapshot(Machine *m, int make_base, int delta) {
    int flags = make_base ? JS_SNAPSHOT_BASE : delta ? JS_SNAPSHOT_DELTA : 0;
    m->bytes = JS_WriteSnapshot(m->ctx, &m->len, &host, NULL, 0, flags);
    if (!m->bytes) {
        report(m->ctx);
        return 0;
    }
    return m->len;
}

int dq_copy(Machine *m, uint8_t *out, size_t len) {
    if (!m->bytes || len != m->len) return -1;
    memcpy(out, m->bytes, len);
    js_free(m->ctx, m->bytes);
    m->bytes = NULL;
    m->len = 0;
    return 0;
}
