/* Standalone experiment, not production code. Run on a disposable local volume:
 * cc -std=c11 -Wall -Wextra -Werror tests/platform/macos_publication_probe.c
 *   -o /tmp/seiri-macos-probe && /tmp/seiri-macos-probe
 * Ordered substitutions model an adversary between a check and a syscall.
 * Results cover only the current kernel and filesystem, not crashes, ACLs,
 * root substitution, links, network volumes, or all possible primitives. */
#define _DARWIN_C_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

static void put(int dir, const char *name, const char *value) {
    int fd = openat(dir, name, O_CREAT | O_EXCL | O_RDWR, 0600);
    assert(fd >= 0);
    assert(write(fd, value, strlen(value)) == (ssize_t)strlen(value));
    assert(close(fd) == 0);
}

static void expect(int dir, const char *name, const char *value) {
    char buf[32] = {0};
    int fd = openat(dir, name, O_RDONLY);
    assert(fd >= 0);
    assert(read(fd, buf, sizeof(buf)) == (ssize_t)strlen(value));
    assert(memcmp(buf, value, strlen(value)) == 0);
    assert(close(fd) == 0);
}

int main(void) {
    char path[] = "/tmp/seiri-macos-probe-XXXXXX";
    assert(mkdtemp(path));
    int dir = open(path, O_RDONLY | O_DIRECTORY);
    assert(dir >= 0);

    /* EXCL guards destination absence, but the source is still a name. */
    put(dir, "source", "ours");
    int source = openat(dir, "source", O_RDONLY);
    assert(source >= 0);
    assert(renameat(dir, "source", dir, "held") == 0);
    put(dir, "source", "foreign");
    assert(renameatx_np(dir, "source", dir, "target", RENAME_EXCL) == 0);
    expect(dir, "target", "foreign");
    char buf[8] = {0};
    assert(read(source, buf, 4) == 4 && memcmp(buf, "ours", 4) == 0);
    assert(close(source) == 0);
    puts("EXCL: source substitution published the substituted entry");

    put(dir, "new", "new");
    assert(renameatx_np(dir, "new", dir, "target", RENAME_EXCL) == -1);
    assert(errno == EEXIST);
    expect(dir, "target", "foreign");
    expect(dir, "new", "new");
    puts("EXCL: existing destination remained unchanged");

    /* A checked destination can be swapped before a replacing rename. */
    assert(renameat(dir, "target", dir, "checked") == 0);
    put(dir, "target", "other");
    assert(renameat(dir, "new", dir, "target") == 0);
    expect(dir, "target", "new");
    expect(dir, "checked", "foreign");
    puts("rename: destination substitution was replaced");

    put(dir, "swap", "swap");
    assert(renameatx_np(dir, "swap", dir, "target", RENAME_SWAP) == 0);
    expect(dir, "swap", "new");
    expect(dir, "target", "swap");
    puts("SWAP: exchange operates on the entries present at syscall time");

    /* A retained handle does not make name-based cleanup target that file. */
    put(dir, "cleanup", "ours");
    int retained = openat(dir, "cleanup", O_RDONLY);
    assert(retained >= 0);
    assert(renameat(dir, "cleanup", dir, "saved") == 0);
    put(dir, "cleanup", "foreign");
    assert(unlinkat(dir, "cleanup", 0) == 0);
    expect(dir, "saved", "ours");
    assert(close(retained) == 0);
    puts("unlinkat: cleanup removed the substituted entry");

    /* flock is advisory; a prior shared writable mapping remains writable. */
    put(dir, "mapped", "original");
    int writer = openat(dir, "mapped", O_RDWR);
    assert(writer >= 0);
    void *map = mmap(NULL, 8, PROT_READ | PROT_WRITE, MAP_SHARED, writer, 0);
    assert(map != MAP_FAILED);
    int locked = openat(dir, "mapped", O_RDWR);
    assert(locked >= 0 && flock(locked, LOCK_EX | LOCK_NB) == 0);
    memcpy(map, "modified", 8);
    assert(msync(map, 8, MS_SYNC) == 0);
    expect(dir, "mapped", "modified");
    assert(munmap(map, 8) == 0);
    assert(close(writer) == 0 && close(locked) == 0);
    puts("flock: pre-existing shared writable mapping changed locked file");

    const char *names[] = {"held", "target", "checked", "swap", "saved", "mapped"};
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++)
        assert(unlinkat(dir, names[i], 0) == 0);
    assert(close(dir) == 0 && rmdir(path) == 0);
    return 0;
}
