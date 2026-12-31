// Native Finder entry for the chat bundle only. Leave terminal launches alone.
// bterm chooses between reattachment, a saved layout and a fresh chat.
#include <err.h>
#include <sys/wait.h>
#include <fcntl.h>
#include <limits.h>
#include <mach-o/dyld.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static const char *value(const char *key, const char *fallback) {
    const char *v = getenv(key);
    return v && *v ? v : fallback;
}

static void join(char *out, const char *root, const char *child) {
    int n = snprintf(out, PATH_MAX, "%s/%s", root, child);
    if (n < 0 || n >= PATH_MAX) errx(1, "Blood Chat path is too long");
}

static void put(const char *key, const char *v) {
    if (setenv(key, v, 1)) err(1, "%s", key);
}

int main(int argc, char **argv) {
    char path[PATH_MAX], binary[PATH_MAX], base[PATH_MAX], config[PATH_MAX];
    uint32_t size = sizeof path;
    if (_NSGetExecutablePath(path, &size) || !realpath(path, binary)) errx(1, "Missing app location");
    *strrchr(binary, '/') = 0;
    join(path, binary, "bterm");
    const char *home = value("HOME", "");
    if (*home != '/') errx(1, "Missing home directory");
    // Optional private app profile. Never export XDG_CONFIG_HOME to a shell
    // or redirect the user's other terminal installations and CLI tools.
    char prefs[PATH_MAX];
    join(prefs, home, ".config/bterm/omp.toml");
    const int finder = argc == 1 || (argc == 2 && strncmp(argv[1], "-psn_", 5) == 0);
#ifdef BTERM_STANDALONE
    join(base, home, ".cache/bterm-cosmos");
    join(config, base, "terminal");
    put("HSM_TERM_DIR", value("HSM_TERM_DIR", config));
    join(config, base, "keep");
    put("HSM_KEEP_DIR", value("HSM_KEEP_DIR", config));
    if (finder && access(prefs, R_OK) == 0) {
        execl(path, path, "--config", prefs, (char *)NULL);
    } else {
        argv[0] = path;
        execv(path, argv);
    }
    err(1, "Blood Terminal cannot launch bterm");
#else
    join(base, home, ".cache/bterm-pr297-omp");
    const char *profile = value("BLOOD_CHAT_HOME", base);
    join(config, profile, "terminal");
    put("HSM_TERM_DIR", value("HSM_TERM_DIR", config));
    join(config, profile, "keep");
    put("HSM_KEEP_DIR", value("HSM_KEEP_DIR", config));
    join(config, home, ".local/bin/blood-agent");
    const char *agent = value("CODE_AGENT_BIN", config);
    if (*agent != '/' || access(agent, X_OK)) errx(1, "Blood Chat needs a guarded blood-agent");
    put("CODE_AGENT_BIN", agent);
    // Use this agent's private tool socket. Keep the user's other OMP settings.
    if (!getenv("OMP_BIN")) {
        join(config, binary, "../Resources/blood-omp.yml");
        const char *prior = value("PI_CONFIG_FILES", "");
        char files[2 * PATH_MAX];
        int n = snprintf(files, sizeof files, "%s%s%s", prior, *prior ? ":" : "", config);
        if (n < 0 || (size_t)n >= sizeof files) errx(1, "OMP settings path is too long");
        put("PI_CONFIG_FILES", files);
    }
    char bundled[PATH_MAX];
    join(bundled, binary, "luau");
    if (access(bundled, X_OK) == 0) {
        char *search = NULL;
        if (asprintf(&search, "%s:%s", binary, value("PATH", "/usr/bin:/bin")) < 0) err(1, "plugin path");
        put("PATH", search);
        free(search);
    }
    put("BTERM_CHAT_WINDOW", "1");
    put("BLOOD_OMP_OPTIMIZE", value("BLOOD_OMP_OPTIMIZE", "1"));
    put("BLOOD_OMP_TOOL_POLICY", value("BLOOD_OMP_TOOL_POLICY", "auto"));

    // Reconnect saved workers only to this profile. No user code runs in the launcher.
    if (finder || (argc > 1 && !strcmp(argv[1],"--headless"))) {
        char helper[PATH_MAX], schedules[PATH_MAX], socket[PATH_MAX];
        join(helper,binary,"../Resources/live/bridge.py");
        join(schedules,home,".local/state/bterm/schedules");
        join(socket,getenv("HSM_TERM_DIR"),"control.sock");
        if (!access(schedules,R_OK) && !access(helper,R_OK)) {
            pid_t child=fork();
            if (child==0) {
                if (fork()!=0) _exit(0);
                setsid();
                int nullfd=open("/dev/null",O_RDWR);
                if (nullfd<0) _exit(1);
                for (int fd=0;fd<3;fd++) dup2(nullfd,fd);
                execl("/usr/bin/python3","python3","-I",helper,path,value("HSM_TERM_SOCKET",socket),"restore",(char *)NULL);
                _exit(1);
            }
            if (child>0) waitpid(child,NULL,0);
        }
    }
    if (finder) {
        const char *dir = value("BLOOD_CHAT_PROJECT", home);
        struct stat st;
        if (dir[0] != '/' || stat(dir, &st) || !S_ISDIR(st.st_mode)) dir = home;
        if (access(prefs, R_OK) == 0) {
            execl(path, path, "--config", prefs, "--cols", "144", "--rows", "40", "--dir", dir, (char *)NULL);
            err(1, "Blood Chat cannot launch profile");
        }
        execl(path, path, "--cols", "144", "--rows", "40", "--dir", dir, (char *)NULL);
    } else {
        argv[0] = path;
        execv(path, argv);
    }
    err(1, "Blood Chat cannot launch bterm");
#endif
}
