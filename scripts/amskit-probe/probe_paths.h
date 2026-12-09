#pragma once
#include <stdio.h>
#include <stdlib.h>

/* The checkout root: $ADAM_REPO, else ../.. (the probes are built and run from scripts/amskit-probe). */
static inline const char *probe_path(char *buf, size_t n, const char *rel)
{
    const char *root = getenv("ADAM_REPO");
    snprintf(buf, n, "%s/%s", root && *root ? root : "../..", rel);
    return buf;
}
