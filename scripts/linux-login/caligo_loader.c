// Caligo Linux headed-login product loader (issue #42 / P2, derived from the
// issue #41 research shim). Clean-room in-memory redirect of QQ's
// resources/app/package.json "main" entry so the official Electron app starts
// through Caligo's login-loader.js. No official resource file is modified on
// disk; the loader chains the official main entry before loading the login
// agent into the same headed process. Absolute /opt loader paths are
// normalized to the relative form Electron resolves from resources/app.
//
// Build: gcc -shared -fPIC -O2 -o caligo_loader.so caligo_loader.c -ldl
// Use:   LD_PRELOAD=/opt/caligo/caligo_loader.so \
//          CALIGO_LOADER_MAIN=/opt/caligo/login-loader.js \
//          /opt/QQ/qq --no-sandbox

#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

static const char *PACKAGE_SUFFIX = "resources/app/package.json";
static const char *ORIG_MAIN = "\"main\": \"./application.asar/app_launcher/index.js\"";
static char g_modified[65536];
static int g_ready = 0;

static void log_line(const char *fmt, ...) {
    const char *dir = getenv("CALIGO_PROBE_DIR");
    if (!dir || !*dir) return;
    char path[1024];
    snprintf(path, sizeof(path), "%s/loader-shim.log", dir);
    FILE *(*real_fopen)(const char *, const char *) = dlsym(RTLD_NEXT, "fopen");
    if (!real_fopen) return;
    FILE *fp = real_fopen(path, "a");
    if (!fp) return;
    va_list ap;
    va_start(ap, fmt);
    vfprintf(fp, fmt, ap);
    va_end(ap);
    fputc('\n', fp);
    fclose(fp);
}

static int is_package(const char *path) {
    if (!path) return 0;
    size_t n = strlen(path), s = strlen(PACKAGE_SUFFIX);
    return n >= s && strcmp(path + n - s, PACKAGE_SUFFIX) == 0;
}

static const char *relative_main(const char *main_val, char *buffer, size_t capacity) {
    if (!main_val || main_val[0] != '/') return main_val;
    const char *app_prefix = "/opt/QQ/resources/app/";
    size_t app_len = strlen(app_prefix);
    if (strncmp(main_val, app_prefix, app_len) == 0 && main_val[app_len] != 0) {
        if (snprintf(buffer, capacity, "%s", main_val + app_len) < (int)capacity) return buffer;
    }
    const char *opt_prefix = "/opt/";
    size_t opt_len = strlen(opt_prefix);
    if (strncmp(main_val, opt_prefix, opt_len) == 0 && main_val[opt_len] != 0) {
        if (snprintf(buffer, capacity, "../../../%s", main_val + opt_len) < (int)capacity) return buffer;
    }
    return main_val;
}

static const char *modified_package(void) {
    if (g_ready) return g_modified;
    const char *pkg = getenv("CALIGO_QQ_PACKAGE_JSON");
    if (!pkg || !*pkg) pkg = "/opt/QQ/resources/app/package.json";
    FILE *(*real_fopen)(const char *, const char *) = dlsym(RTLD_NEXT, "fopen");
    if (!real_fopen) return NULL;
    FILE *fp = real_fopen(pkg, "r");
    if (!fp) { log_line("shim open package failed: %s %s", pkg, strerror(errno)); return NULL; }
    if (fseek(fp, 0, SEEK_END) != 0) { fclose(fp); return NULL; }
    long size = ftell(fp);
    if (size <= 0 || size > 60000) { fclose(fp); return NULL; }
    fseek(fp, 0, SEEK_SET);
    char *buf = (char *)malloc((size_t)size + 1);
    if (!buf) { fclose(fp); return NULL; }
    size_t got = fread(buf, 1, (size_t)size, fp);
    buf[got] = 0;
    fclose(fp);
    char *pos = strstr(buf, ORIG_MAIN);
    if (!pos) {
        log_line("shim main entry not found");
        free(buf);
        return NULL;
    }
    const char *main_val = getenv("CALIGO_LOADER_MAIN");
    if (!main_val || !*main_val) main_val = "../../../caligo/login-loader.js";
    char normalized_main[2048];
    main_val = relative_main(main_val, normalized_main, sizeof(normalized_main));
    char replacement[2048];
    snprintf(replacement, sizeof(replacement), "\"main\": \"%s\"", main_val);
    size_t prefix = (size_t)(pos - buf);
    size_t suffix = strlen(pos + strlen(ORIG_MAIN));
    size_t repl = strlen(replacement);
    if (prefix + repl + suffix + 1 > sizeof(g_modified)) { free(buf); return NULL; }
    memcpy(g_modified, buf, prefix);
    memcpy(g_modified + prefix, replacement, repl);
    memcpy(g_modified + prefix + repl, pos + strlen(ORIG_MAIN), suffix);
    g_modified[prefix + repl + suffix] = 0;
    free(buf);
    g_ready = 1;
    log_line("shim package rewritten main=%s", main_val);
    return g_modified;
}

static int make_memfd(const char *content) {
    int fd = (int)syscall(SYS_memfd_create, "caligo-package", 0);
    if (fd < 0) return -1;
    size_t len = strlen(content);
    if (write(fd, content, len) != (ssize_t)len || lseek(fd, 0, SEEK_SET) == -1) {
        close(fd);
        return -1;
    }
    return fd;
}

static int maybe_redirect(const char *path) {
    if (!is_package(path)) return -1;
    const char *content = modified_package();
    if (!content) return -1;
    log_line("shim intercept package.json %s", path);
    return make_memfd(content);
}

int open(const char *path, int flags, ...) {
    static int (*real_open)(const char *, int, ...) = NULL;
    if (!real_open) real_open = dlsym(RTLD_NEXT, "open");
    int fd = maybe_redirect(path);
    if (fd >= 0) return fd;
    va_list ap; va_start(ap, flags);
    int r;
    if (flags & O_CREAT) { int mode = va_arg(ap, int); r = real_open(path, flags, mode); }
    else r = real_open(path, flags);
    va_end(ap);
    return r;
}

int open64(const char *path, int flags, ...) {
    static int (*real_open)(const char *, int, ...) = NULL;
    if (!real_open) real_open = dlsym(RTLD_NEXT, "open64");
    int fd = maybe_redirect(path);
    if (fd >= 0) return fd;
    va_list ap; va_start(ap, flags);
    int r;
    if (flags & O_CREAT) { int mode = va_arg(ap, int); r = real_open(path, flags, mode); }
    else r = real_open(path, flags);
    va_end(ap);
    return r;
}

int openat(int dirfd, const char *path, int flags, ...) {
    static int (*real_openat)(int, const char *, int, ...) = NULL;
    if (!real_openat) real_openat = dlsym(RTLD_NEXT, "openat");
    if (path && path[0] == '/') {
        int fd = maybe_redirect(path);
        if (fd >= 0) return fd;
    }
    va_list ap; va_start(ap, flags);
    int r;
    if (flags & O_CREAT) { int mode = va_arg(ap, int); r = real_openat(dirfd, path, flags, mode); }
    else r = real_openat(dirfd, path, flags);
    va_end(ap);
    return r;
}

int openat64(int dirfd, const char *path, int flags, ...) {
    static int (*real_openat)(int, const char *, int, ...) = NULL;
    if (!real_openat) real_openat = dlsym(RTLD_NEXT, "openat64");
    if (path && path[0] == '/') {
        int fd = maybe_redirect(path);
        if (fd >= 0) return fd;
    }
    va_list ap; va_start(ap, flags);
    int r;
    if (flags & O_CREAT) { int mode = va_arg(ap, int); r = real_openat(dirfd, path, flags, mode); }
    else r = real_openat(dirfd, path, flags);
    va_end(ap);
    return r;
}

FILE *fopen(const char *path, const char *mode) {
    static FILE *(*real_fopen)(const char *, const char *) = NULL;
    if (!real_fopen) real_fopen = dlsym(RTLD_NEXT, "fopen");
    int fd = maybe_redirect(path);
    if (fd >= 0) return fdopen(fd, mode);
    return real_fopen(path, mode);
}

FILE *fopen64(const char *path, const char *mode) {
    static FILE *(*real_fopen)(const char *, const char *) = NULL;
    if (!real_fopen) real_fopen = dlsym(RTLD_NEXT, "fopen64");
    int fd = maybe_redirect(path);
    if (fd >= 0) return fdopen(fd, mode);
    return real_fopen(path, mode);
}
