/* Oracle for src/shim.rs: runs the real drm_linux.c on one directory and prints what it did.
 *   cc -I drm -o oracle crates/drm/tests/shim_oracle.c drm/drm_linux.c -lpthread && ./oracle <dir>
 * Output: "CB <n>" (RUNNING callbacks seen by drm_init), then "NULL" or "J" followed by the raw JSON bytes. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "drm_types.h"

int drm_init(const struct drm_config *cfg);
void drm_shutdown(void);
char *drm_get_account(void);

static int g_cb;
static void on_state(const char *name, void *ud)
{
    (void)ud;
    if (strcmp(name, "RUNNING") == 0)
        g_cb++;
}

int main(int argc, char **argv)
{
    struct drm_config cfg;
    memset(&cfg, 0, sizeof cfg);
    cfg.base_directory = argc > 1 ? argv[1] : "";
    cfg.state_callback = on_state;
    drm_init(&cfg);
    printf("CB %d\n", g_cb);
    char *j = drm_get_account();
    if (!j) {
        printf("NULL\n");
    } else {
        printf("J");
        fwrite(j, 1, strlen(j), stdout);
        printf("\n");
        free(j);
    }
    drm_shutdown();
    return 0;
}
