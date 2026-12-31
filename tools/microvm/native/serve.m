// What the server needs of the system: a process for each connection, and file
// work inside one folder that never goes through a link.
#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <limits.h>
#include <errno.h>

#include "page.inc"

// One file built into the program, a part of the web page or a Python helper: its bytes and length.
size_t mv_page(int32_t which, uint8_t *out, size_t cap) {
  const unsigned char *all[] = {page_html, page_js, page_css, code_interpreter_Dockerfile, tls_py, mcp_gateway_b64, uefi_sh, desktop_Dockerfile, cuda_Dockerfile, gpu_check_py};
  size_t lengths[] = {page_html_len, page_js_len, page_css_len, code_interpreter_Dockerfile_len, tls_py_len, mcp_gateway_b64_len, uefi_sh_len, desktop_Dockerfile_len, cuda_Dockerfile_len, gpu_check_py_len};
  if (which < 0 || which >= (int32_t)(sizeof all / sizeof all[0]) || lengths[which] > cap) return 0;
  memcpy(out, all[which], lengths[which]);
  return lengths[which];
}

// Nothing of the frameworks is used in the new process, only plain calls and
// programs that are started anew.
int32_t mv_fork(void) {
  pid_t p = fork();
  if (!p) {
    signal(SIGCHLD, SIG_DFL);
    signal(SIGPIPE, SIG_IGN);
    signal(SIGTERM, SIG_DFL);
    signal(SIGINT, SIG_DFL);
  }
  return p;
}

// A new process and a line to it: `end` gets this side's end of the line in each
// of the two. As mv_fork, or below zero if there is no process.
int32_t mv_part(int32_t *end, size_t n) {
  int ends[2];
  if (!n || socketpair(AF_UNIX, SOCK_STREAM, 0, ends)) return -1;
  for (int i = 0; i < 2; i++) fcntl(ends[i], F_SETFD, FD_CLOEXEC);
  int32_t child = mv_fork();
  int mine = child ? 0 : 1;
  close(ends[!mine]);
  if (child < 0) { close(ends[0]); return -1; }
  end[0] = ends[mine];
  return child;
}

// Hands an open file over such a line, or with `fd` below zero the news that
// there is none.
void mv_give(int32_t line, int32_t fd) {
  char byte = fd < 0 ? 'n' : 'y';
  struct iovec one = {&byte, 1};
  union { struct cmsghdr head; char room[CMSG_SPACE(sizeof(int))]; } with = {0};
  struct msghdr m = {.msg_iov = &one, .msg_iovlen = 1};
  if (fd >= 0) {
    m.msg_control = with.room;
    m.msg_controllen = sizeof with.room;
    struct cmsghdr *h = CMSG_FIRSTHDR(&m);
    h->cmsg_level = SOL_SOCKET;
    h->cmsg_type = SCM_RIGHTS;
    h->cmsg_len = CMSG_LEN(sizeof fd);
    memcpy(CMSG_DATA(h), &fd, sizeof fd);
  }
  while (sendmsg(line, &m, 0) < 0 && errno == EINTR) {}
}

// The file that came over it, or -1.
int32_t mv_take(int32_t line) {
  char byte;
  struct iovec one = {&byte, 1};
  union { struct cmsghdr head; char room[CMSG_SPACE(sizeof(int))]; } with = {0};
  struct msghdr m = {.msg_iov = &one, .msg_iovlen = 1, .msg_control = with.room, .msg_controllen = sizeof with.room};
  ssize_t got;
  while ((got = recvmsg(line, &m, 0)) < 0 && errno == EINTR) {}
  struct cmsghdr *h = got == 1 ? CMSG_FIRSTHDR(&m) : NULL;
  if (!h || h->cmsg_level != SOL_SOCKET || h->cmsg_type != SCM_RIGHTS) return -1;
  int fd;
  memcpy(&fd, CMSG_DATA(h), sizeof fd);
  fcntl(fd, F_SETFD, FD_CLOEXEC);
#ifdef SO_NOSIGPIPE
  // One that is gone is an error to `mv_offer`, not a signal.
  int yes = 1;
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes);
#endif
  return fd;
}

#ifdef SO_NOSIGPIPE
enum { NO_SIGNAL = 0 };
#else
enum { NO_SIGNAL = MSG_NOSIGNAL };
#endif

// Sends what a connection takes at once: how much, or below zero when it is gone.
int64_t mv_offer(int32_t fd, const uint8_t *p, size_t n) {
  ssize_t k;
  while ((k = send(fd, p, n, MSG_DONTWAIT | NO_SIGNAL)) < 0 && errno == EINTR) {}
  if (k >= 0) return k;
  return errno == EAGAIN || errno == EWOULDBLOCK || errno == ENOBUFS ? 0 : -1;
}

// Ends a connection for good, also where another process still has it open.
void mv_hang_up(int32_t fd) {
  if (fd < 0) return;
  shutdown(fd, SHUT_RDWR);
  close(fd);
}

// Notes that the server was asked to stop, which it looks at between
// connections.
static volatile sig_atomic_t told_to_stop;
static void note_stop(int s) { told_to_stop = s; }
void mv_watch_stop(void) {
  signal(SIGTERM, note_stop);
  signal(SIGINT, note_stop);
}
int32_t mv_stopped(void) { return told_to_stop; }

// How many of those processes have ended since the last time.
uint32_t mv_reap(void) {
  uint32_t n = 0;
  while (waitpid(-1, NULL, WNOHANG) > 0) n++;
  return n;
}

// Programs started from here do not get this file.
void mv_keep(int32_t fd) { fcntl(fd, F_SETFD, FD_CLOEXEC); }

static bool text_of(char *to, const uint8_t *p, size_t n) {
  if (n >= PATH_MAX || memchr(p, 0, n)) return false;
  memcpy(to, p, n);
  to[n] = 0;
  return true;
}

// The folder of the last part of a path, opened without going through any link.
static int above(char *path, const char **name) {
  char *slash = strrchr(path, '/');
  if (!slash || !slash[1] || !strcmp(slash + 1, ".") || !strcmp(slash + 1, "..")) return -1;
  *slash = 0;
  *name = slash + 1;
  return open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW_ANY | O_CLOEXEC);
}

// Opens a file to read it, or with `write` to replace it. Below zero: the error.
int32_t mv_open(const uint8_t *path, size_t n, int32_t write) {
  char a[PATH_MAX];
  if (!text_of(a, path, n)) return -EINVAL;
  int fd = write ? open(a, O_WRONLY | O_CREAT | (write == 2 ? O_EXCL : O_TRUNC) | O_NOFOLLOW_ANY | O_CLOEXEC, 0644) : open(a, O_RDONLY | O_NOFOLLOW_ANY | O_NONBLOCK | O_CLOEXEC);
  if (fd < 0) return -errno;
  struct stat s;
  if (fstat(fd, &s) || !S_ISREG(s.st_mode)) { close(fd); return -EISDIR; }
  return fd;
}

static int remove_at(int dir, const char *name, int depth) {
  if (!unlinkat(dir, name, 0)) return 0;
  if (depth > 64) return ELOOP;
  int fd = openat(dir, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
  if (fd < 0) return errno;
  DIR *d = fdopendir(fd);
  if (!d) { close(fd); return errno; }
  int bad = 0;
  for (struct dirent *e; !bad && (e = readdir(d)); )
    if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) bad = remove_at(dirfd(d), e->d_name, depth + 1);
  closedir(d);
  if (bad) return bad;
  return unlinkat(dir, name, AT_REMOVEDIR) ? errno : 0;
}

// 0 makes a folder, 1 removes, with all in it, 2 sets the permissions to `mode`,
// 3 sets the owner to `mode` >> 32 and group to the rest. The error, or 0.
int32_t mv_change(int32_t what, const uint8_t *path, size_t n, uint64_t mode) {
  char a[PATH_MAX];
  const char *name;
  if (!text_of(a, path, n)) return EINVAL;
  int dir = above(a, &name);
  if (dir < 0) return errno ?: EINVAL;
  int bad = 0;
  if (what == 0) bad = mkdirat(dir, name, mode & 0777) ? errno : 0;
  else if (what == 1) bad = remove_at(dir, name, 0);
  else if (what == 2) bad = fchmodat(dir, name, mode & 0777, AT_SYMLINK_NOFOLLOW) ? errno : 0;
  else if (what == 3) bad = fchownat(dir, name, (uid_t)(mode >> 32), (gid_t)(uint32_t)mode, AT_SYMLINK_NOFOLLOW) ? errno : 0;
  close(dir);
  return bad;
}

static size_t record(char *to, size_t cap, const char *name, const struct stat *s) {
  char kind = S_ISDIR(s->st_mode) ? 'd' : S_ISLNK(s->st_mode) ? 'l' : 'f';
#ifdef __APPLE__
  const struct timespec *a = &s->st_atimespec, *m = &s->st_mtimespec, *c = &s->st_ctimespec;
#else
  const struct timespec *a = &s->st_atim, *m = &s->st_mtim, *c = &s->st_ctim;
#endif
  int k = snprintf(to, cap, "%c %llu %u %ld.%09ld %ld.%09ld %ld.%09ld %u %u %s", kind, (unsigned long long)s->st_size, s->st_mode & 07777,
                   (long)a->tv_sec, a->tv_nsec, (long)m->tv_sec, m->tv_nsec, (long)c->tv_sec, c->tv_nsec, s->st_uid, s->st_gid, name);
  return k < 0 || (size_t)k + 1 > cap ? 0 : (size_t)k + 1;
}

// About one path (`list` false) or what is in a folder: records that end in a
// zero byte. Their length, or below zero the error.
int64_t mv_look(const uint8_t *path, size_t n, int32_t list, uint8_t *out, size_t cap) {
  char a[PATH_MAX];
  if (!text_of(a, path, n)) return -EINVAL;
  struct stat s;
  if (!list) {
    const char *name;
    int dir = above(a, &name);
    if (dir < 0) return -(errno ?: EINVAL);
    int bad = fstatat(dir, name, &s, AT_SYMLINK_NOFOLLOW) ? errno : 0;
    close(dir);
    return bad ? -bad : (int64_t)record((char *)out, cap, name, &s);
  }
  int fd = open(a, O_RDONLY | O_DIRECTORY | O_NOFOLLOW_ANY | O_CLOEXEC);
  if (fd < 0) return -errno;
  DIR *d = fdopendir(fd);
  if (!d) { close(fd); return -EIO; }
  size_t at = 0;
  for (struct dirent *e; (e = readdir(d)); ) {
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..") || fstatat(dirfd(d), e->d_name, &s, AT_SYMLINK_NOFOLLOW)) continue;
    at += record((char *)out + at, cap - at, e->d_name, &s);
  }
  closedir(d);
  return (int64_t)at;
}

// Which home this process, and what it starts, keeps its things in.
void mv_home(const uint8_t *at, size_t at_n, const uint8_t *root, size_t root_n) {
  char a[PATH_MAX], r[PATH_MAX];
  if (!text_of(a, at, at_n) || !text_of(r, root, root_n)) _exit(1); // never another team's by mistake
  setenv("MICROVM_HOME", a, 1);
  setenv("MICROVM_ROOT", r, 1);
}
