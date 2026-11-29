#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include "../private_file.h"

static mode_t mode_of(const char *path)
{
    struct stat st;
    assert(stat(path, &st) == 0);
    return st.st_mode & 0777;
}

int main(void)
{
    char dir[] = "/tmp/adam-private-file-XXXXXX";
    assert(mkdtemp(dir));
    char buf[256];

    /* A new file is created owner-only, whatever the umask. */
    umask(0);
    const char *p = adam_join_path(buf, sizeof(buf), dir, "/MUSIC_TOKEN");
    assert(p);
    FILE *fp = adam_open_private(p);
    assert(fp);
    fputs("secret", fp);
    fclose(fp);
    assert(mode_of(p) == 0600);

    /* A file an earlier version left at 0644 is brought down to 0600 and truncated. */
    assert(chmod(p, 0644) == 0);
    fp = adam_open_private(p);
    assert(fp);
    fputs("x", fp);
    fclose(fp);
    assert(mode_of(p) == 0600);
    fp = fopen(p, "r");
    assert(fp);
    char got[16] = {0};
    assert(fgets(got, sizeof(got), fp) && strcmp(got, "x") == 0);
    fclose(fp);

    /* A path that does not fit is refused, not truncated into a different one. */
    char small[16];
    assert(adam_join_path(small, sizeof(small), "/a/long/base/directory", "/MUSIC_TOKEN") == NULL);
    assert(adam_join_path(small, sizeof(small), "/tmp", "/x") != NULL);
    assert(strcmp(small, "/tmp/x") == 0);
    char exact[8];
    assert(adam_join_path(exact, sizeof(exact), "/abc", "/de") != NULL);   /* 7 chars + NUL */
    assert(adam_join_path(exact, sizeof(exact), "/abc", "/def") == NULL);  /* 8 chars needs 9 */
    assert(adam_join_path(buf, sizeof(buf), NULL, "/x") != NULL && strcmp(buf, "/x") == 0);

    /* An unwritable location reports failure instead of crashing. */
    assert(adam_open_private("/nonexistent-dir-adam/file") == NULL);

    unlink(p);
    rmdir(dir);
    puts("private file helper tests passed");
    return 0;
}
