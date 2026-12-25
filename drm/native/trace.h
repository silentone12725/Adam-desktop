/* Binary-level tracing of the DRM layer, on with ADAM_DRM_TRACE=1: which module and offset each call goes to, the bytes
 * a hook rewrites, each step of a sign-in and each request it makes. Never passwords, codes, tokens, headers or bodies;
 * URLs are cut at the query. */
#ifndef ADAM_TRACE_H
#define ADAM_TRACE_H

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static inline int adam_tracing(void)
{
    static int on = -1;
    if (on < 0) {
        const char *e = getenv("ADAM_DRM_TRACE");
        on = e && *e && strcmp(e, "0") != 0;
    }
    return on;
}

__attribute__((format(printf, 1, 2), unused)) static void adam_trace(const char *fmt, ...)
{
    if (!adam_tracing()) return;
    struct timespec t = {0};
    timespec_get(&t, TIME_UTC);
    char line[768];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(line, sizeof(line), fmt, ap);
    va_end(ap);
    fprintf(stderr, "[trace %02ld.%03ld] %s\n", (long)(t.tv_sec % 60), t.tv_nsec / 1000000L, line);
}

/* "label = 0x7f.. libfoo.so+0x1a2b", from the process's own memory map (Android libraries are not known to dladdr). */
__attribute__((unused)) static void adam_trace_addr(const char *label, const void *p)
{
    if (!adam_tracing()) return;
    FILE *maps = fopen("/proc/self/maps", "r");
    char line[512];
    while (maps && fgets(line, sizeof(line), maps)) {
        unsigned long long lo, hi, off;
        char perms[8], path[384] = "";
        if (sscanf(line, "%llx-%llx %7s %llx %*s %*s %383[^\n]", &lo, &hi, perms, &off, path) < 4) continue;
        if ((uintptr_t)p < lo || (uintptr_t)p >= hi) continue;
        const char *name = strrchr(path, '/');
        adam_trace("%s = %p %s+0x%llx %s", label, p, name ? name + 1 : (*path ? path : "[anonymous]"),
                   (unsigned long long)((uintptr_t)p - lo + off), perms);
        fclose(maps);
        return;
    }
    if (maps) fclose(maps);
    adam_trace("%s = %p", label, p);
}

/* The first bytes of a function, to compare before and after a hook. */
__attribute__((unused)) static void adam_trace_bytes(const char *label, const void *p, unsigned n)
{
    if (!adam_tracing() || !p) return;
    char hex[3 * 32 + 1] = "";
    for (unsigned i = 0; i < n && i < 32; i++) snprintf(hex + 3 * i, 4, "%02x ", ((const unsigned char *)p)[i]);
    adam_trace("%s: %s", label, hex);
}

/* What a reply to a sign-in says: every field name, and the value of the few that explain a refusal. Tokens and
 * account details are in the other values, which are never printed. */
__attribute__((unused)) static void adam_trace_reply(const char *data, size_t len)
{
    static const char *const SHOWN[] = {"failureType", "errorCode", "customerMessage", "errorMessage", "status", "jingleDocType", "m-allowed"};
    if (!adam_tracing() || len < 6 || len > 8192 || memcmp(data, "<?xml", 5) != 0) return;
    char body[8193], names[600] = "";
    memcpy(body, data, len);
    body[len] = '\0';
    for (const char *k = strstr(body, "<key>"); k; k = strstr(k, "<key>")) {
        k += 5;
        const char *end = strstr(k, "</key>");
        if (!end) break;
        int n = (int)(end - k > 60 ? 60 : end - k);
        size_t used = strlen(names);
        snprintf(names + used, sizeof(names) - used, " %.*s", n, k);
        for (unsigned i = 0; i < sizeof(SHOWN) / sizeof(*SHOWN); i++) {
            if ((size_t)n != strlen(SHOWN[i]) || memcmp(k, SHOWN[i], (size_t)n) != 0) continue;
            const char *v = end + 6 + strspn(end + 6, " \t\r\n");
            const char *open = strchr(v, '>');
            if (open && open[-1] != '/') adam_trace("reply %s = %.*s", SHOWN[i], (int)strcspn(open + 1, "<"), open + 1);
            else if (open) adam_trace("reply %s = %.*s", SHOWN[i], (int)(open + 1 - v), v);
        }
    }
    if (*names) adam_trace("reply fields:%s", names);
}

/* A URL without what follows "?" or "#", where keys and account details travel. */
__attribute__((unused)) static void adam_trace_url(const char *what, const char *url)
{
    if (!adam_tracing() || !url) return;
    size_t n = strcspn(url, "?#");
    adam_trace("%s %.*s%s", what, (int)(n > 600 ? 600 : n), url, url[n] ? "?…" : "");
}

#endif
