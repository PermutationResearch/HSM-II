// Keep Python and TLS imports off the path to the first request. Only the
// trusted relay starts in parallel. Exec the agent inside the guard's policy.
#include <CommonCrypto/CommonDigest.h>
#include <arpa/inet.h>
#include <err.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <mach-o/dyld.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include "policy.h"

static void check(int result, const char *action) {
    if (result < 0) err(1, "%s", action);
}

static void path(char *out, const char *base, const char *file) {
    if (snprintf(out, PATH_MAX, "%s/%s", base, file) >= PATH_MAX)
        errx(1, "Guard path too long");
}

static int matches(const char *file) {
    unsigned char data[16384], digest[CC_SHA256_DIGEST_LENGTH];
    char hex[2 * sizeof digest + 1];
    int fd = open(file, O_RDONLY | O_NOFOLLOW);
    check(fd, "open guard");
    ssize_t n = read(fd, data, sizeof data);
    close(fd);
    if (n <= 0 || n == sizeof data) return 0;
    CC_SHA256(data, (CC_LONG)n, digest);
    for (size_t i = 0; i < sizeof digest; i++) sprintf(hex + 2*i, "%02x", digest[i]);
    return !strcmp(hex, GUARD_HASH);
}

static void spawn_ok(int error) {
    if (error) {
        errno = error;
        err(1, "start relay");
    }
}

static void relay(const char *helper, char *session, int tcp, int shop, int issue, char *network) {
    char a[32], b[32], pid[32];
    snprintf(a, sizeof a, "%d", tcp);
    snprintf(b, sizeof b, "%d", shop);
    snprintf(pid, sizeof pid, "%d", getpid());
    char *args[] = {"/usr/bin/python3", "-I", "-S", (char *)helper, "serve", a, b, pid, session, network, NULL};
    // Accept only the operator kit at launch, never cache grants from a
    // command request or from the model. Keep the rest of the host env out.
    char *env[] = {"PATH=/usr/bin:/bin", NULL, NULL, NULL};
    if (issue) {
        const char *kit = getenv("AGENT_SHOP_ENV");
        const char *dirs = getenv("AGENT_SHOP_ALSO");
        if (asprintf(&env[1], "AGENT_SHOP_ENV=%s", kit ? kit : "{}") < 0 ||
            asprintf(&env[2], "AGENT_SHOP_ALSO=%s", dirs ? dirs : "") < 0)
            err(1, "prepare issue caches");
    }
    // Like the original guard, keep only the listener descriptors. No
    // caller pipes, terminal, keychain handles or application environment.
    posix_spawnattr_t attr;
    posix_spawn_file_actions_t files;
    pid_t child;
    spawn_ok(posix_spawnattr_init(&attr));
    spawn_ok(posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSID | POSIX_SPAWN_CLOEXEC_DEFAULT));
    spawn_ok(posix_spawn_file_actions_init(&files));
    for (int i = 0; i < 3; i++)
        spawn_ok(posix_spawn_file_actions_addopen(&files, i, "/dev/null", O_RDWR, 0));
    spawn_ok(posix_spawn_file_actions_addinherit_np(&files, tcp));
    spawn_ok(posix_spawn_file_actions_addinherit_np(&files, shop));
    spawn_ok(posix_spawn_file_actions_addchdir(&files, "/"));
    spawn_ok(posix_spawn(&child, args[0], &files, &attr, args, env));
    free(env[1]);
    free(env[2]);
    posix_spawn_file_actions_destroy(&files);
    posix_spawnattr_destroy(&attr);
    close(tcp);
    close(shop);
}

static void put(const char *key, const char *value) {
    check(setenv(key, value, 1), key);
}

int main(int argc, char **argv) {
    if (argc < 2 || (strcmp(argv[1], "blood-agent") && strcmp(argv[1], "code-agent")))
        errx(1, "Expected a managed Blood agent");
    char exe[PATH_MAX], base[PATH_MAX], guard[PATH_MAX], helper[PATH_MAX], session[PATH_MAX];
    char target[PATH_MAX], source[PATH_MAX], tag[PATH_MAX+4];
    uint32_t len = sizeof exe;
    if (_NSGetExecutablePath(exe, &len) || !realpath(exe, base)) err(1, "guard location");
    *strrchr(base, '/') = 0;
    path(guard, base, "guard.py");
    path(helper, base, "shop.py");
    path(session, base, "run/session-XXXXXXXX");
    path(target, base, "engine/");
    path(source, base, "originals/");
    strlcat(target, argv[1], sizeof target);
    strlcat(source, argv[1], sizeof source);
    struct stat src, dst;
    check(lstat(source, &src), "original agent");
    if (!S_ISREG(src.st_mode)) errx(1, "Invalid original agent");
    char **args = calloc(argc + 9, sizeof *args);
    if (!args) err(1, "arguments");
    // Delegate nested launches and image updates to the original guard.
    if (getenv("OMP_BLOOD_RUN") || !matches(guard) || lstat(target, &dst) ||
        !S_ISREG(dst.st_mode) || src.st_size != dst.st_size ||
        src.st_mtimespec.tv_sec != dst.st_mtimespec.tv_sec || src.st_mtimespec.tv_nsec != dst.st_mtimespec.tv_nsec) {
        args[0] = "/usr/bin/python3"; args[1] = "-I"; args[2] = guard;
        for (int i = 1; i < argc; i++) args[i+2] = argv[i];
        execv(args[0], args);
        err(1, "launch original guard");
    }
    if (!mkdtemp(session)) err(1, "guard session");
    int tcp = socket(AF_INET, SOCK_STREAM, 0);
    check(tcp, "relay socket");
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t size = sizeof addr;
    check(bind(tcp, (struct sockaddr *)&addr, size), "bind relay");
    check(listen(tcp, 64), "listen relay");
    check(getsockname(tcp, (struct sockaddr *)&addr, &size), "relay address");
    int shop = socket(AF_UNIX, SOCK_STREAM, 0);
    check(shop, "shop socket");
    // A relative name avoids macOS's short sockaddr_un path limit.
    int cwd = open(".", O_RDONLY | O_DIRECTORY);
    check(cwd, "working directory");
    check(chdir(session), "session directory");
    struct sockaddr_un local = {.sun_family = AF_UNIX, .sun_path = "shop"};
    check(bind(shop, (struct sockaddr *)&local, sizeof local), "bind shop");
    check(listen(shop, 16), "listen shop");
    check(fchdir(cwd), "restore working directory");
    close(cwd);
    char member[PATH_MAX], mark[PATH_MAX+8];
    path(member, session, "member");
    int marker = open(member, O_CREAT | O_EXCL | O_WRONLY, 0600);
    check(marker, "session marker");
    close(marker);
    snprintf(mark, sizeof mark, "MEMBER=%s", member);
    char *network = "";
    for (int i = 3; i < argc; i++) {
        if (!strcmp(argv[i], "--")) break;
        if (!strcmp(argv[i], "--network") && i + 1 < argc) network = argv[++i];
        else if (!strncmp(argv[i], "--network=", 10)) network = argv[i] + 10;
    }
    const char *mode = getenv("AGENT_PROJECT_MODE");
    int issue = argc > 2 && mode && !strcmp(mode, "isolated") &&
        (!strcmp(argv[2], "issue") || !strcmp(argv[2], "resume"));
    relay(helper, session, tcp, shop, issue, issue ? "none" : network);
    char proxy[64];
    snprintf(proxy, sizeof proxy, "http://127.0.0.1:%u", ntohs(addr.sin_port));
    put("HTTP_PROXY", proxy); put("HTTPS_PROXY", proxy); put("ALL_PROXY", proxy);
    put("http_proxy", proxy); put("https_proxy", proxy); put("all_proxy", proxy);
    put("NO_PROXY", "localhost,127.0.0.1,::1"); put("no_proxy", getenv("NO_PROXY"));
    put("NODE_USE_ENV_PROXY", "1"); put("OMP_BLOOD_RUN", session);
    put("PI_AUTO_QA", "0"); put("PI_AUTO_QA_PUSH", "0"); put("PI_PERF_SAMPLING", "0");
    put("OTEL_SDK_DISABLED", "true");
    if (snprintf(tag, sizeof tag, "TAG=%s/policy-marker", base) >= (int)sizeof tag)
        errx(1, "Guard path too long");
    args[0] = "/usr/bin/sandbox-exec"; args[1] = "-D"; args[2] = tag;
    args[3] = "-D"; args[4] = mark;
    args[5] = "-p"; args[6] = PROFILE; args[7] = target;
    for (int i = 2; i < argc; i++) args[i+6] = argv[i];
    execv(args[0], args);
    err(1, "apply privacy guard");
}
