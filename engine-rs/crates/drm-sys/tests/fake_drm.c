/* A stand-in for the five hybris_* symbols of libdrm_client, for the failure cases the real library cannot be made to
 * produce on demand. Behaviour is chosen by the base_dir argument of hybris_fairplay_init:
 *   "ok"          returns 0
 *   "fail:<text>" sets the last error to <text> and returns -1
 *   "auth:<n>"    calls auth_cb("2fa", buf, n, ud) from a NEW thread, waits for it, keeps the reply, returns 0
 * Test hooks (fake_*) expose what the calls saw.
 *   cc -shared -fPIC -o libfake_drm.so tests/fake_drm.c -lpthread */
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef void (*auth_cb_t)(const char *, char *, int, void *);

static int g_calls_init, g_calls_fp, g_calls_open, g_calls_dec;
static char g_err[256], g_user[512], g_pass[512], g_linker[512], g_reply[512];
static int g_have_user, g_have_pass, g_reply_size;
static unsigned long g_thread_differs;
static pthread_t g_main_thread;
static int g_slot;
static unsigned g_epoch = 7;

struct auth_job { auth_cb_t cb; void *ud; int n; };

static void *auth_thread(void *p)
{
    struct auth_job *j = p;
    char buf[512];
    memset(buf, 'Z', sizeof buf);
    g_thread_differs = !pthread_equal(pthread_self(), g_main_thread);
    j->cb("2fa", buf, j->n, j->ud);
    g_reply_size = j->n;
    memcpy(g_reply, buf, sizeof g_reply);
    return NULL;
}

void fake_bump_epoch(void) { g_epoch++; }
void fake_reset(void)
{
    g_epoch = 7;
    g_calls_init = g_calls_fp = g_calls_open = g_calls_dec = 0;
    g_err[0] = g_user[0] = g_pass[0] = g_linker[0] = g_reply[0] = 0;
    g_have_user = g_have_pass = 0;
}
int fake_calls_init(void) { return g_calls_init; }
int fake_calls_fp(void) { return g_calls_fp; }
int fake_calls_open(void) { return g_calls_open; }
const char *fake_linker(void) { return g_linker; }
int fake_have_user(void) { return g_have_user; }
int fake_have_pass(void) { return g_have_pass; }
const char *fake_user(void) { return g_user; }
const char *fake_pass(void) { return g_pass; }
const char *fake_reply(void) { return g_reply; }
unsigned long fake_reply_on_other_thread(void) { return g_thread_differs; }

int hybris_backend_init(const char *linker, const char *lib64, const char *core)
{
    (void)lib64; (void)core;
    g_calls_init++;
    strncpy(g_linker, linker ? linker : "", sizeof g_linker - 1);
    return 0;
}

int hybris_fairplay_init(const char *base, const char *dev, const char *lib64, const char *user, const char *pass,
                         auth_cb_t cb, void *ud)
{
    (void)dev; (void)lib64;
    g_calls_fp++;
    g_have_user = user != NULL;
    g_have_pass = pass != NULL;
    if (user) strncpy(g_user, user, sizeof g_user - 1);
    if (pass) strncpy(g_pass, pass, sizeof g_pass - 1);
    g_main_thread = pthread_self();
    /* A mode file in the base directory selects the behaviour when the argument itself does not. */
    char mode[256] = "";
    if (strchr(base, '/')) {
        char path[1024];
        snprintf(path, sizeof path, "%s/FAKE_MODE", base);
        FILE *f = fopen(path, "r");
        if (f) {
            size_t n = fread(mode, 1, sizeof mode - 1, f);
            mode[n] = 0;
            fclose(f);
        }
    }
    if (strncmp(mode, "sleep:", 6) == 0) usleep((useconds_t)atoi(mode + 6) * 1000);
    if (strncmp(mode, "fail:", 5) == 0) {
        strncpy(g_err, mode + 5, sizeof g_err - 1);
        return -1;
    }
    if (strncmp(mode, "auth", 4) == 0) {
        struct auth_job j = { cb, ud, 64 };
        pthread_t t;
        pthread_create(&t, NULL, auth_thread, &j);
        pthread_join(t, NULL);
    }
    if (strncmp(base, "fail:", 5) == 0) {
        strncpy(g_err, base + 5, sizeof g_err - 1);
        return -1;
    }
    if (strncmp(base, "failbytes", 9) == 0) {
        memcpy(g_err, "caf\xc3", 5); /* a multi-byte character cut in half */
        return -1;
    }
    if (strncmp(base, "auth:", 5) == 0) {
        struct auth_job j = { cb, ud, atoi(base + 5) };
        pthread_t t;
        pthread_create(&t, NULL, auth_thread, &j);
        pthread_join(t, NULL);
    }
    return 0;
}

const char *hybris_last_error(void) { return g_err; }

void *hybris_open_kd_ctx_from_uri(const char *adam, const char *uri, unsigned *epoch)
{
    (void)uri;
    g_calls_open++;
    if (epoch) *epoch = g_epoch;
    if (strcmp(adam, "none") == 0) return NULL;
    return &g_slot;
}

char *hybris_get_hls_url(const char *adam)
{
    if (strcmp(adam, "none") == 0) return NULL;
    char *u = malloc(64);
    snprintf(u, 64, "https://aod.itunes.apple.com/%s/master.m3u8", adam);
    return u;
}

int hybris_backend_decrypt(void *ctx, unsigned epoch, uint8_t *data, uint32_t len)
{
    g_calls_dec++;
    if (!ctx || !data) return -1;
    if (epoch != g_epoch) return -2;
    if (len == 5) usleep(300000); /* a call stuck inside the library */
    if (len == 3) return -5;
    for (uint32_t i = 0; i < (len & ~15u); i++) data[i] ^= 0xFF;
    return 0;
}
