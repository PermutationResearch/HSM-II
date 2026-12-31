// A stand-in for the machine, so that the server and the guest's first program
// can be tried on Linux, where the Mac's framework is not. The "machine" is that
// program run as a plain process. It keeps nothing apart and saves no memory:
// use it only on a machine that is thrown away afterwards.
#define _GNU_SOURCE
#include <dirent.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <net/if.h>
#include <netinet/in.h>
#include <sys/ioctl.h>
// Declared here, as the headers may be read before _GNU_SOURCE is set.
extern int unshare(int);
#include <sys/socket.h>
#include <sys/un.h>
#include <poll.h>
#include <sys/wait.h>
#include <unistd.h>

#include "../native/linux_keeper.h"

size_t mv_guest(uint8_t *out, size_t cap) { (void)out, (void)cap; return 0; }

// A machine that a firmware starts: with MV_QEMU, a program that boots the disk
// in QEMU and connects the guest's line to a socket, so that a test goes through
// the real system; without, the guest program as its service would be.
static int in_qemu(const char *program, const char *disk) {
  struct sockaddr_un at = {.sun_family = AF_UNIX};
  snprintf(at.sun_path, sizeof at.sun_path, "/tmp/mvq.%d", (int)getpid());
  unlink(at.sun_path);
  int door = socket(AF_UNIX, SOCK_STREAM, 0);
  if (door < 0 || bind(door, (struct sockaddr *)&at, sizeof at) || listen(door, 1)) return -1;
  guest = fork();
  if (!guest) {
    setsid();
    execl(program, program, disk, at.sun_path, (char *)0);
    _exit(127);
  }
  struct pollfd w = {door, POLLIN, 0};
  int line = poll(&w, 1, 30000) == 1 ? accept(door, 0, 0) : -1;
  close(door);
  unlink(at.sun_path);
  if (line >= 0) fcntl(line, F_SETFD, FD_CLOEXEC);
  return line;
}

// The Linux stand-in runs a host process. Never run a caller's initrd here.
bool mv_agent_jail(const uint8_t *socket, size_t n, const uint8_t *profile, size_t m, uint32_t seconds) {
  return false;
}

int mv_start(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *shares, size_t shares_n,
             const uint8_t *disk, size_t disk_n, bool own_disk, const uint8_t *mac, size_t mac_n, uint32_t cpus, uint64_t memory_mib,
             const uint8_t *state, size_t state_n, uint8_t *mark, size_t mark_cap, uint64_t *mark_n,
             uint8_t *log, size_t log_cap, uint64_t *log_n, int32_t *line, bool balloon, const uint8_t *agent_args, size_t agent_args_n) {
  if (agent_args_n) return 1;
  // So that a test can see starts wait for one another.
  const char *slow = getenv("MV_START_MS");
  if (slow) usleep(atoi(slow) * 1000);
  const char *qemu = getenv("MV_QEMU");
  if (!kernel_n && qemu) {
    char path[PATH_MAX];
    if (!text_of(path, disk, disk_n) || (*line = in_qemu(qemu, path)) < 0) {
      *log_n = snprintf((char *)log, log_cap, "QEMU did not start");
      return 1;
    }
    if (mark_cap >= 1) *mark = 1, *mark_n = 1;
    return 0;
  }
  const char *program = getenv("MV_GUEST");
  int ends[2];
  if (!program || socketpair(AF_UNIX, SOCK_STREAM, 0, ends)) {
    *log_n = snprintf((char *)log, log_cap, "the stand-in needs MV_GUEST");
    return 1;
  }
  guest = fork();
  if (!guest) {
    setsid();
    dup2(ends[1], 3);
    closefrom(4);
    // Its own set of processes, so that what the guest does to all of them
    // stays inside.
    // And a machine without a network device has only the loopback one.
    if (unshare(0x20000000 /* CLONE_NEWPID */ | 0x00020000 /* CLONE_NEWNS */ | (mac_n ? 0 : 0x40000000 /* CLONE_NEWNET */))) _exit(126);
    if (!mac_n) {
      struct ifreq lo = {.ifr_name = "lo"};
      int s = socket(AF_INET, SOCK_DGRAM, 0);
      lo.ifr_flags = IFF_UP | IFF_RUNNING;
      if (s < 0 || ioctl(s, SIOCSIFFLAGS, &lo)) _exit(126);
      close(s);
    }
    pid_t first = fork();
    if (first) _exit(waitpid(first, 0, 0) < 0);
    mount(0, "/", 0, MS_REC | MS_PRIVATE, 0);
    mount("proc", "/proc", "proc", 0, 0);
    // Keep SDK test origin names on the server side of the DNS forwarder.
    const char *hosts = getenv("MV_GUEST_HOSTS");
    if (hosts && mount(hosts, "/etc/hosts", 0, MS_BIND, 0)) _exit(126);
    // What a guest keeps on its disk for itself is each machine's own.
    char layers[PATH_MAX];
    if (disk_n && snprintf(layers, sizeof layers, "%.*s.var", (int)disk_n, (const char *)disk) > 0) {
      mkdir(layers, 0700);
      mkdir("/var/lib/microvm", 0700);
      mount(layers, "/var/lib/microvm", 0, MS_BIND, 0);
    }
    execl(program, program, !kernel_n ? "service" : mac_n ? "net" : "", (char *)0);
    _exit(127);
  }
  // A machine takes seconds to go on: long enough for a second request to come.
  // MV_RESUME_MS is for what times a resume.
  const char *wake = getenv("MV_RESUME_MS");
  if (state_n) usleep((wake && *wake ? atoi(wake) : 1000) * 1000);
  close(ends[1]);
  fcntl(ends[0], F_SETFD, FD_CLOEXEC);
  if (!state_n && mark_cap >= 1) *mark = 1, *mark_n = 1;
  *line = ends[0];
  return guest < 0;
}

int mv_save(const uint8_t *path, size_t path_n, uint8_t *log, size_t log_cap, uint64_t *log_n) {
  char a[PATH_MAX];
  int fd = text_of(a, path, path_n) ? open(a, O_WRONLY | O_CREAT | O_TRUNC, 0600) : -1;
  bool ok = fd >= 0 && write(fd, "stand-in\n", 9) == 9;
  close(fd);
  if (!ok) *log_n = snprintf((char *)log, log_cap, "cannot write the state");
  return !ok;
}

// Each size asked for, on a line of the file a test names.
void mv_balloon(uint64_t mib) {
  const char *to = getenv("MV_BALLOON");
  int fd = to ? open(to, O_WRONLY | O_CREAT | O_APPEND, 0666) : -1;
  if (fd >= 0) { dprintf(fd, "%llu\n", (unsigned long long)mib); close(fd); }
}

// The shared folder of the given volumes is one of links: the guest program sees
// this machine's files, and takes a volume from there.
void mv_volumes(const uint8_t *list, size_t n) {
  char dir[64], link[PATH_MAX];
  snprintf(dir, sizeof dir, "/tmp/mvv.%d", (int)getpid());
  const char *at = getenv("MV_VOLUMES");
  if (!at) { mkdir(dir, 0755); setenv("MV_VOLUMES", dir, 1); at = dir; }
  DIR *d = opendir(at);
  for (struct dirent *e; d && (e = readdir(d)); )
    if (e->d_name[0] != '.' && snprintf(link, sizeof link, "%s/%s", at, e->d_name) > 0) unlink(link);
  if (d) closedir(d);
  for (size_t i = 0; i < n; ) {
    const char *name = (const char *)list + i + 1, *folder = name + strlen(name) + 1;
    if (snprintf(link, sizeof link, "%s/%s", at, name) > 0 && symlink(folder, link)) perror("volume");
    i += strlen(name) + strlen(folder) + 3;
  }
}

bool mv_go_on(void) { return true; }
