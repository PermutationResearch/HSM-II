/* Where there is no WebKit, as on the Linux machines that run the tests: a
 * stand-in that shows nothing. It writes down what it is told in the file
 * BTERM_WEB_LOG names, answers as a page would, and reports what a test puts in
 * the file BTERM_WEB_EVENTS names. Nothing is dropped on a window here. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MOST 256
static char *queue[MOST];
static int first, held;

static void report(const char *line) {
    if (held < MOST) queue[(first + held++) % MOST] = strdup(line);
}

/* Lines a test left to be reported. */
static void listen_to_test(void) {
    const char *path = getenv("BTERM_WEB_EVENTS");
    if (!path) return;
    FILE *f = fopen(path, "r");
    if (!f) return;
    static char line[65536];
    while (fgets(line, sizeof line, f)) {
        line[strcspn(line, "\n")] = 0;
        if (line[0]) report(line);
    }
    fclose(f);
    remove(path);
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
    } else if (!strcmp(verb, "ext") && one && two) {
        snprintf(out, sizeof out, "%llu\tresult\t%s\tok\tloaded", v, one);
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
    first = (first + 1) % MOST;
    held--;
    uint64_t n = strlen(line);
    if (n > room) n = room;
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
