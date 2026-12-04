/*
 * layout.c - prints sizeof/offsetof of the C struct the Rust drm-sys crate
 * must mirror. Built against the real header so it cannot drift:
 *
 *   cc -I drm -o /tmp/layout engine-rs/crates/drm-sys/tests/layout.c && /tmp/layout
 *   x86_64-w64-mingw32-gcc -I drm -o layout.exe engine-rs/crates/drm-sys/tests/layout.c   (Windows x64)
 *
 * struct drm_config comes from drm/drm_types.h (the struct drm_linux.c uses).
 * The Go cgo preamble (engine/core/drm/adamplay_backend.go:18-29) declares an
 * anonymous typedef with the same fields in the same order, so the layout is
 * identical.
 */
#include <stdio.h>
#include <stddef.h>
#include "drm_types.h"

#define OFF(f) printf("offsetof(drm_config, %-16s) = %zu\n", #f, offsetof(struct drm_config, f))

int main(void)
{
    printf("sizeof(void*)               = %zu\n", sizeof(void *));
    printf("sizeof(int)                 = %zu\n", sizeof(int));
    printf("sizeof(long)                = %zu\n", sizeof(long));
    printf("sizeof(unsigned)            = %zu\n", sizeof(unsigned));
    printf("sizeof(size_t)              = %zu\n", sizeof(size_t));
    printf("sizeof(struct drm_config)   = %zu\n", sizeof(struct drm_config));
    printf("alignof(struct drm_config)  = %zu\n", _Alignof(struct drm_config));
    OFF(base_directory);
    OFF(lib64_directory);
    OFF(username);
    OFF(password);
    OFF(device_info);
    OFF(offline_only);
    OFF(auth_callback);
    OFF(auth_user_data);
    OFF(state_callback);
    OFF(state_user_data);
    return 0;
}
