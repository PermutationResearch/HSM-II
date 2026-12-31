// The Blood UI loop owns this endpoint. Only the shutdown wait runs away
// from the UI, and it captures the exact child pid rather than shared state.
#import <AppKit/AppKit.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static pid_t hsm_limits_pid;
static int hsm_limits_fd = -1;
static bool hsm_limits_warning;
static dispatch_group_t hsm_limits_exiting;

static bool hsm_limits_alive(void) {
    if (!hsm_limits_pid) return false;
    pid_t result;
    do { result = waitpid(hsm_limits_pid, NULL, WNOHANG); } while (result < 0 && errno == EINTR);
    if (result == 0) return true;
    close(hsm_limits_fd);
    hsm_limits_fd = -1;
    hsm_limits_pid = 0;
    hsm_limits_warning = true;
    return false;
}

static bool hsm_limits_start(void) {
    // Never overlap a replacement with an old supervisor resuming its children.
    if (hsm_limits_exiting) {
        if (dispatch_group_wait(hsm_limits_exiting, dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC))) return false;
        hsm_limits_exiting = nil;
    }
    NSURL *directory = NSBundle.mainBundle.executableURL.URLByResolvingSymlinksInPath.URLByDeletingLastPathComponent;
    NSURL *helper = [directory URLByAppendingPathComponent:@"bterm-limits"];
    const char *path = helper.fileSystemRepresentation;
    struct stat st;
    if (!path || getuid() == 0 || lstat(path, &st) || !S_ISREG(st.st_mode) || (st.st_mode & (S_ISUID | S_ISGID))) return false;

    int pair[2];
    if (socketpair(AF_UNIX, SOCK_DGRAM, 0, pair)) return false;
    struct timeval timeout = { .tv_usec = 100000 };
    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attr;
    pid_t child = 0;
    if (fcntl(pair[0], F_SETFD, FD_CLOEXEC) || fcntl(pair[1], F_SETFD, FD_CLOEXEC) ||
        setsockopt(pair[0], SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout) ||
        posix_spawn_file_actions_init(&actions)) goto done;
    if (!posix_spawnattr_init(&attr)) {
        char *argv[] = { "bterm-limits", NULL };
        char *env[] = { NULL };
        if (!posix_spawnattr_setflags(&attr, POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_RESETIDS) &&
            !posix_spawn_file_actions_adddup2(&actions, pair[1], STDIN_FILENO) &&
            !posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0) &&
            !posix_spawn_file_actions_adddup2(&actions, STDOUT_FILENO, STDERR_FILENO) &&
            !posix_spawn(&child, path, &actions, &attr, argv, env)) {
            hsm_limits_pid = child;
            hsm_limits_fd = pair[0];
        }
        posix_spawnattr_destroy(&attr);
    }
    posix_spawn_file_actions_destroy(&actions);
done:
    close(pair[1]);
    if (hsm_limits_fd < 0) close(pair[0]);
    return hsm_limits_fd >= 0;
}

uint32_t hsm_web_live_limits(const char *policy, uint64_t length) {
    if (length > 1600) return 0;
    bool stop = !length || (length == 3 && !memcmp(policy, "off", 3));
    if (!hsm_limits_alive()) {
        if (stop) return 1;
        if (!hsm_limits_start()) return 0;
    }
    if (stop) { policy = "off"; length = 3; }
    ssize_t sent;
    do { sent = send(hsm_limits_fd, policy, length, MSG_NOSIGNAL); } while (sent < 0 && errno == EINTR);
    if (sent != (ssize_t)length) {
        if (!stop) return 0;
        // A full socket must not leave a previous RAM policy running.
        if (!hsm_limits_alive()) return 1;
        if (kill(hsm_limits_pid, SIGTERM) && errno != ESRCH) return 0;
    }
    if (stop) {
        close(hsm_limits_fd);
        hsm_limits_fd = -1;
        pid_t child = hsm_limits_pid;
        hsm_limits_pid = 0;
        hsm_limits_exiting = dispatch_group_create();
        dispatch_group_async(hsm_limits_exiting, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
        });
    }
    return 1;
}

uint64_t hsm_web_live_limit_events(char *out, uint64_t room) {
    if (!room) return 0;
    bool active = hsm_limits_alive();
    if (hsm_limits_warning) {
        hsm_limits_warning = false;
        // Report an earlier death before a replacement's first status message.
        const char *warning = active
            ? "The previous resource supervisor stopped. Checking the replacement."
            : "The resource supervisor stopped. Live limits are no longer enforced.";
        uint64_t n = MIN(room, strlen(warning));
        memcpy(out, warning, n);
        return n;
    }
    if (active) {
        uint64_t n = 0;
        for (;;) {
            ssize_t got = recv(hsm_limits_fd, out, room, MSG_DONTWAIT);
            if (got < 0 && errno == EINTR) continue;
            if (got <= 0) break;
            n = (uint64_t)got;
        }
        if (n) return n;
    }
    return 0;
}

uint32_t hsm_web_confirm_limits(uint32_t ram) {
    if (!NSThread.isMainThread || !NSApp) return 0;
    NSAlert *alert = [NSAlert new];
    alert.alertStyle = ram ? NSAlertStyleCritical : NSAlertStyleWarning;
    alert.messageText = ram ? @"Enable live RAM limits?" : @"Enable live CPU limits?";
    alert.informativeText = ram
        ? @"If this tab exceeds its RAM budget, Blood ends the largest process in the tab. You could lose unsaved work. CPU limits briefly pause programs."
        : @"Blood briefly pauses programs in this tab to meet the CPU budget. This can interrupt time-sensitive work.";
    [alert addButtonWithTitle:@"Cancel"];
    [alert addButtonWithTitle:ram ? @"Allow process termination" : @"Allow brief pauses"];
    return [alert runModal] == NSAlertSecondButtonReturn;
}
