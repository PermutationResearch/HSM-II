/* Where there is no WebKit, as on the Linux machines that run the tests: a
 * stand-in that shows nothing. It writes down what it is told in the file
 * BTERM_WEB_LOG names, answers as a page would, and reports what a test puts in
 * the file BTERM_WEB_EVENTS names. Nothing is dropped on a window here. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define MOST 256
static char *queue[MOST];
static int first, held;

/* Blood reads the desktop settings files on Linux. */
uint32_t hsm_web_reduce_motion(void) { return 0; }
uint32_t hsm_web_appearance(void) { return 0; }

/* This platform has no native live supervisor or interactive consent UI. */
uint32_t hsm_web_live_limits(const char *policy, uint64_t length) {
    (void)policy;
    return length == 0;
}
uint64_t hsm_web_live_limit_events(char *out, uint64_t room) {
    (void)out;
    (void)room;
    return 0;
}
uint32_t hsm_web_confirm_limits(uint32_t ram) {
    (void)ram;
    return 0;
}

static void report(const char *line) {
    if (held < MOST) queue[(first + held++) % MOST] = strdup(line);
}

/* Lines a test left to be reported. */
static void listen_to_test(void) {
    const char *path = getenv("BTERM_WEB_EVENTS");
    if (!path) return;
    /* Taken away before it is read, so that the next one is not lost with it. */
    char taken[4096];
    snprintf(taken, sizeof taken, "%s.taken", path);
    if (rename(path, taken)) return;
    FILE *f = fopen(taken, "r");
    if (!f) return;
    static char line[65536]; /* a test's longest report */
    while (fgets(line, sizeof line, f)) {
        line[strcspn(line, "\n")] = 0;
        if (line[0]) report(line);
    }
    fclose(f);
    remove(taken);
}

static int secure_wanted;
static char menu_title[256];
static char menu_items[4096];

uint64_t hsm_web_state(char *into, uint64_t room) {
    char out[8192];
    int n = snprintf(out, sizeof out, "secure %s\nmenu bar %s\n", secure_wanted ? "wanted" : "off", menu_title[0] ? menu_title : "-");
    /* The menu's lines arrive as words, a backslash and an n between them. */
    for (const char *at = menu_items; *at;) {
        const char *end = strstr(at, "\\n");
        int len = end ? (int)(end - at) : (int)strlen(at);
        n += snprintf(out + n, sizeof out - n, "reopen %.*s\n", len, at);
        if (n >= (int)sizeof out) { n = sizeof out - 1; break; }
        at = end ? end + 2 : at + len;
    }
    /* A test hides the windows by making the file BTERM_HIDDEN names. */
    const char *hidden = getenv("BTERM_HIDDEN");
    if (hidden && !access(hidden, F_OK)) n += snprintf(out + n, sizeof out - n, "hidden\n");
    if ((uint64_t)n <= room) memcpy(into, out, n);
    return n;
}

void hsm_web_do(uint64_t view, const char *bytes, uint64_t len) {
    char *line = strndup(bytes, len);
    const char *log = getenv("BTERM_WEB_LOG");
    if (log) {
        FILE *f = fopen(log, "a");
        if (f) {
            fprintf(f, "%llu\t%s\n", (unsigned long long)view, line);
            fclose(f);
        }
    }
    char *save = line;
    char *verb = strsep(&save, "\t");
    char *one = save ? strsep(&save, "\t") : NULL;
    char *two = save;
    static char out[131072];
    unsigned long long v = view;
    if (!strcmp(verb, "secure")) secure_wanted = one && !strcmp(one, "1");
    if (!strcmp(verb, "status")) {
        snprintf(menu_title, sizeof menu_title, "%s", one ? one : "");
        snprintf(menu_items, sizeof menu_items, "%s", two ? two : "");
    }
    /* A page arrives at once, except one a test wants to keep waiting. */
    if ((!strcmp(verb, "tab") && two && *two && !strstr(two, "never-loads")) || !strcmp(verb, "back") || !strcmp(verb, "forward") || !strcmp(verb, "reload")) {
        snprintf(out, sizeof out, "%llu\tload\t0", v);
        report(out);
    }
    if (!strcmp(verb, "tab") && one && two && *two) {
        const char *web = strstr(two, "://") ? "" : "http://";
        snprintf(out, sizeof out, "%llu\ttitle\t%s\t%s%s\tTitle of %s", v, one, web, two, two);
        report(out);
    } else if (!strcmp(verb, "eval") && one && two) {
        snprintf(out, sizeof out, "%llu\tresult\t%s\tok\tran: %s", v, one, two);
        report(out);
    } else if (!strcmp(verb, "shot") && one && two) {
        FILE *f = fopen(two, "w");
        if (f) {
            fputs("stand-in picture", f);
            fclose(f);
        }
        snprintf(out, sizeof out, "%llu\tresult\t%s\t%s\t%s", v, one, f ? "ok" : "err", two);
        report(out);
    } else if ((!strcmp(verb, "pdf") || !strcmp(verb, "record")) && one && two) {
        FILE *f = fopen(two, "w");
        if (f) {
            fprintf(f, "stand-in %s", verb);
            fclose(f);
        }
        snprintf(out, sizeof out, "%llu\tresult\t%s\t%s\t%s", v, one, f ? "ok" : "err", two);
        report(out);
    } else if ((!strcmp(verb, "key") || !strcmp(verb, "mouse") || !strcmp(verb, "dialog") || !strcmp(verb, "unrecord") || !strcmp(verb, "inspect")) && one) {
        snprintf(out, sizeof out, "%llu\tresult\t%s\tok\t", v, one);
        report(out);
    } else if (!strcmp(verb, "ext") && one && two) {
        snprintf(out, sizeof out, "%llu\tresult\t%s\tok\tloaded", v, one);
        report(out);
    } else if (!strcmp(verb, "unext") && one && two) {
        snprintf(out, sizeof out, "%llu\tresult\t%s\tok\tremoved", v, one);
        report(out);
    } else if (!strcmp(verb, "find") && one) {
        snprintf(out, sizeof out, "%llu\tfound\t1", v);
        report(out);
    }
    free(line);
}

uint64_t hsm_web_take(char *into, uint64_t room) {
    listen_to_test();
    if (!held) return 0;
    char *line = queue[first];
    uint64_t n = strlen(line);
    if (n > room) return n; /* kept until there is room */
    first = (first + 1) % MOST;
    held--;
    memcpy(into, line, n);
    free(line);
    return n;
}

void hsm_web_place(uint64_t view, uint64_t host, uint64_t wake, double x, double y, double w, double h, uint32_t shown, uint32_t dark) {
    (void)view; (void)host; (void)wake; (void)x; (void)y; (void)w; (void)h; (void)shown; (void)dark;
}
uint32_t hsm_web_left(uint64_t view) { (void)view; return 0; }
uint32_t hsm_drop_watch(uint64_t host, uint64_t wake) { (void)host; (void)wake; return 0; }
uint64_t hsm_drop_take(uint64_t host, char *into, uint64_t room) { (void)host; (void)into; (void)room; return 0; }
uint32_t hsm_drop_menu(uint64_t host, double x, double y, uint32_t presentation, const char *bytes, uint64_t len) {
    (void)presentation; (void)host; (void)x; (void)y; (void)bytes; (void)len; return 0;
}
