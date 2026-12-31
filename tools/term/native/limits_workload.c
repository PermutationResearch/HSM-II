// macOS only. The parent samples itself and its unreaped children exclusively.
// No signals, shell commands, profile lookup, disk payloads or external pids.
#include <errno.h>
#include <libproc.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { FANOUT = 3, MIB = 1024 * 1024, PER_WORKER = 16 * MIB };

static uint64_t ms(void) {
    return clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) / 1000000;
}
static double cpu(const struct rusage *usage) {
    return usage->ru_utime.tv_sec + usage->ru_stime.tv_sec
        + (usage->ru_utime.tv_usec + usage->ru_stime.tv_usec) / 1e6;
}

static int worker(bool allocate, bool spin, uint64_t end) {
    uint64_t start = ms(), n = 0;
    volatile uint64_t seed = 1;
    const size_t page = (size_t)getpagesize();
    volatile unsigned char *arena = allocate ? malloc(PER_WORKER) : NULL;
    if (allocate && !arena) return 2;
    while (ms() < end) {
        // Commit 4 MiB every 160 ms, then hold for several sampling periods.
        if (allocate && n < PER_WORKER && ms() - start >= (n / (4 * MIB)) * 160) {
            const size_t target = n + 4 * MIB;
            for (; n < target; n += page) arena[n] = (unsigned char)(1 + (n / page) % 251);
        }
        if (spin) {
            for (unsigned i = 0; i < 32768; i++) seed = seed * 1664525 + 1013904223;
        } else {
            usleep(5000);
        }
    }
    free((void *)arena);
    return allocate && n != PER_WORKER ? 3 : 0;
}

struct sample {
    uint64_t rss, footprint, largest;
};
static bool include(struct sample *s, pid_t child) {
    struct rusage_info_v0 v = {0};
    if (proc_pid_rusage(child, RUSAGE_INFO_V0, (rusage_info_t *)&v) < 0) return false;
    s->rss += v.ri_resident_size;
    s->footprint += v.ri_phys_footprint;
    if (v.ri_phys_footprint > s->largest) s->largest = v.ri_phys_footprint;
    return true;
}

int main(int argc, char **argv) {
    const char *mode = argc == 2 ? argv[1] : "";
    bool churn = strcmp(mode, "short") == 0;
    bool allocate = !strcmp(mode, "memory") || !strcmp(mode, "mixed");
    bool spin = strcmp(mode, "memory") != 0;
    if (!churn && !allocate && strcmp(mode, "steady")) {
        fputs("Usage: workload steady|short|memory|mixed\n", stderr);
        return 64;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    const int batches = churn ? 24 : 1;
    const unsigned duration = churn ? 65 : (spin ? 2000 : 1250);
    const uint64_t start = ms();
    uint64_t last = start, peak = 0, largest = 0, rss = 0;
    int finished = 0, failed = 0, snapshots = 0, misses = 0;
    double children = 0;
    printf("{\"event\":\"start\",\"mode\":\"%s\",\"planned\":%d}\n", mode, batches * FANOUT);
    for (int batch = 0; batch < batches && !failed && ms() - start < 5000; batch++) {
        const uint64_t end = ms() + duration;
        pid_t active[FANOUT] = {0};
        int live = 0;
        for (int i = 0; i < FANOUT; i++) {
            pid_t pid = fork();
            if (!pid) _exit(worker(allocate, spin, end));
            if (pid < 0) { perror("fork"); failed++; break; }
            active[i] = pid;
            live++;
        }
        while (live) {
            struct sample s = {0};
            bool complete = include(&s, getpid());
            for (int i = 0; i < FANOUT; i++) {
                if (!active[i]) continue;
                int status = 0;
                struct rusage u = {0};
                pid_t result = wait4(active[i], &status, WNOHANG, &u);
                if (result < 0 && errno == EINTR) { complete = false; continue; }
                if (result == 0) {
                    // An unreaped child's PID cannot have been recycled.
                    if (!include(&s, active[i])) complete = false;
                    continue;
                }
                live--;
                active[i] = 0;
                if (result < 0) { perror("wait4"); failed++; continue; }
                finished++;
                children += cpu(&u);
                if (!WIFEXITED(status) || WEXITSTATUS(status)) {
                    failed++;
                    printf("{\"event\":\"worker_failure\",\"signal\":%d,\"exit\":%d}\n",
                        WIFSIGNALED(status) ? WTERMSIG(status) : 0,
                        WIFEXITED(status) ? WEXITSTATUS(status) : -1);
                }
            }
            if (live && complete) {
                snapshots++;
                if (s.footprint > peak) peak = s.footprint;
                if (s.rss > rss) rss = s.rss;
                if (s.largest > largest) largest = s.largest;
                uint64_t now = ms();
                if (now - last >= 100) {
                    printf("{\"event\":\"sample\",\"ms\":%llu,\"live\":%d,\"footprint_mib\":%.3f,\"rss_mib\":%.3f}\n",
                        now - start, live, s.footprint / (double)MIB, s.rss / (double)MIB);
                    last = now;
                }
            } else if (live) misses++;
            if (live) usleep(5000);
        }
    }
    const double seconds = (ms() - start) / 1000.0;
    struct rusage self = {0};
    if (getrusage(RUSAGE_SELF, &self)) { perror("getrusage"); return 1; }
    bool ok = !failed && finished == batches * FANOUT && snapshots > 0 && seconds > 0;
    printf("{\"event\":\"finish\",\"mode\":\"%s\",\"ok\":%s,\"finished\":%d,\"failed\":%d,"
           "\"elapsed_s\":%.3f,\"children_cpu_s\":%.5f,\"self_cpu_s\":%.5f,\"avg_cores\":%.4f,"
           "\"peak_footprint_mib\":%.3f,\"largest_task_mib\":%.3f,\"peak_rss_mib\":%.3f,"
           "\"samples\":%d,\"misses\":%d}\n",
           mode, ok ? "true" : "false", finished, failed, seconds, children, cpu(&self),
           seconds > 0 ? (children + cpu(&self)) / seconds : 0, peak / (double)MIB,
           largest / (double)MIB, rss / (double)MIB, snapshots, misses);
    return ok ? 0 : 1;
}
