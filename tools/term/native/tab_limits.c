// macOS sampled tab limits. Unprivileged and attached to the GUI by an
// inherited socket. No listener, pid files, install step or background service.
#include <errno.h>
#include <libproc.h>
#include <limits.h>
#include <mach/mach_time.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/proc.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

enum { PERIOD_MS = 20, MAX_ROOTS = 256, MAX_TASKS = 4096, RESUME_ATTEMPTS = 4 };
#ifndef LIMIT_GIB
#define LIMIT_GIB (1ULL << 30)
#endif
typedef struct {
    pid_t pid, parent;
    uint64_t birth;
} Identity;
typedef struct {
    Identity id;
    uint64_t footprint, cpu;
    bool stopped;
} Task;
typedef struct {
    int first, count;
    unsigned cpu, ram;
    uint64_t last_time, high_water, next_eviction;
    double debt;
    bool incomplete;
} Budget;
static Budget tabs[MAX_ROOTS];
static Identity roots[MAX_ROOTS], paused[MAX_TASKS];
static Task tasks[MAX_TASKS];
static int tab_count, paused_count;
static volatile sig_atomic_t done;
static double ns_per_tick;
static char keep_path[PROC_PIDPATHINFO_MAXSIZE];

static void finish(int signo) { (void)signo; done = 1; }
static void report(const char *s) { (void)send(0, s, strlen(s), MSG_DONTWAIT); }
static bool inspect(pid_t pid, Task *task) {
    struct proc_bsdinfo b;
    struct rusage_info_v1 r;
    if (pid <= 1 || pid == getpid() || pid == getppid() ||
        proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &b, sizeof b) != sizeof b) return false;
    if (b.pbi_status == SZOMB) { errno = ESRCH; return false; }
    if (b.pbi_uid != getuid() || b.pbi_ruid != getuid() ||
        proc_pid_rusage(pid, RUSAGE_INFO_V1, (rusage_info_t *)&r) != 0) return false;
    task->id = (Identity){pid, (pid_t)b.pbi_ppid, r.ri_proc_start_abstime};
    task->footprint = r.ri_phys_footprint;
    task->stopped = b.pbi_status == SSTOP;
    // Include reaped children so fast command loops still incur CPU time.
    task->cpu = r.ri_user_time + r.ri_system_time + r.ri_child_user_time + r.ri_child_system_time;
    return true;
}

static bool is_root(Identity id) {
    char path[PROC_PIDPATHINFO_MAXSIZE];
    return proc_pidpath(id.parent, path, sizeof path) > 0 && !strcmp(path, keep_path);
}

static bool may_signal(Identity id) {
    Task task;
    return inspect(id.pid, &task) && id.birth == task.id.birth &&
        id.parent == task.id.parent && !task.stopped && !done;
}

// Resume only identities we stopped, even if they were since reparented.
// A transient read or signal failure must not discard the entire paused set.
static bool release_all(void) {
    for (int attempt = 0; paused_count && attempt < RESUME_ATTEMPTS; ++attempt) {
        if (attempt) (void)nanosleep(&(struct timespec){ .tv_nsec = 2000000 }, NULL);
        int pending = 0;
        for (int i = 0; i < paused_count; ++i) {
            Identity id = paused[i];
            Task task;
            errno = 0;
            if (inspect(id.pid, &task)) {
                if (id.birth != task.id.birth || !kill(id.pid, SIGCONT)) continue;
            }
            if (errno != ESRCH) paused[pending++] = id;
        }
        paused_count = pending;
    }
    return paused_count == 0;
}

// Each line is one tab: CPU units, RAM GiB, then one or more Keep PTY
// roots. A malformed or stale replacement never leaves the old limit active.
static bool configure(char *packet) {
    int count = 0, n = 0;
    char *lines, *fields;
    tab_count = 0;
    for (char *line = strtok_r(packet, "\n", &lines); line; line = strtok_r(NULL, "\n", &lines)) {
        if (count >= MAX_ROOTS) return false;
        Budget tab = {.first = n};
        int col = 0;
        for (char *s = strtok_r(line, " ", &fields); s; s = strtok_r(NULL, " ", &fields)) {
            char *end;
            long v = strtol(s, &end, 10);
            if (*end || v < 0 || v > INT_MAX) return false;
            if (col == 0) tab.cpu = (unsigned)v;
            else if (col == 1) tab.ram = (unsigned)v;
            else {
                Task root;
                if (n >= MAX_ROOTS || !inspect((pid_t)v, &root) || !is_root(root.id)) return false;
                for (int i = 0; i < n; ++i) if (roots[i].pid == v) return false;
                roots[n++] = root.id;
                tab.count++;
            }
            ++col;
        }
        if (!tab.count || !(tab.cpu || tab.ram) || tab.cpu > 32 || tab.ram > 64) return false;
        tabs[count++] = tab;
    }
    tab_count = count;
    return count > 0;
}

static void sample(Budget *tab, uint64_t now) {
    int n = 0, largest = -1;
    bool missing = false;
    uint64_t ticks = 0, ram = 0;
    for (int i = 0; i < tab->count; ++i) {
        Identity id = roots[tab->first + i];
        Task root;
        if (!inspect(id.pid, &root) || id.birth != root.id.birth ||
            root.id.parent != id.parent || !is_root(root.id)) { missing = true; continue; }
        tasks[n++] = root;
    }
    for (int i = 0; i < n; ++i) {
        Task *t = &tasks[i];
        // Only tasks admitted by both identity and ancestry checks count.
        ticks += t->cpu;
        ram += t->footprint;
        if (largest < 0 || t->footprint > tasks[largest].footprint) largest = i;
        pid_t children[MAX_TASKS];
        int total = proc_listchildpids(t->id.pid, children, sizeof children);
        if (total < 0 || total == MAX_TASKS) missing = true;
        for (int j = 0; j < total && j < MAX_TASKS; ++j) {
            if (n >= MAX_TASKS) { missing = true; break; }
            if (inspect(children[j], &tasks[n]) && tasks[n].id.parent == t->id.pid) ++n;
        }
    }
    if (missing && !tab->incomplete) report("Live limit coverage incomplete. Check attached panes.");
    tab->incomplete = missing;
    if (tab->ram && ram > tab->ram * LIMIT_GIB && largest >= 0 && now >= tab->next_eviction) {
        Identity victim = tasks[largest].id;
        if (may_signal(victim) && kill(victim.pid, SIGKILL) == 0) {
            char message[150];
            snprintf(message, sizeof message, "RAM limit exceeded at %llu MiB. Ended largest process (PID %d).",
                     (unsigned long long)(ram >> 20), victim.pid);
            report(message);
        } else report("RAM limit exceeded. Could not end the largest process.");
        tab->next_eviction = now + 250000000ULL;
    }
    // Sum CPU across all panes. A short overshoot buys a proportionate
    // pause, with no accumulated credit while idle or long freeze after sleep.
    if (tab->cpu && tab->last_time) {
        double used = ticks > tab->high_water ? (ticks - tab->high_water) * ns_per_tick : 0;
        tab->debt += used / tab->cpu - (double)(now - tab->last_time);
        if (tab->debt < 0) tab->debt = 0;
        if (tab->debt > 500000000) tab->debt = 500000000;
        if (tab->debt >= PERIOD_MS * 500000) {
            for (int i = n - 1; i >= 0 && !done; --i) {
                Identity id = tasks[i].id;
                if (tasks[i].stopped || paused_count == MAX_TASKS || !may_signal(id)) continue;
                if (!kill(id.pid, SIGSTOP)) paused[paused_count++] = id;
            }
        }
    }
    if (ticks > tab->high_water) tab->high_water = ticks;
    tab->last_time = now;
}

int main(void) {
    pid_t gui = getppid();
    int type;
    socklen_t len = sizeof type;
    if (gui <= 1 || getsockopt(0, SOL_SOCKET, SO_TYPE, &type, &len) || type != SOCK_DGRAM ||
        proc_pidpath(getpid(), keep_path, sizeof keep_path) <= 0) return 2;
    char *slash = strrchr(keep_path, '/');
    if (!slash || (size_t)(slash - keep_path) + 6 > sizeof keep_path) return 2;
    strcpy(slash + 1, "keep");
    mach_timebase_info_data_t scale;
    if (mach_timebase_info(&scale) != KERN_SUCCESS) return 2;
    ns_per_tick = (double)scale.numer / scale.denom;
    signal(SIGTERM, finish);
    signal(SIGINT, finish);
    signal(SIGHUP, finish);
    signal(SIGPIPE, SIG_IGN);
    struct pollfd fd = {0, POLLIN, 0};
    while (!done && getppid() == gui) {
        int ready = poll(&fd, 1, PERIOD_MS);
        int poll_error = errno;
        // Stop applying limits if a pause could not be undone. Shutdown
        // makes one last bounded pass over only the unresolved identities.
        if (!release_all()) break;
        if (done || getppid() != gui || (fd.revents & (POLLERR | POLLHUP | POLLNVAL))) break;
        if (ready < 0) { if (poll_error == EINTR) continue; break; }
        if (ready) {
            char packet[1602];
            ssize_t got = recv(0, packet, sizeof packet - 1, 0);
            if (got <= 0 || got > 1600) break;
            packet[got] = 0;
            if (!strcmp(packet, "off")) break;
            if (!configure(packet)) { report("Live limits inactive. Cannot verify Keep process tree."); continue; }
            report("Live limits active");
        }
        uint64_t now = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        for (int i = 0; i < tab_count && !done; ++i) sample(&tabs[i], now);
    }
    if (!release_all()) {
        report("Live limits stopped. Could not resume all paused processes.");
        return 1;
    }
    return 0;
}

