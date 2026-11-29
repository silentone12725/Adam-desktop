/* Owner-only file writes and overflow-checked path joins for the session files the wrapper keeps in its base directory
 * (MUSIC_TOKEN, STOREFRONT_ID, drm-state). Header-only so tests/private_file_test.c can exercise them without Apple's
 * libraries. */
#ifndef ADAM_PRIVATE_FILE_H
#define ADAM_PRIVATE_FILE_H

#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

/* base + name in buf, or NULL when it does not fit: a truncated path would name a different file. */
static inline const char *adam_join_path(char *buf, size_t n, const char *base, const char *name)
{
    int w = snprintf(buf, n, "%s%s", base ? base : "", name);
    if (w < 0 || (size_t)w >= n) return NULL;
    return buf;
}

/* Opens path for writing, owner-only. A file an earlier version created with the default mode (0644) is brought down to
 * 0600 as well, so the session files stop being readable by other users. */
static inline FILE *adam_open_private(const char *path)
{
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return NULL;
#ifndef _WIN32
    if (fchmod(fd, 0600) != 0) perror("[!] adam_open_private: fchmod");
#endif
    FILE *fp = fdopen(fd, "w");
    if (!fp) close(fd);
    return fp;
}

#endif
