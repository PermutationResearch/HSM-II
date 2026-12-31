// The first program of the guest. It mounts what the host shared and runs the
// commands the host sends, several at once, each on a channel of its own.
// Built without headers: the Mac has none for Linux, only Rust's musl library.
typedef unsigned long size_t;
typedef unsigned char byte;
extern int mkdir(const char *, unsigned), mount(const char *, const char *, const char *, unsigned long, const void *), umount2(const char *, int);
extern int open(const char *, int, ...), close(int), dup2(int, int), chroot(const char *), chdir(const char *), pipe2(int *, int), unlink(const char *);
extern int symlink(const char *, const char *), chmod(const char *, unsigned), lstat(const char *, void *), stat(const char *, void *), fchown(int, unsigned, unsigned);
extern long read(int, void *, size_t), write(int, const void *, size_t), readlink(const char *, char *, size_t);
extern int fork(void), getpid(void), setsid(void), setgroups(size_t, const unsigned *), setgid(unsigned), setuid(unsigned), execvp(const char *, char *const[]);
extern int waitpid(int, int *, int), kill(int, int), reboot(int), poll(void *, unsigned long, int), ioctl(int, int, ...), clock_settime(int, const long *), clock_gettime(int, long *);
extern int tcgetattr(int, void *), tcsetattr(int, int, const void *), atoi(const char *);
extern int listen(int, int), accept(int, void *, void *);
extern int socket(int, int, int), connect(int, const void *, unsigned), bind(int, const void *, unsigned), setsockopt(int, int, int, const void *, unsigned), shutdown(int, int);
extern long send(int, const void *, size_t, int);
extern long sendto(int, const void *, size_t, int, const void *, unsigned);
extern void cfmakeraw(void *), sync(void), _exit(int), *malloc(size_t), free(void *), *opendir(const char *), *readdir(void *), (*signal(int, void (*)(int)))(int);
extern void *memcpy(void *, const void *, size_t), *memset(void *, int, size_t);
extern size_t strlen(const char *);
extern int flock(int, int);
extern int strcmp(const char *, const char *), strncmp(const char *, const char *, size_t), closedir(void *);
extern int rmdir(const char *), link(const char *, const char *), mknod(const char *, unsigned, unsigned long), lchown(const char *, unsigned, unsigned), utimensat(int, const char *, const long *, int);
extern int statfs(const char *, void *), usleep(unsigned), rename(const char *, const char *), *__errno_location(void);
extern int inotify_init1(int), inotify_add_watch(int, const char *, unsigned);
extern long lseek(int, long, int), atol(const char *);
extern int ftruncate(int, long);
extern long llistxattr(const char *, char *, size_t), lgetxattr(const char *, const char *, void *, size_t);
extern int fsetxattr(int, const char *, const void *, size_t, int), lremovexattr(const char *, const char *);
extern int lsetxattr(const char *, const char *, const void *, size_t, int);
extern void *realloc(void *, size_t);
extern int getpagesize(void), swapon(const char *, int);
extern long sysconf(int);
extern int madvise(void *, size_t, int);
extern unsigned long strtoul(const char *, char **, int);
extern char *strchr(const char *, int);
extern char *strstr(const char *, const char *);
extern int access(const char *, int);
extern char *getenv(const char *);
extern char **environ;

enum { RDONLY = 0, WRONLY = 1, RDWR = 2, CREATE = 0100, EXCL = 0200, NOCTTY = 0400, NONBLOCK = 04000, CLOEXEC = 02000000 };
enum { MS_RDONLY = 1, MS_NOSUID = 2, MS_NODEV = 4, MS_REMOUNT = 32, MS_BIND = 4096, PHYS_PAGES = 85, KILL = 9, POWER_OFF = 0x4321fedc, IN = 1, OUT = 4 };

// Where struct stat keeps what we read of it.
#ifdef __x86_64__
enum { STAT_MODE = 24, STAT_UID = 28, STAT_GID = 32 };
#else
enum { STAT_MODE = 16, STAT_UID = 24, STAT_GID = 28 };
#endif

static char words[1 << 20];
static const char *root = "/";
static int line, has_net;
#ifdef STANDIN
static const char *test_volumes; // the stand-in for the shared folder of given volumes
#endif

static void say(int out, const char *text) { write(out, text, strlen(text)); }

_Noreturn static void end(void) {
#ifdef STANDIN
  _exit(0);
#endif
  sync();
  reboot(POWER_OFF);
  for (;;) waitpid(-1, 0, 0);
}

// The line -----------------------------------------------------------------------
// Both sides send a letter, a channel, a length in four bytes, and that many bytes.

static int whole(int fd, const char *p, size_t n) {
  while (n) { long k = write(fd, p, n); if (k <= 0) return 0; p += k; n -= k; }
  return 1;
}

static void tell(char kind, int channel, const void *body, unsigned n) {
  char head[6] = {kind, channel, n, n >> 8, n >> 16, n >> 24};
  whole(line, head, 6);
  whole(line, body, n);
}

static int fill(int fd, char *p, size_t n) {
  while (n) { long k = read(fd, p, n); if (k <= 0) return 0; p += k; n -= k; }
  return 1;
}

#include "zstd.h"

// For what goes wrong before any command could say so.
static void need(int failed, const char *what) {
  if (failed) { tell('f', 0, what, strlen(what)); end(); }
}

// Folders ------------------------------------------------------------------------

struct share { char tag[8]; const char *path; };
static struct share shares[17];
static int share_count;

static void folders_to(const char *path) { // makes the folders above a path, and itself
  char part[4096];
  size_t n = strlen(path);
  if (n >= sizeof part) return;
  for (size_t i = 0; i <= n; i++) {
    part[i] = path[i];
    if (i && (path[i] == '/' || !path[i])) { part[i] = 0; mkdir(part, 0755); part[i] = path[i]; }
  }
}

static int mount_shares(void) {
  for (int i = 0; i < share_count; i++) {
    folders_to(shares[i].path);
    if (mount(shares[i].tag, shares[i].path, "virtiofs", MS_NOSUID | MS_NODEV, 0)) return -1;
  }
  return 0;
}

static long put(const char *path, const char *text, size_t n);
static long read_file(const char *path, char *text, size_t cap);
static int snprintf(char *to, size_t cap, const char *f, ...);
// The programs that the host starts for someone are in two groups of their own,
// so that they can be frozen and this program goes on: `user`, and `ptys` for
// those at a terminal. Empty where the system has no such groups.
static char groups[200];
static void program_groups(const char *top) {
  char path[256];
  snprintf(path, sizeof path, "%s/user", top);
  struct { char s[256]; } there;
  if (mkdir(path, 0755) && stat(path, &there)) return;
  snprintf(path, sizeof path, "%s/ptys", top);
  if (mkdir(path, 0755) && stat(path, &there)) return;
  memcpy(groups, top, strlen(top) + 1);
}

static void system_folders(const char *at) {
  chdir(at);
  mkdir("proc", 0755); mkdir("sys", 0755); mkdir("dev", 0755); mkdir("tmp", 01777);
  mount("proc", "proc", "proc", MS_NOSUID | MS_NODEV, 0);
  mount("sysfs", "sys", "sysfs", MS_NOSUID | MS_NODEV | MS_RDONLY, 0);
  mount("devtmpfs", "dev", "devtmpfs", MS_NOSUID, 0);
  mkdir("dev/pts", 0755);
  mount("devpts", "dev/pts", "devpts", MS_NOSUID, "mode=620,ptmxmode=666");
  mount("tmpfs", "tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777");
  if (!mount("cgroup2", "sys/fs/cgroup", "cgroup2", MS_NOSUID | MS_NODEV, 0)) program_groups("/sys/fs/cgroup");
}

static long put(const char *path, const char *text, size_t n) {
  int f = open(path, WRONLY | CLOEXEC);
  long k = f < 0 ? -1 : write(f, text, n);
  close(f);
  return k;
}

// The Mac forgets the folders' open sessions when a machine is saved, so their
// devices are taken out and put back, and the folders mounted anew. A program
// that stayed in an old one has to open its files again.
static int folders_again(void) {
  char gone[32][10];
  int n = 0;
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_NOSUID | MS_NODEV, 0);
  for (int i = 0; i < 32; i++) {
    char name[10] = "virtio0";
    if (i < 10) name[6] = '0' + i; else { name[6] = '0' + i / 10; name[7] = '0' + i % 10; }
    if (put("/sys/bus/virtio/drivers/virtiofs/unbind", name, strlen(name)) > 0) memcpy(gone[n++], name, 10);
  }
  chdir("/");
  for (int i = share_count; i-- > 0; ) umount2(shares[i].path, 2);
  umount2("/run/microvm/volumes", 2);
  for (int i = 0; i < n; i++) put("/sys/bus/virtio/drivers/virtiofs/bind", gone[i], strlen(gone[i]));
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, 0);
  return mount_shares();
}

// A volume given while the machine runs. They all come in one shared folder,
// which holds only those given; each is then put where it is wanted.
static int failed(const char *what, const char *path);
static int snprintf(char *to, size_t cap, const char *f, ...);

static int given_volume(const char *place, const char *name, int read_only) {
  char from[4096];
#ifdef STANDIN
  const char *top = test_volumes;
  if (!top) return 1;
#else
  // The first word of a struct stat is the device the file is on.
  unsigned long here[32], above[32];
  const char *top = "/run/microvm/volumes";
  folders_to(top);
  if (stat(top, here) || stat("/run/microvm", above)) return failed("look at", top);
  if (here[0] == above[0] && mount("volumes", top, "virtiofs", MS_NOSUID | MS_NODEV, 0)) return failed("mount", top);
#endif
  if (snprintf(from, sizeof from, "%s/%s", top, name) >= (int)sizeof from) return 1;
  umount2(place, 2); // one from before the machine was saved
  folders_to(place);
  if (mount(from, place, 0, MS_BIND, 0)) return failed("mount", place);
  if (read_only && mount(0, place, 0, MS_REMOUNT | MS_BIND | MS_RDONLY | MS_NOSUID | MS_NODEV, 0)) return failed("mount", place);
  return 0;
}

// The network --------------------------------------------------------------------

struct request { char name[16]; union { byte raw[24]; struct { unsigned short family, port; byte ip[4]; } at; short flags; } u; };

static void bring_up(const char *name) {
  struct request r = {{0}};
  int s = socket(2, 2 | CLOEXEC, 0);
  memcpy(r.name, name, strlen(name));
  ioctl(s, 0x8913, &r);
  r.u.flags |= 1;
  ioctl(s, 0x8914, &r);
  close(s);
}

static void address(int s, const char *device, int what, const byte *ip) {
  struct request r = {{0}};
  memcpy(r.name, device, strlen(device));
  r.u.at.family = 2;
  memcpy(r.u.at.ip, ip, 4);
  ioctl(s, what, &r);
}

static void default_route(int s, const byte *gate) {
  struct { unsigned long pad; byte to[16], gate[16], mask[16]; unsigned short flags; short pad2; unsigned long pad3[4]; } way;
  memset(&way, 0, sizeof way);
  way.to[0] = way.gate[0] = way.mask[0] = 2;
  memcpy(way.gate + 4, gate, 4);
  way.flags = 3;
  ioctl(s, 0x890b, &way);
}

static const byte *option(const byte *m, int which) {
  for (int i = 240; i < 560 && m[i] != 255; i += m[i] ? m[i + 1] + 2 : 1) if (m[i] == which) return m + i + 2;
  return 0;
}

// Asks the Mac's network for an address (DHCP), as `what` 1 or 3 of its messages.
static int ask_address(int s, byte *mac, int what, const byte *mine, const byte *server, byte *answer) {
  static byte m[576];
  memset(m, 0, sizeof m);
  m[0] = 1; m[1] = 1; m[2] = 6;
  memcpy(m + 4, "bldm", 4);
  m[10] = 0x80; // answer to everybody: we have no address yet
  memcpy(m + 28, mac, 6);
  memcpy(m + 236, "\x63\x82\x53\x63\x35\x01", 6);
  m[242] = what;
  int n = 243;
  if (what == 3) {
    m[n++] = 50; m[n++] = 4; memcpy(m + n, mine, 4); n += 4;
    m[n++] = 54; m[n++] = 4; memcpy(m + n, server, 4); n += 4;
  }
  memcpy(m + n, "\x37\x03\x01\x03\x06\xff", 6);
  byte to[16] = {2, 0, 0, 67, 255, 255, 255, 255};
  for (int tries = 0; tries < 4; tries++) {
    sendto(s, m, 300, 0, to, 16);
    struct { int fd; short events, revents; } w = {s, IN, 0};
    while (poll(&w, 1, 700) > 0) {
      long got = read(s, answer, 576);
      const byte *is = got > 243 && answer[0] == 2 && !strncmp((char *)answer + 4, "bldm", 4) ? option(answer, 53) : 0;
      // An offer may come twice; only an answer to this question counts.
      if (is && is[0] == (what == 1 ? 2 : 5)) return 1;
    }
  }
  return 0;
}

static int text_of(char *to, const byte *ip) {
  int n = 0;
  for (int i = 0; i < 4; i++) {
    if (ip[i] > 99) to[n++] = '0' + ip[i] / 100;
    if (ip[i] > 9) to[n++] = '0' + ip[i] / 10 % 10;
    to[n++] = '0' + ip[i] % 10;
    to[n++] = i < 3 ? '.' : '\n';
  }
  return n;
}

static int join_network(void) {
  static byte offer[576], leave[576];
  struct request r = {"eth0"};
  bring_up("eth0");
  int s = socket(2, 2 | CLOEXEC, 0), yes = 1;
  ioctl(s, 0x8927, &r);
  byte mac[6];
  memcpy(mac, r.u.raw + 2, 6);
  setsockopt(s, 1, 6, &yes, 4);
  setsockopt(s, 1, 2, &yes, 4);
  setsockopt(s, 1, 25, "eth0", 5);
  byte me[16] = {2, 0, 0, 68};
  bind(s, me, 16);
  if (!ask_address(s, mac, 1, 0, 0, offer) || !option(offer, 54)) { close(s); return -1; }
  if (!ask_address(s, mac, 3, offer + 16, option(offer, 54), leave)) { close(s); return -1; }
  address(s, "eth0", 0x8916, leave + 16);
  if (option(leave, 1)) address(s, "eth0", 0x891c, option(leave, 1));
  if (option(leave, 3)) default_route(s, option(leave, 3));
  close(s);
  if (option(leave, 6)) {
    char text[40] = "nameserver ";
    int n = 11 + text_of(text + 11, option(leave, 6));
    mkdir("/etc", 0755);
    unlink("/etc/resolv.conf");
    int f = open("/etc/resolv.conf", WRONLY | CREATE | CLOEXEC, 0644);
    write(f, text, n);
    close(f);
  }
  return 0;
}

// After a pause or in a copy: other random numbers than the copies beside this
// one, the time of day, the folders, and an address of its own.
static const char *wake(const byte *body) {
#ifdef STANDIN
  return 0; // nothing here is ours to change
#endif
  struct { int bits, size; byte bytes[32]; } fresh = {256, 32, {0}};
  long now[2] = {0, 0};
  memcpy(fresh.bytes, body, 32);
  for (int i = 7; i >= 0; i--) now[0] = now[0] << 8 | body[32 + i];
  int r = open("/dev/urandom", RDWR | CLOEXEC);
  ioctl(r, 0x40085203, &fresh); // add to the kernel's store
  ioctl(r, 0x5207); // and use it at once
  close(r);
  clock_settime(0, now);
  if (folders_again()) return "cannot mount the folders again";
  if (has_net) {
    struct request q = {"eth0"};
    int s = socket(2, 2 | CLOEXEC, 0);
    ioctl(s, 0x8913, &q); q.u.flags &= ~1; ioctl(s, 0x8914, &q);
    q.u.at.family = 1; memcpy(q.u.raw + 2, body + 40, 6); ioctl(s, 0x8924, &q);
    close(s);
    if (join_network()) return "the network gives no address";
  }
  return 0;
}

// What we do ourselves, so that it works without any tools on the disk ------------

static void complain(const char *what, const char *path) { say(2, "microvm: cannot "); say(2, what); say(2, " "); say(2, path); say(2, "\n"); }

// A file or folder as a row of records: a letter, the permissions, the size, the
// length of the name, the name, the contents. The host checks the names.
static int give(char *path, size_t at, size_t from) {
  static char piece[65536];
  byte s[256];
  if (lstat(path, s)) { complain("read", path); return 1; }
  unsigned mode; memcpy(&mode, s + STAT_MODE, 4);
  unsigned long size; memcpy(&size, s + 48, 8);
  char kind = (mode & 0170000) == 0040000 ? 'd' : (mode & 0170000) == 0120000 ? 'l' : (mode & 0170000) == 0100000 ? 'f' : 0;
  if (!kind) return 0; // a socket or device is of no use elsewhere
  int f = -1;
  if (kind == 'd') size = 0;
  if (kind == 'l') { long n = readlink(path, piece, sizeof piece); size = n < 0 ? 0 : n; }
  if (kind == 'f' && (f = open(path, RDONLY | CLOEXEC)) < 0) { complain("read", path); return 1; }
  unsigned name = at > from ? at - from : 0;
  mode &= 07777;
  char head[15] = {kind, mode, mode >> 8, 0, 0};
  for (int i = 0; i < 8; i++) head[5 + i] = size >> (8 * i);
  head[13] = name; head[14] = name >> 8;
  if (!whole(1, head, 15) || !whole(1, path + from, name)) return 1;
  if (kind == 'l') return !whole(1, piece, size);
  if (kind == 'f') {
    // Exactly as much as was promised, even if the file changes meanwhile.
    while (size) {
      long n = read(f, piece, size < sizeof piece ? size : sizeof piece);
      if (n <= 0) { memset(piece, 0, sizeof piece); n = size < sizeof piece ? size : sizeof piece; }
      if (!whole(1, piece, n)) return 1;
      size -= n;
    }
    close(f);
    return 0;
  }
  int bad = 0;
  void *d = opendir(path);
  if (!d) { complain("read", path); return 1; }
  for (char *e; (e = readdir(d)); ) {
    char *entry = e + 19;
    if (!strcmp(entry, ".") || !strcmp(entry, "..")) continue;
    size_t n = strlen(entry);
    if (at + n + 2 >= 4096) { bad = 1; continue; }
    path[at] = '/';
    memcpy(path + at + 1, entry, n + 1);
    bad |= give(path, at + 1 + n, from);
    path[at] = 0;
  }
  closedir(d);
  return bad;
}

static int is_folder(const char *path) {
  byte s[256];
  unsigned mode;
  if (stat(path, s)) return 0;
  memcpy(&mode, s + STAT_MODE, 4);
  return (mode & 0170000) == 0040000;
}

// Users --------------------------------------------------------------------------

// The shell of the user last looked up with its home folder.
static char login_shell[200];

// A user by name or number, with ":group" if wanted, as the system on the disk
// knows them. Fills in the home folder where it is known.
static int look_up(const char *file, const char *name, size_t n, unsigned *id, unsigned *other, char *home) {
  static char text[1 << 17];
  int f = open(file, RDONLY | CLOEXEC);
  long have = 0, got;
  while (f >= 0 && (got = read(f, text + have, sizeof text - 1 - have)) > 0) have += got;
  close(f);
  text[have] = 0;
  int number = 1;
  for (size_t i = 0; i < n; i++) number &= name[i] >= '0' && name[i] <= '9';
  if (number) *id = *other = atoi(name);
  for (char *l = text; *l; ) {
    char *part[7] = {l};
    int parts = 1;
    char *e = l;
    for (; *e && *e != '\n'; e++) if (*e == ':' && parts < 7) { *e = 0; part[parts++] = e + 1; }
    int more = *e;
    *e = 0;
    if (parts > 2 && (number ? (unsigned)atoi(part[2]) == *id : strlen(l) == n && !strncmp(l, name, n))) {
      *id = atoi(part[2]);
      if (parts > 5) { *other = atoi(part[3]); if (home && strlen(part[5]) < 200) memcpy(home, part[5], strlen(part[5]) + 1); }
      if (home && parts > 6 && part[6][0] && strlen(part[6]) < sizeof login_shell) memcpy(login_shell, part[6], strlen(part[6]) + 1);
      return 1;
    }
    l = more ? e + 1 : e;
  }
  return number;
}

static int who_is(const char *name, unsigned *uid, unsigned *gid, char *home) {
  size_t n = 0;
  while (name[n] && name[n] != ':') n++;
  if (!strcmp(name, "root")) { *uid = *gid = 0; if (home) memcpy(home, "/root", 6); return 1; }
  unsigned none;
  if (!n || !look_up("/etc/passwd", name, n, uid, gid, home)) return 0;
  return !name[n] || look_up("/etc/group", name + n + 1, strlen(name + n + 1), gid, &none, 0);
}

// Layers of an image ---------------------------------------------------------------

static void tear_down(char *path, size_t n) { // a file, or a folder with all in it
  if (!unlink(path) || n > 4000) return;
  void *d = opendir(path);
  if (!d) return;
  for (char *e; (e = readdir(d)); ) {
    size_t k = strlen(e + 19);
    if (!strcmp(e + 19, ".") || !strcmp(e + 19, "..") || n + k + 2 > 4096) continue;
    path[n] = '/';
    memcpy(path + n + 1, e + 19, k + 1);
    tear_down(path, n + 1 + k);
    path[n] = 0;
  }
  closedir(d);
  rmdir(path);
}

static unsigned long number_of(const byte *b, int n) {
  unsigned long v = 0;
  if (b[0] & 128) { for (int i = 1; i < n; i++) v = v << 8 | b[i]; return v; }
  for (int i = 0; i < n && b[i]; i++) if (b[i] >= '0' && b[i] <= '7') v = v << 3 | (b[i] - '0');
  return v;
}

// The archive that is being unpacked: what comes in, or what that stands for if
// it is packed with zstd.
static struct zstd *packed;
static int archive(char *p, size_t n) {
  static const byte *piece;
  static size_t have;
  if (!packed) return fill(0, p, n);
  while (n) {
    if (!have) {
      long got = zstd_next(packed, &piece);
      if (got <= 0) return 0;
      have = got;
    }
    size_t k = n < have ? n : have;
    memcpy(p, piece, k);
    p += k; n -= k; piece += k; have -= k;
  }
  return 1;
}

static int skip(unsigned long n) {
  static char piece[65536];
  while (n) { size_t k = n < sizeof piece ? n : sizeof piece; if (!archive(piece, k)) return 0; n -= k; }
  return 1;
}

// What a layer is remembered by until all of it is read: texts one after another,
// each ended by a zero byte.
struct texts { char *at; size_t n, room; };

static int keep(struct texts *t, const void *bytes, size_t n) {
  if (t->n + n > t->room) {
    size_t room = (t->room + n) * 2;
    char *more = realloc(t->at, room);
    if (!more) return 0;
    t->at = more;
    t->room = room;
  }
  memcpy(t->at + t->n, bytes, n);
  t->n += n;
  return 1;
}

static int keep_text(struct texts *t, const char *text) { return keep(t, text, strlen(text) + 1); }

// Whether the layer made `path`, or something under it.
static int made_by(const struct texts *t, const char *path, size_t n) {
  for (size_t at = 0; at < t->n; at += strlen(t->at + at) + 1)
    if (!strncmp(t->at + at, path, n) && (!t->at[at + n] || t->at[at + n] == '/')) return 1;
  return 0;
}

// Takes away from the folder at `path` all that the layer did not make.
static void clear_lower(char *path, size_t n, const struct texts *made) {
  void *d = opendir(n ? path : "/");
  if (!d) return;
  for (char *e; (e = readdir(d)); ) {
    size_t k = strlen(e + 19);
    if (!strcmp(e + 19, ".") || !strcmp(e + 19, "..") || n + k + 2 > 4096) continue;
    path[n] = '/';
    memcpy(path + n + 1, e + 19, k + 1);
    if (!made_by(made, path, n + 1 + k)) tear_down(path, n + 1 + k);
    else if (is_folder(path)) clear_lower(path, n + 1 + k, made);
    path[n] = 0;
  }
  closedir(d);
}

// Unpacks a tar archive from the input into a folder, with owners, modes, times
// and attributes. A name that starts with ".wh." removes the rest of it, as
// layers of images do, and ".wh..wh..opq" all that was in its folder before this
// archive. Links on the disk are followed: all of this is the machine's own.
static int unpack(const char *to) {
  static char path[4200], linked[4200], name[4200], link_name[4200], pax[1 << 16], piece[65536];
  byte head[512];
  int long_name = 0, long_link = 0, bad = 0, blank = 0;
  unsigned long big = 0;
  int has_big = 0;
  // What a pax header says of the entry after it.
  long pax_uid = -1, pax_gid = -1, pax_time = -1;
  struct { const char *name, *value; size_t n; } attribute[32];
  int attributes = 0;
  struct texts made = {0, 0, 0}, emptied = {0, 0, 0}, folders = {0, 0, 0};
  size_t top = strlen(to);
  if (top > 100) return 1;
  if (top == 1) top = 0;
  memcpy(path, to, top); memcpy(linked, to, top);
  while (archive((char *)head, 512)) {
    if (!head[0]) { if (++blank == 2) { skip(1 << 30); break; } continue; }
    blank = 0;
    unsigned long size = has_big ? big : number_of(head + 124, 12), rest = (512 - size % 512) % 512;
    char kind = head[156];
    if (kind == 'L' || kind == 'K') {
      if (size > 4096) return 1;
      char *into = kind == 'L' ? name : link_name;
      if (!archive(into, size) || !skip(rest)) return 1;
      into[size] = 0;
      if (kind == 'L') long_name = 1; else long_link = 1;
      continue;
    }
    if (kind == 'x') {
      if (size >= sizeof pax || !archive(pax, size) || !skip(rest)) return 1;
      for (size_t at = 0; at < size; ) {
        size_t n = atoi(pax + at), k = at;
        if (!n || at + n > size) break;
        while (pax[k] != ' ') k++;
        k++;
        char *is = pax + k;
        size_t end = at + n - 1;
        pax[end] = 0;
        if (!strncmp(is, "path=", 5) && end - k < 4100) { memcpy(name, is + 5, end - k - 4); long_name = 1; }
        if (!strncmp(is, "linkpath=", 9) && end - k < 4100) { memcpy(link_name, is + 9, end - k - 8); long_link = 1; }
        if (!strncmp(is, "size=", 5)) { big = 0; for (char *c = is + 5; *c; c++) big = big * 10 + (*c - '0'); has_big = 1; }
        if (!strncmp(is, "uid=", 4)) pax_uid = atol(is + 4);
        if (!strncmp(is, "gid=", 4)) pax_gid = atol(is + 4);
        if (!strncmp(is, "mtime=", 6)) pax_time = atol(is + 6);
        if (!strncmp(is, "SCHILY.xattr.", 13) && attributes < 32) {
          char *value = is + 13;
          while (*value && *value != '=') value++;
          if (*value) {
            *value++ = 0;
            attribute[attributes].name = is + 13;
            attribute[attributes].value = value;
            attribute[attributes++].n = pax + end - value;
          }
        }
        at += n;
      }
      continue;
    }
    if (kind == 'g') { if (!skip(size + rest)) return 1; continue; }
    if (!long_name) {
      size_t n = 0;
      if (!strncmp((char *)head + 257, "ustar", 6) && !head[262] && head[345]) { while (n < 155 && head[345 + n]) { name[n] = head[345 + n]; n++; } name[n++] = '/'; }
      for (int i = 0; i < 100 && head[i]; i++) name[n++] = head[i];
      name[n] = 0;
    }
    if (!long_link) { int i = 0; for (; i < 100 && head[157 + i]; i++) link_name[i] = head[157 + i]; link_name[i] = 0; }
    long_name = long_link = has_big = 0;
    char *is = name;
    while (*is == '/' || (is[0] == '.' && is[1] == '/')) is++;
    if (is[0] == '.' && !is[1]) is++;
    size_t n = strlen(is);
    while (n && is[n - 1] == '/') is[--n] = 0;
    path[top] = '/';
    memcpy(path + top + 1, is, n + 1);
    size_t whole_n = n ? top + 1 + n : top ? top : 1, last = whole_n;
    path[whole_n] = 0;
    while (last && path[last - 1] != '/') last--;
    unsigned uid = pax_uid < 0 ? number_of(head + 108, 8) : (unsigned long)pax_uid, gid = pax_gid < 0 ? number_of(head + 116, 8) : (unsigned long)pax_gid, mode = number_of(head + 100, 8) & 07777;
    long changed = pax_time < 0 ? (long)number_of(head + 136, 12) : pax_time;
    int noted = attributes;
    pax_uid = pax_gid = pax_time = -1;
    attributes = 0;
    if (kind == '1' || kind == '2') size = rest = 0;
    // Where the data that follows belongs: all of it at the start, or for GNU's
    // sparse files in parts, which are listed in the header and in blocks after it.
    static unsigned long parts[4096][2];
    int count = 1;
    unsigned long full = 0;
    parts[0][0] = 0; parts[0][1] = size;
    if (kind == 'S') {
      static byte block[512];
      const byte *map = head + 386;
      full = number_of(head + 483, 12);
      count = 0;
      for (int n = 4, more = head[482]; ; map = block, n = 21, more = block[504]) {
        for (int i = 0; i < n && map[i * 24]; i++, count++) {
          if (count == 4096) return 1;
          parts[count][0] = number_of(map + i * 24, 12);
          parts[count][1] = number_of(map + i * 24 + 12, 12);
        }
        if (!more) break;
        if (!archive((char *)block, 512)) return 1;
      }
    }
    if (!strncmp(path + last, ".wh.", 4)) {
      if (!strcmp(path + last, ".wh..wh..opq")) {
        path[last - 1] = 0;
        if (!keep_text(&emptied, path)) return 1;
      } else {
        for (size_t i = last; i <= whole_n - 4; i++) path[i] = path[i + 4];
        tear_down(path, whole_n - 4);
      }
      if (!skip(size + rest)) return 1;
      continue;
    }
    if (last > 1) { path[last - 1] = 0; if (!is_folder(path)) folders_to(path); path[last - 1] = '/'; }
    int f = -1, failed = 0;
    if (kind == '5') failed = !is_folder(path) && (tear_down(path, whole_n), mkdir(path, 0700));
    else if (whole_n > top + 1) {
      tear_down(path, whole_n);
      if (kind == '2') failed = symlink(link_name, path);
      else if (kind == '1') {
        char *l = link_name;
        while (*l == '/' || (l[0] == '.' && l[1] == '/')) l++;
        linked[top] = '/';
        memcpy(linked + top + 1, l, strlen(l) + 1);
        failed = link(linked, path);
      } else if (kind == '3' || kind == '4' || kind == '6') {
        unsigned long a = number_of(head + 329, 8), b = number_of(head + 337, 8);
        failed = mknod(path, mode | (kind == '3' ? 0020000 : kind == '4' ? 0060000 : 0010000), (b & 255) | a << 8 | (b & ~255ul) << 12);
      } else failed = (f = open(path, WRONLY | CREATE | EXCL | CLOEXEC, 0600)) < 0;
    }
    if (failed) { complain("make", path); bad = 1; }
    for (int i = 0; i < count; i++) {
      if (f >= 0 && kind == 'S') lseek(f, parts[i][0], 0);
      for (unsigned long left = parts[i][1]; left; ) {
        size_t part = left < sizeof piece ? left : sizeof piece;
        if (!archive(piece, part)) return 1;
        if (f >= 0 && !whole(f, piece, part)) { complain("write", path); close(f); return 1; }
        left -= part;
      }
    }
    if (f >= 0 && kind == 'S' && ftruncate(f, full)) { complain("write", path); bad = 1; }
    close(f);
    if (!skip(rest)) return 1;
    if (failed) continue;
    if (!keep_text(&made, path)) return 1;
    if (kind == '1') continue; // a hard link has what its other name has
    lchown(path, uid, gid);
    if (kind != '2') chmod(path, mode); // after the owner, which clears setuid
    for (int i = 0; i < noted; i++) // and after it too, which clears capabilities
      // A name or a file system that takes none such (95, EOPNOTSUPP) is passed
      // over: every archive of a Mac's tar names com.apple.provenance.
      if (lsetxattr(path, attribute[i].name, attribute[i].value, attribute[i].n, 0) && *__errno_location() != 95) {
        complain("set an attribute of", path);
        bad = 1;
      }
    long when[4] = {changed, 0, changed, 0};
    // A folder's time is set when nothing more is put in it.
    if (kind == '5') { if (!keep(&folders, &changed, sizeof changed) || !keep_text(&folders, path)) return 1; }
    else utimensat(-100, path, when, 0x100);
  }
  for (size_t at = 0; at < emptied.n; at += strlen(emptied.at + at) + 1) {
    size_t n = strlen(emptied.at + at);
    memcpy(path, emptied.at + at, n + 1);
    clear_lower(path, n, &made);
  }
  for (size_t at = 0; at < folders.n; ) {
    long when[4] = {0, 0, 0, 0};
    memcpy(&when[0], folders.at + at, sizeof(long));
    when[2] = when[0];
    at += sizeof(long);
    utimensat(-100, folders.at + at, when, 0x100);
    at += strlen(folders.at + at) + 1;
  }
  free(made.at); free(emptied.at); free(folders.at);
  return bad;
}

static int unpack_archive(const char *to, int zstd) {
  if (zstd) {
    packed = malloc(sizeof *packed);
    if (!packed) return 1;
    memset(packed, 0, sizeof *packed);
  }
  int bad = unpack(to);
  if (packed && packed->why) { complain("unpack zstd:", packed->why); bad = 1; }
  return bad;
}

// Files from the host: into TO/NAME if TO is a folder or ends in a slash, else to
// exactly TO. With `contents` that is so for files only, and what is in a folder
// goes to TO. `owner` is for all of them, or empty for whoever runs this.
static int take(const char *to, const char *name, const char *owner, int contents) {
  unsigned uid = 0, gid = 0;
  if (owner[0] && !who_is(owner, &uid, &gid, 0)) { complain("find the user", owner); return 1; }
  static char path[8192], piece[65536];
  size_t top = strlen(to);
  if (top > 4000 || strlen(name) > 255) return 1;
  memcpy(path, to, top + 1);
  int bad = 0, placed = 0, into = is_folder(to) || to[top - 1] == '/';
  while (top && path[top - 1] == '/') path[--top] = 0;
  for (byte head[15]; fill(0, (char *)head, 15); ) {
    unsigned long size = 0;
    for (int i = 7; i >= 0; i--) size = size << 8 | head[5 + i];
    unsigned mode = head[1] | head[2] << 8, n = head[13] | head[14] << 8;
    if (!placed++) {
      if (into && !(contents && head[0] == 'd')) { path[top++] = '/'; memcpy(path + top, name, strlen(name) + 1); top += strlen(name); }
      size_t up = top;
      while (up && path[up - 1] != '/') up--;
      if (up > 1) { path[up - 1] = 0; folders_to(path); path[up - 1] = '/'; }
    }
    if (n > 4000 || !fill(0, path + top, n)) return 1;
    path[top + n] = 0;
    if (!path[0]) { path[0] = '/'; path[1] = 0; }
    int f = -1;
    if (head[0] == 'd') { if (mkdir(path, mode | 0700) && !is_folder(path)) { complain("make", path); bad = 1; } else if (owner[0]) lchown(path, uid, gid); continue; }
    unlink(path);
    if (head[0] == 'f' && (f = open(path, WRONLY | CREATE | EXCL | CLOEXEC, mode)) < 0) { complain("write", path); bad = 1; }
    if (head[0] == 'l' && size < sizeof piece) {
      if (!fill(0, piece, size)) return 1;
      piece[size] = 0;
      if (symlink(piece, path)) { complain("write", path); bad = 1; } else if (owner[0]) lchown(path, uid, gid);
      continue;
    }
    while (size) {
      unsigned long part = size < sizeof piece ? size : sizeof piece;
      if (!fill(0, piece, part)) return 1;
      if (f >= 0 && !whole(f, piece, part)) { complain("write", path); close(f); f = -1; bad = 1; }
      size -= part;
    }
    if (f >= 0) { if (owner[0]) lchown(path, uid, gid); chmod(path, mode); close(f); }
  }
  return bad;
}

// Small pieces go out at once, not when the last one has been taken.
static void at_once(int s) { int yes = 1; setsockopt(s, 6, 1, &yes, 4); }

// Joins the channel to a port of the guest.
static int join_port(int port, int tell) {
  static char piece[65536];
  byte to[16] = {2, 0, port >> 8, port, 127, 0, 0, 1};
  int s = socket(2, 1 | CLOEXEC, 0);
  if (connect(s, to, 16)) { say(2, "microvm: nothing listens on that port\n"); return 1; }
  at_once(s);
  if (tell) say(2, "microvm: joined\n");
  struct { int fd; short events, revents; } w[2] = {{0, IN, 0}, {s, IN, 0}};
  while (w[1].fd >= 0) {
    if (poll(w, 2, -1) <= 0) continue;
    if (w[0].revents) { long n = read(0, piece, sizeof piece); if (n <= 0) { shutdown(s, 1); w[0].fd = -1; } else if (!whole(s, piece, n)) w[0].fd = -1; }
    if (w[1].revents) { long n = read(s, piece, sizeof piece); if (n <= 0) w[1].fd = -1; else if (!whole(1, piece, n)) return 1; }
  }
  return 0;
}

// The way out of a machine that has network rules: programs connect to the proxy
// at 127.0.0.1:3128, and each connection goes to the host over our input and
// output, as a letter, a number, a length, and the bytes. The host decides.
static void put_piece(char kind, int id, const char *body, int n) {
  static char all[5 + 65536];
  all[0] = kind, all[1] = id, all[2] = id >> 8, all[3] = n, all[4] = n >> 8;
  memcpy(all + 5, body, n);
  whole(1, all, 5 + n);
}

// A program that ignores the proxy variables goes by the routes instead. They
// lead to a device of ours (tun), where its packets are given other addresses
// and handed back, so that the kernel's own TCP ends at a listener here; name
// lookups are taken from there too. The host decides as it does for the proxy.
// The addresses are of a block that is kept for tests and used by no one.
static const byte OURS[4] = {198, 18, 0, 1}, THEIRS[4] = {198, 18, 0, 2};
enum { TAKEN = 3129, FIRST_PORT = 20000, KEPT = 4096, ASKING = 64 };
enum { DATAGRAMS = 128, MOST_DATAGRAM = 32768 };
// Where each connection was going: at its number, the program's port and the
// address and port it asked for.
static struct { byte to[4]; unsigned short from, port; } went[KEPT];
static struct { byte from[4], to[4]; unsigned short port; } asked[ASKING];

static int same(const byte *a, const byte *b) { return a[0] == b[0] && a[1] == b[1] && a[2] == b[2] && a[3] == b[3]; }

// The same for what is not a connection: UDP and pings, at their number the
// program's port (a ping's: its identifier) and where it goes (a ping: port 0).
static struct { byte to[4]; unsigned short from, port; } loose[DATAGRAMS];

static int loose_at(const byte *to, unsigned from, unsigned port) {
  static int newest;
  for (int at = 0; at < DATAGRAMS; at++)
    if (loose[at].from == from && loose[at].port == port && same(loose[at].to, to)) return at;
  newest = (newest + 1) % DATAGRAMS;
  loose[newest].from = from, loose[newest].port = port, memcpy(loose[newest].to, to, 4);
  return newest;
}

static unsigned short checked(const byte *p, int n, unsigned long sum) {
  for (int i = 0; i + 1 < n; i += 2) sum += p[i] << 8 | p[i + 1];
  if (n & 1) sum += p[n - 1] << 8;
  while (sum >> 16) sum = (sum & 0xffff) + (sum >> 16);
  return ~sum;
}

static void store(byte *at, unsigned v) { at[0] = v >> 8, at[1] = v; }

static void ip_sum(byte *p) {
  store(p + 10, 0);
  store(p + 10, checked(p, (p[0] & 15) * 4, 0));
}


// One packet from the device: a lookup goes to the host, and TCP is turned
// round with other addresses.
static void packet(int tun, byte *p, int n) {
  static int newest;
  if (n < 28 || p[0] >> 4 != 4) return;
  int head = (p[0] & 15) * 4;
  byte *t = p + head;
  unsigned from = t[0] << 8 | t[1], to = t[2] << 8 | t[3];
  if (p[9] == 17 && to == 53 && n > head + 8) {
    static int slot;
    slot = (slot + 1) % ASKING;
    memcpy(asked[slot].from, p + 12, 4), memcpy(asked[slot].to, p + 16, 4), asked[slot].port = from;
    put_piece('q', slot + 1, (char *)t + 8, n - head - 8);
    return;
  }
  static byte out[6 + 65536];
  if (p[9] == 17 && n >= head + 8) {
    memcpy(out, p + 16, 4), store(out + 4, to), memcpy(out + 6, t + 8, n - head - 8);
    if (n - head - 8 <= MOST_DATAGRAM) put_piece('u', loose_at(p + 16, from, to) + 1, (char *)out, 6 + n - head - 8);
    return;
  }
  if (p[9] == 1 && n >= head + 8 && t[0] == 8) { // a ping
    memcpy(out, p + 16, 4), memcpy(out + 4, t, n - head);
    if (n - head <= MOST_DATAGRAM) put_piece('i', loose_at(p + 16, t[4] << 8 | t[5], 0) + 1, (char *)out, 4 + n - head);
    return;
  }
  if (p[9] != 6 || n < head + 20) return;
  if (from == TAKEN && same(p + 16, THEIRS)) { // our listener answers
    unsigned at = to - FIRST_PORT;
    if (at >= KEPT) return;
    memcpy(p + 12, went[at].to, 4), memcpy(p + 16, OURS, 4);
    store(t, went[at].port), store(t + 2, went[at].from);
  } else {
    int at = 0;
    while (at < KEPT && !(went[at].from == from && went[at].port == to && same(went[at].to, p + 16))) at++;
    if (at == KEPT) {
      if (!(t[13] & 2)) return; // not the start of a connection
      at = newest = (newest + 1) % KEPT;
      went[at].from = from, went[at].port = to, memcpy(went[at].to, p + 16, 4);
    }
    memcpy(p + 12, THEIRS, 4), memcpy(p + 16, OURS, 4);
    store(t, FIRST_PORT + at), store(t + 2, TAKEN);
  }
  ip_sum(p);
  int size = n - head;
  unsigned long sum = 6 + size;
  for (int i = 12; i < 20; i += 2) sum += p[i] << 8 | p[i + 1];
  store(t + 16, 0);
  store(t + 16, checked(t, size, sum));
  whole(tun, (char *)p, n);
}

// The host's answer to a lookup, as a packet from where it was asked.
static void looked_up(int tun, int slot, const char *answer, int n) {
  static byte p[28 + 4096];
  if (slot < 0 || slot >= ASKING || n > 4096) return;
  memset(p, 0, 28);
  p[0] = 0x45, p[8] = 64, p[9] = 17;
  store(p + 2, 28 + n);
  memcpy(p + 12, asked[slot].to, 4), memcpy(p + 16, asked[slot].from, 4);
  store(p + 20, 53), store(p + 22, asked[slot].port), store(p + 24, 8 + n); // no checksum
  memcpy(p + 28, answer, n);
  ip_sum(p);
  whole(tun, (char *)p, 28 + n);
}

// What came back for UDP or a ping, as a packet from where it went.
static void came_back(int tun, int udp, int slot, const char *data, int n) {
  static byte p[28 + MOST_DATAGRAM];
  if (slot < 0 || slot >= DATAGRAMS || n > MOST_DATAGRAM || (!udp && n < 8)) return;
  int head = udp ? 28 : 20;
  memset(p, 0, head);
  p[0] = 0x45, p[8] = 64, p[9] = udp ? 17 : 1;
  store(p + 2, head + n);
  memcpy(p + 12, loose[slot].to, 4), memcpy(p + 16, OURS, 4);
  memcpy(p + head, data, n);
  if (udp) store(p + 20, loose[slot].port), store(p + 22, loose[slot].from), store(p + 24, 8 + n); // no checksum
  else {
    store(p + 24, loose[slot].from); // the identifier the program chose
    store(p + 22, 0), store(p + 22, checked(p + 20, n, 0));
  }
  ip_sum(p);
  whole(tun, (char *)p, head + n);
}

// Names are looked up at the device's far side.
static void name_server(void) {
  static const char text[] = "nameserver 198.18.0.2\n";
  mkdir("/etc", 0755);
#ifdef STANDIN
  const char *at = "/tmp/microvm-resolv.conf"; // the file of this computer stays
#else
  const char *at = "/etc/resolv.conf";
  unlink(at);
#endif
  int f = open(at, WRONLY | CREATE | CLOEXEC, 0644);
  write(f, text, sizeof text - 1);
  close(f);
#ifdef STANDIN
  mount(at, "/etc/resolv.conf", 0, 4096 /* bind */, 0);
#endif
}

// The device and its listener, or -1 for both: then only the proxy is there.
static void by_the_routes(int *tun, int *door) {
  struct { char name[16]; short flags; byte rest[22]; } made = {"mv0", 0x1001 /* TUN, no prefix */, {0}};
  struct request r = {"mv0"};
  static const byte mask[4] = {255, 255, 255, 0};
  *tun = open("/dev/net/tun", RDWR | CLOEXEC);
  *door = -1;
  if (*tun < 0 || ioctl(*tun, 0x400454ca, &made)) return;
  int s = socket(2, 2 | CLOEXEC, 0);
  address(s, "mv0", 0x8916, OURS);
  address(s, "mv0", 0x891c, mask);
  r.u.at.family = 0, memcpy(r.u.raw, "\x20\x80\0\0", 4); // an MTU of 32800
  ioctl(s, 0x8922, &r);
  bring_up("mv0");
  default_route(s, THEIRS);
  close(s);
  byte at[16] = {2, 0, TAKEN >> 8, TAKEN & 255, 198, 18, 0, 1};
  int yes = 1;
  *door = socket(2, 1 | CLOEXEC, 0);
  setsockopt(*door, 1, 2, &yes, 4);
  if (bind(*door, at, 16) || listen(*door, 64)) { close(*door); *door = -1; return; }
  name_server();
}

// What a program has yet to take of its connection. It is asked for no more
// (`s`) until it has taken most of it (`g`), so that one that is slow or still
// holds up no other.
enum { MOST_KEPT = 262144 };
static struct pollfd { int fd; short events, revents; } w[4 + 100];
static struct { struct texts left; size_t sent; int id; char full, last; } way[100];

static void end_way(int i) {
  close(w[4 + i].fd), w[4 + i].fd = -1;
  free(way[i].left.at);
  memset(&way[i], 0, sizeof way[i]);
}

// Gives it what it takes without waiting; 0 when it is gone.
static int hand_on(int i, const char *p, size_t n) {
  enum { NO_WAIT = 0x40, NO_SIGNAL = 0x4000 };
  struct texts *t = &way[i].left;
  if (way[i].sent < t->n) {
    long k = send(w[4 + i].fd, t->at + way[i].sent, t->n - way[i].sent, NO_WAIT | NO_SIGNAL);
    if (k < 0 && *__errno_location() != 11) return 0;
    if (k > 0) way[i].sent += k;
    if (way[i].sent == t->n) way[i].sent = t->n = 0;
  }
  if (n && !t->n) {
    long k = send(w[4 + i].fd, p, n, NO_WAIT | NO_SIGNAL);
    if (k < 0 && *__errno_location() != 11) return 0;
    if (k > 0) p += k, n -= k;
  }
  if (n) {
    // What has gone makes room for what comes.
    if (way[i].sent > t->n / 2) {
      t->n -= way[i].sent;
      for (size_t at = 0; at < t->n; at++) t->at[at] = t->at[at + way[i].sent];
      way[i].sent = 0;
    }
    if (!keep(t, p, n)) return 0;
  }
  size_t left = t->n - way[i].sent;
  if (left) w[4 + i].events |= OUT; else w[4 + i].events &= ~OUT;
  if (!way[i].full && left > MOST_KEPT) way[i].full = 1, put_piece('s', way[i].id, "", 0);
  if (way[i].full && left < MOST_KEPT / 4) way[i].full = 0, put_piece('g', way[i].id, "", 0);
  return left || !way[i].last;
}

static int egress(void) {
  static char in[5 + 65536], piece[32768];
  static byte sent[65536];
  int have = 0, next = 1, yes = 1, tun = -1, routed = -1;
  byte at[16] = {2, 0, 3128 >> 8, 3128 & 255, 127, 0, 0, 1};
  int door = socket(2, 1 | CLOEXEC, 0);
  setsockopt(door, 1, 2, &yes, 4);
  if (door < 0 || bind(door, at, 16) || listen(door, 64)) return 1;
  put_piece('v', 0, "", 0); // we know `s` and `g`
  w[0].fd = 0, w[0].events = IN;
  w[1].fd = door, w[1].events = IN;
  if (!has_net) by_the_routes(&tun, &routed);
  w[2].fd = tun, w[2].events = IN;
  w[3].fd = routed, w[3].events = IN;
  for (int i = 4; i < 104; i++) w[i].fd = -1, w[i].events = IN;
  for (;;) {
    if (poll(w, 104, -1) < 0) continue;
    if (w[2].revents) {
      long n = read(tun, sent, sizeof sent);
      if (n > 0) packet(tun, sent, n);
      else w[2].fd = -1;
    }
    for (int from = 1; from <= 3; from += 2) {
      if (!w[from].revents) continue;
      byte peer[16] = {0};
      unsigned size = sizeof peer;
      int s = accept(w[from].fd, peer, &size), i = 0;
      while (i < 100 && w[4 + i].fd >= 0) i++;
      if (s >= 0 && i < 100) {
        at_once(s);
        w[4 + i].fd = s, w[4 + i].revents = 0, w[4 + i].events = IN, way[i].id = next;
        next = next % 65535 + 1;
        unsigned at = (peer[2] << 8 | peer[3]) - FIRST_PORT;
        if (from == 1) put_piece('o', way[i].id, "", 0);
        else if (at < KEPT) {
          char to[6];
          memcpy(to, went[at].to, 4), store((byte *)to + 4, went[at].port);
          put_piece('t', way[i].id, to, 6);
        } else end_way(i);
      } else if (s >= 0) close(s);
    }
    for (int i = 0; i < 100; i++) {
      if (w[4 + i].fd < 0 || !w[4 + i].revents) continue;
      if (w[4 + i].revents & OUT && !hand_on(i, "", 0)) {
        if (!way[i].last) put_piece('c', way[i].id, "", 0);
        end_way(i);
        continue;
      }
      if (!(w[4 + i].revents & ~OUT)) continue;
      if (way[i].last) { if (w[4 + i].revents & ~(IN | OUT)) end_way(i); continue; } // the program is gone
      long n = read(w[4 + i].fd, piece, sizeof piece);
      if (n > 0) put_piece('d', way[i].id, piece, n);
      else { put_piece('c', way[i].id, "", 0); end_way(i); }
    }
    if (!w[0].revents) continue;
    long got = read(0, in + have, sizeof in - have);
    if (got <= 0) return 0;
    have += got;
    int done = 0;
    while (have - done >= 5) {
      byte *h = (byte *)in + done;
      int id = h[1] | h[2] << 8, n = h[3] | h[4] << 8;
      if (have - done < 5 + n) break;
      if (h[0] == 'r') { looked_up(tun, id - 1, in + done + 5, n); done += 5 + n; continue; }
      if (h[0] == 'u' || h[0] == 'i') { came_back(tun, h[0] == 'u', id - 1, in + done + 5, n); done += 5 + n; continue; }
      for (int i = 0; i < 100; i++) {
        if (w[4 + i].fd < 0 || way[i].id != id || way[i].last) continue;
        if (h[0] == 's') { w[4 + i].events &= ~IN; continue; }
        if (h[0] == 'g') { w[4 + i].events |= IN; continue; }
        if (h[0] == 'd' && hand_on(i, in + done + 5, n)) continue;
        // What it was sent before the end is still for it.
        if (h[0] == 'c' && way[i].left.n) { way[i].last = 1, w[4 + i].events = OUT; continue; }
        end_way(i);
        if (h[0] == 'd') put_piece('c', id, "", 0);
      }
      done += 5 + n;
    }
    for (int i = done; i < have; i++) in[i - done] = in[i];
    have -= done;
  }
}

// A small printf: the whole one needs more of a compiler than we have here.
// It knows %s, %c, %u, %lu and %04x, and returns the length it wanted.
static int snprintf(char *to, size_t cap, const char *f, ...) {
  __builtin_va_list list;
  __builtin_va_start(list, f);
  size_t n = 0;
#define PUT(c) do { if (n + 1 < cap) to[n] = (c); n++; } while (0)
  for (; *f; f++) {
    if (*f != '%') { PUT(*f); continue; }
    f++;
    if (*f == 's') { for (const char *s = __builtin_va_arg(list, const char *); *s; s++) PUT(*s); continue; }
    if (*f == 'c') { PUT((char)__builtin_va_arg(list, int)); continue; }
    int hex = 0, wide = 0, width = 0;
    while (*f >= '0' && *f <= '9') width = width * 10 + (*f++ - '0');
    if (*f == 'l') { wide = 1; f++; }
    hex = *f == 'x';
    unsigned long v = wide ? __builtin_va_arg(list, unsigned long) : __builtin_va_arg(list, unsigned);
    char digits[24];
    int k = 0;
    do { digits[k++] = "0123456789abcdef"[v % (hex ? 16 : 10)]; v /= hex ? 16 : 10; } while (v);
    while (k < width) digits[k++] = '0';
    while (k) PUT(digits[--k]);
  }
#undef PUT
  if (cap) to[n < cap ? n : cap - 1] = 0;
  __builtin_va_end(list);
  return n;
}

// Files and their listing, for the server ------------------------------------------
// What goes wrong is told by the exit code, as the system numbers it.

static int failed(const char *what, const char *path) {
  int e = *__errno_location();
  complain(what, path);
  return e > 0 && e < 120 ? e : 1;
}

// A path as given, or below the home folder, with "." and ".." worked out of
// its text as envd does it.
static int full_path(const char *p, char *to, size_t cap) {
  const char *home = getenv("HOME");
  if (p[0] == '~' && (p[1] == '/' || !p[1])) p += p[1] ? 2 : 1;
  else if (p[0] == '~') { say(2, "path '"); say(2, p); say(2, "' is invalid: cannot expand user-specific home dir\n"); return 0; }
  int n = p[0] == '/' ? snprintf(to, cap, "%s", p) : snprintf(to, cap, "%s/%s", home ? home : "/tmp", p);
  if (n < 0 || (size_t)n >= cap) return 0;
  size_t out = 0;
  for (const char *at = to; *at; ) {
    while (*at == '/') at++;
    const char *end = at;
    while (*end && *end != '/') end++;
    size_t len = end - at;
    if (len == 2 && at[0] == '.' && at[1] == '.') { while (out && to[--out] != '/') {} }
    else if (len && !(len == 1 && at[0] == '.')) { to[out++] = '/'; for (size_t i = 0; i < len; i++) to[out++] = at[i]; }
    at = end;
  }
  if (!out) to[out++] = '/';
  to[out] = 0;
  return 1;
}

// Says what became of a file, in envd's words; the exit code is the number.
static int refused(int code, const char *before, const char *path, const char *after) {
  say(2, before); say(2, "'"); say(2, path); say(2, "'"); say(2, after); say(2, "\n");
  return code;
}

static int no_file(const char *path) {
  int e = *__errno_location();
  if (e == 2 || e == 20) return refused(2, "path ", path, " does not exist");
  if (e == 13 || e == 1) return refused(13, "permission denied for ", path, "");
  refused(1, "error accessing ", path, "");
  return e > 0 && e < 120 ? e : 1;
}

// Text as it stands in JSON, without the quotes.
static void escaped(const char *s) {
  char buf[512];
  int n = 0;
  for (; *s; s++) {
    unsigned char c = *s;
    if (n > 500) { whole(1, buf, n); n = 0; }
    if (c == '"' || c == '\\') { buf[n++] = '\\'; buf[n++] = c; }
    else if (c < 32) n += snprintf(buf + n, 8, "\\%c%04x", 'u', c);
    else buf[n++] = c;
  }
  whole(1, buf, n);
}

static void field(const char *name, const char *value) {
  say(1, ",\""); say(1, name); say(1, "\":\""); escaped(value); say(1, "\"");
}

// The name of a user or group by its number.
static void name_of(const char *file, unsigned id, char *out, size_t cap) {
  static char text[1 << 16];
  int f = open(file, RDONLY | CLOEXEC);
  long have = 0, got;
  while (f >= 0 && (got = read(f, text + have, sizeof text - 1 - have)) > 0) have += got;
  close(f);
  text[have] = 0;
  snprintf(out, cap, "%u", id);
  for (char *l = text; *l; ) {
    char *e = l, *part[3] = {l, 0, 0};
    int parts = 1;
    for (; *e && *e != '\n'; e++) if (*e == ':' && parts < 3) part[parts++] = e + 1;
    if (parts == 3 && (unsigned)atoi(part[2]) == id) {
      size_t n = part[1] - l - 1;
      if (n < cap) { memcpy(out, l, n); out[n] = 0; }
      return;
    }
    l = *e ? e + 1 : e;
  }
}

// envd keeps a file's metadata in attributes of its own.
#define METADATA "user.e2b."

static void say_metadata(const char *path) {
  static char names[8192], value[4200];
  long have = llistxattr(path, names, sizeof names);
  int any = 0;
  for (long at = 0; at < have; at += strlen(names + at) + 1) {
    const char *name = names + at;
    if (strncmp(name, METADATA, 9)) continue;
    long n = lgetxattr(path, name, value, sizeof value - 1);
    if (n < 0) continue;
    value[n] = 0;
    say(1, any++ ? ",\"" : ",\"metadata\":{\""); escaped(name + 9); say(1, "\":\""); escaped(value); say(1, "\"");
  }
  if (any) say(1, "}");
}

// What a written file held before is not what it holds now.
static void forget_metadata(const char *path) {
  static char names[8192];
  long have = llistxattr(path, names, sizeof names);
  for (long at = 0; at < have; at += strlen(names + at) + 1)
    if (!strncmp(names + at, METADATA, 9)) lremovexattr(path, names + at);
}

// w: each as KEY=VALUE.
static void keep_metadata(int f, char **w) {
  static char name[300];
  for (; *w; w++) {
    const char *eq = *w;
    while (*eq && *eq != '=') eq++;
    if (!*eq) continue;
    snprintf(name, sizeof name, "%s", METADATA);
    size_t n = eq - *w;
    if (n > 246) continue;
    memcpy(name + 9, *w, n);
    name[9 + n] = 0;
    fsetxattr(f, name, eq + 1, strlen(eq + 1), 0);
  }
}

// One line of JSON about a file.
static int entry(const char *path) {
  byte s[256], behind[256];
  static char to[4096];
  if (lstat(path, s)) return -1;
  unsigned mode, uid, gid;
  unsigned long size, when;
  memcpy(&mode, s + STAT_MODE, 4);
  int is_link = (mode & 0170000) == 0120000;
  long n = 0;
  if (is_link) {
    n = readlink(path, to, sizeof to - 1);
    if (!stat(path, behind)) memcpy(s, behind, sizeof s);
    memcpy(&mode, s + STAT_MODE, 4);
  }
  to[n < 0 ? 0 : n] = 0;
  memcpy(&uid, s + STAT_UID, 4);
  memcpy(&gid, s + STAT_GID, 4);
  memcpy(&size, s + 48, 8);
  memcpy(&when, s + 88, 8);
  unsigned kind = mode & 0170000;
  const char *name = path + strlen(path);
  while (name > path && name[-1] != '/') name--;
  say(1, "{\"name\":\""); escaped(name); say(1, "\"");
  field("type", kind == 0040000 ? "FILE_TYPE_DIRECTORY" : kind == 0100000 ? "FILE_TYPE_FILE" : "FILE_TYPE_SYMLINK");
  field("path", path);
  char number[32], letters[11] = "----------", owner[64], group[64];
  letters[0] = is_link ? 'L' : kind == 0040000 ? 'd' : '-';
  for (int i = 0; i < 9; i++) if (mode & (0400 >> i)) letters[i + 1] = "rwx"[i % 3];
  name_of("/etc/passwd", uid, owner, sizeof owner);
  name_of("/etc/group", gid, group, sizeof group);
  snprintf(number, sizeof number, "%lu", size);
  field("size", number);
  field("permissions", letters);
  field("owner", owner);
  field("group", group);
  if (is_link) field("symlinkTarget", to);
  say_metadata(path);
  char rest[96];
  // As envd 0.6 tells it: a link has the type of what it leads to, and no flag.
  int k = snprintf(rest, sizeof rest, ",\"mode\":%u,\"mtime\":%lu,\"isSymlink\":false}\n", mode & 0777, when);
  whole(1, rest, k);
  return 0;
}

static int list_dir(char *path, size_t at, int depth) {
  void *d = opendir(path);
  if (!d) return failed("list", path);
  for (char *e; (e = readdir(d)); ) {
    char *name = e + 19;
    if (!strcmp(name, ".") || !strcmp(name, "..")) continue;
    size_t n = strlen(name);
    if (at + n + 2 >= 4096) continue;
    path[at] = '/';
    memcpy(path + at + 1, name, n + 1);
    byte s[256];
    unsigned mode = 0;
    if (!entry(path) && depth > 1 && !lstat(path, s)) {
      memcpy(&mode, s + STAT_MODE, 4);
      if ((mode & 0170000) == 0040000) list_dir(path, at + 1 + n, depth - 1);
    }
    path[at] = 0;
  }
  closedir(d);
  return 0;
}

static void parents(char *path) {
  size_t n = strlen(path);
  while (n && path[n - 1] != '/') n--;
  if (n > 1) { path[n - 1] = 0; folders_to(path); path[n - 1] = '/'; }
}

static int pour(int from, int to) {
  static char piece[65536];
  long n;
  while ((n = read(from, piece, sizeof piece)) > 0) if (!whole(to, piece, n)) return 0;
  return n == 0;
}

static int plain_file(const char *path) {
  byte s[256];
  unsigned mode;
  if (stat(path, s)) return -1;
  memcpy(&mode, s + STAT_MODE, 4);
  return (mode & 0170000) == 0100000;
}

// This program, when an init is the first one in its place; else 0.
static int beside;

// Stops, or lets go on, every program but this one and the first.
static int all_signalled(int on) {
  int what = on ? 19 /* stop */ : 18 /* go on */;
  // The kernel spares the first program and the one that asks.
  if (!beside) return kill(-1, what), 0;
  void *d = opendir("/proc");
  if (!d) return failed("list", "/proc");
  for (char *e; (e = readdir(d)); ) {
    int who = atoi(e + 19);
    if (who > 1 && who != beside && who != getpid()) kill(who, what);
  }
  closedir(d);
  return 0;
}

// envd's /freeze and /unfreeze, with its modes and its report. `legacy` freezes
// the two groups of programs; `hierarchy` every group at the top but the
// system's. What was frozen already stays so at the thaw.
struct frozen { unsigned visited, allowed, truncated, before, requested, done, not_done, failed, vanished; };

static unsigned long now_ms(void) {
  long t[2] = {0, 0};
  clock_gettime(1 /* monotonic */, t);
  return t[0] * 1000UL + t[1] / 1000000;
}

static const char *frozen_list(void) {
#ifdef STANDIN
  static char path[256];
  const char *last = groups;
  for (const char *c = groups; *c; c++) if (*c == '/') last = c + 1;
  snprintf(path, sizeof path, "/tmp/mv-frozen-%s", last);
  return path;
#else
  return "/dev/microvm-frozen";
#endif
}

static int freeze_group(const char *name, struct frozen *f, char *list, size_t *have) {
  char path[512], text[256];
  snprintf(path, sizeof path, "%s/%s/cgroup.freeze", groups, name);
  if (!read_file(path, text, sizeof text)) { f->vanished++; return 0; }
  if (text[0] == '1') { f->before++; return 0; }
  if (put(path, "1", 1) != 1) { f->failed++; return 0; }
  f->requested++;
  size_t n = strlen(name);
  if (*have + n + 2 < 1 << 16) { memcpy(list + *have, name, n); list[*have + n] = '\n'; *have += n + 1; }
  return 1;
}

// This program's group as a folder; empty when it is the top one.
static void own_group(char *to, size_t cap) {
  char text[512];
  long n = read_file("/proc/self/cgroup", text, sizeof text);
  to[0] = 0;
  for (long i = 0; i + 4 <= n; i++) {
    if ((i && text[i - 1] != '\n') || strncmp(text + i, "0::/", 4)) continue;
    char below[256];
    size_t k = 0;
    for (long c = i + 4; c < n && text[c] != '\n' && k + 1 < sizeof below; c++) below[k++] = text[c];
    below[k] = 0;
    if (k) snprintf(to, cap, "/sys/fs/cgroup/%s", below);
  }
}

// Every group right below `at` but the system's own.
static int freeze_below(const char *at, const char *own, long most, struct frozen *f, char *list, size_t *have) {
  char path[512];
  snprintf(path, sizeof path, "%s/%s", groups, at);
  void *d = opendir(path);
  if (!d) return *at ? 0 : failed("list", path);
  for (char *e; (e = readdir(d)); ) {
    const char *name = e + 19;
    if (e[18] != 4 /* a folder */ || name[0] == '.') continue;
    char below[256];
    snprintf(below, sizeof below, "%s%s%s", at, *at ? "/" : "", name);
    char folder[512];
    snprintf(folder, sizeof folder, "%s/%s", groups, below);
    size_t n = strlen(folder);
    if (!strncmp(own, folder, n) && (!own[n] || own[n] == '/')) continue;
    if (!*at && !strcmp(name, "system.slice")) continue;
    if (f->visited >= (unsigned long)most) { f->truncated = 1; break; }
    f->visited++;
    if (!strcmp(name, "system") || !strcmp(name, "init.scope") || !strncmp(name, "systemd-", 8)) { f->allowed++; continue; }
    freeze_group(below, f, list, have);
  }
  closedir(d);
  return 0;
}

static int programs_stopped_or_not(int on, int hierarchy, long wait_ms, long most) {
  static char list[1 << 16];
  struct frozen f;
  memset(&f, 0, sizeof f);
  unsigned long began = now_ms();
  int grouped = groups[0] != 0;
  if (!grouped) {
    int bad = all_signalled(on);
    if (bad) return bad;
  } else if (!on) {
    long n = read_file(frozen_list(), list, sizeof list);
    for (char *at = list, *end = list + n; at < end; ) {
      char *stop = at;
      while (stop < end && *stop != '\n') stop++;
      *stop = 0;
      char path[512];
      snprintf(path, sizeof path, "%s/%s/cgroup.freeze", groups, at);
      put(path, "0", 1);
      at = stop + 1;
    }
    unlink(frozen_list());
    return 0;
  } else {
    // Those of an earlier freeze are still to be thawed.
    size_t have = read_file(frozen_list(), list, sizeof list);
    if (!hierarchy) {
      freeze_group("user", &f, list, &have);
      freeze_group("ptys", &f, list, &have);
    } else {
      // What holds this program is gone into and not frozen; so is where an
      // init keeps its services, as that is where envd is one in vibemon.
      char own[300];
      own_group(own, sizeof own);
      if (most <= 0) most = 4096;
      int bad = freeze_below("", own, most, &f, list, &have);
      if (!bad) bad = freeze_below("system.slice", own, most, &f, list, &have);
      if (bad) return bad;
    }
    int to = open(frozen_list(), WRONLY | CREATE | 01000 /* truncate */ | CLOEXEC, 0600);
    if (to >= 0) { write(to, list, have); close(to); }
  }
  unsigned long swept = now_ms() - began, waited = 0;
  if (on && wait_ms > 0 && grouped) {
    unsigned long from = now_ms();
    for (;;) {
      f.done = f.not_done = 0;
      for (char *at = list; *at; ) {
        char *stop = at;
        while (*stop && *stop != '\n') stop++;
        char name[256], path[512], text[256];
        size_t n = stop - at < 255 ? stop - at : 255;
        memcpy(name, at, n); name[n] = 0;
        snprintf(path, sizeof path, "%s/%s/cgroup.events", groups, name);
        if (read_file(path, text, sizeof text)) {
          int is = 0;
          for (char *t = text; *t && !is; t++) is = !strncmp(t, "frozen 1", 8);
          if (is) f.done++; else f.not_done++;
        }
        at = *stop ? stop + 1 : stop;
      }
      waited = now_ms() - from;
      if (!f.not_done || waited >= (unsigned long)wait_ms) break;
      poll(0, 0, 5);
    }
  }
  if (on && wait_ms > 0) {
    static char said[512];
    int n = snprintf(said, sizeof said,
      "{\"mode\":\"%s\",\"visited\":%u,\"allowlisted\":%u,\"truncated\":%s,\"preFrozen\":%u,\"requested\":%u,\"frozen\":%u,\"notFrozen\":%u,\"failed\":%u,\"vanished\":%u,\"unobservable\":0,\"sweepMs\":%lu,\"waitMs\":%lu}",
      hierarchy ? "hierarchy" : "legacy", f.visited, f.allowed, f.truncated ? "true" : "false", f.before, f.requested, f.done, f.not_done, f.failed, f.vanished, swept, waited);
    write(1, said, n);
  }
  return 0;
}

// One freeze at a time: a second is refused, and a thaw waits for it.
static int all_programs(int on, int hierarchy, long wait_ms, long most) {
  char lock[300];
  snprintf(lock, sizeof lock, "%s.lock", frozen_list());
  int held = open(lock, WRONLY | CREATE | CLOEXEC, 0600);
  if (held >= 0 && flock(held, on ? 2 | 4 /* at once or not at all */ : 2)) { close(held); return 75; }
  int code = programs_stopped_or_not(on, hierarchy, wait_ms, most);
  if (held >= 0) close(held);
  return code;
}

#ifdef STANDIN
static const char *test_disk; // read before a command's variables take over
static const char *test_cpus; // a folder that stands for the processors
#endif

// Leaves `want` processors at work, from the first: the others are taken out
// (CPU hotplug), and put back when more are wanted again.
static int processors(int want) {
#ifdef STANDIN
  // The test machine's own processors are left alone unless a test names some.
  const char *top = test_cpus;
  if (!top) return 0;
#else
  const char *top = "/sys/devices/system/cpu";
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_NOSUID | MS_NODEV, 0);
#endif
  char path[256];
  byte s[256];
  int have = 1, bad = 0; // the first cannot be taken out and has no switch
  for (; have < 1024; have++) {
    snprintf(path, sizeof path, "%s/cpu%u/online", top, have);
    if (stat(path, s)) break;
  }
  if (want < 1 || want > have) bad = 22;
  for (int i = 1; !bad && i < have; i++) {
    snprintf(path, sizeof path, "%s/cpu%u/online", top, i);
    if (put(path, i < want ? "1" : "0", 1) != 1) bad = 5;
  }
#ifndef STANDIN
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, 0);
#endif
  if (bad == 22) say(2, "microvm: the machine does not have that many processors\n");
  return bad;
}

// Holds back writes to the disk, or lets them go on.
static int disk_writes(int held) {
#ifdef STANDIN
  // The test machine's own disk is left alone unless a test names it.
  const char *disk = test_disk;
  if (!disk) return 0;
#else
  const char *disk = "/";
#endif
  int f = open(disk, RDONLY | CLOEXEC);
  if (f < 0 || ioctl(f, held ? 0xc0045877u /* FIFREEZE */ : 0xc0045878u /* FITHAW */, 0)) return failed(held ? "freeze" : "thaw", disk);
  return 0;
}

static int files(const char *what, char **w) {
  static char a[4096], b[4096];
  if (!w[0] || !full_path(w[0], a, sizeof a)) return 22;
  if (!strcmp(what, "stat")) return entry(a) ? no_file(a) : 0;
  if (!strcmp(what, "list")) {
    int depth = w[1] ? atoi(w[1]) : 1;
    if (is_folder(a) == 0) { if (plain_file(a) < 0) return no_file(a); return refused(20, "path ", a, " is not a directory"); }
    return list_dir(a, strlen(a), depth < 1 ? 1 : depth);
  }
  if (!strcmp(what, "mkdir")) {
    if (is_folder(a)) return refused(17, "directory ", a, " already exists");
    if (plain_file(a) >= 0) return refused(22, "path ", a, " already exists and is not a directory");
    parents(a);
    if (mkdir(a, 0755)) return *__errno_location() == 20 ? refused(22, "path ", a, " is not a directory") : no_file(a);
    return entry(a);
  }
  if (!strcmp(what, "move")) {
    if (!w[1] || !full_path(w[1], b, sizeof b)) return 22;
    byte s[256];
    if (lstat(a, s)) return no_file(a);
    parents(b);
    if (rename(a, b)) return no_file(a);
    return entry(b);
  }
  if (!strcmp(what, "remove")) {
    byte s[256];
    // What is not there is gone already.
    if (lstat(a, s)) return *__errno_location() == 2 ? 0 : no_file(a);
    if (strlen(a) < 2) return 22;
    tear_down(a, strlen(a));
    return lstat(a, s) ? 0 : failed("remove", a);
  }
  if (!strcmp(what, "cat")) {
    int kind = plain_file(a);
    if (kind < 0) return no_file(a);
    if (!kind) return refused(21, "path ", a, " is a directory");
    int f = open(a, RDONLY | CLOEXEC);
    if (f < 0) return no_file(a);
    // w: from where, and how much, when a part is asked for.
    if (!w[1]) return !pour(f, 1);
    if (lseek(f, atol(w[1]), 0) < 0) return no_file(a);
    static char piece[65536];
    for (long left = atol(w[2]); left > 0; ) {
      long got = read(f, piece, left < (long)sizeof piece ? left : (long)sizeof piece);
      if (got <= 0) return 1;
      if (!whole(1, piece, got)) return 1;
      left -= got;
    }
    return 0;
  }
  if (!strcmp(what, "put")) {
    if (is_folder(a)) return refused(21, "path ", a, " is a directory");
    parents(a);
    int f = open(a, WRONLY | CREATE | CLOEXEC | 01000 /* empty it */, 0644);
    if (f < 0) return no_file(a);
    forget_metadata(a);
    if (!pour(0, f)) return no_file(a);
    keep_metadata(f, w + 1);
    close(f);
    return entry(a);
  }
  if (!strcmp(what, "compose")) { // w: the result, then its pieces, which go
    for (int i = 1; w[i]; i++) {
      if (!full_path(w[i], b, sizeof b)) return 22;
      int kind = plain_file(b);
      if (kind < 0) return refused(2, "source not found: ", b, "");
      if (!kind) return refused(21, "source ", b, " is a directory");
    }
    if (is_folder(a)) return refused(21, "destination ", a, " is a directory");
    parents(a);
    // Put together beside it and moved into place: it may be one of the pieces.
    static char t[4200];
    snprintf(t, sizeof t, "%s.compose-%u", a, (unsigned)getpid());
    int f = open(t, WRONLY | CREATE | CLOEXEC | 01000, 0644);
    if (f < 0) return no_file(a);
    for (int i = 1; w[i]; i++) {
      full_path(w[i], b, sizeof b);
      int from = open(b, RDONLY | CLOEXEC);
      if (from < 0 || !pour(from, f)) { unlink(t); return no_file(b); }
      close(from);
    }
    close(f);
    if (rename(t, a)) { unlink(t); return no_file(a); }
    for (int i = 1; w[i]; i++) if (full_path(w[i], b, sizeof b) && strcmp(a, b)) unlink(b);
    return entry(a);
  }
  return 127;
}

// Watching a folder ---------------------------------------------------------------

static char watched_at[512][512]; // the folder of each watch, below the top one

static void add_watch(int in, const char *top, const char *below, int recursive) {
  static char path[4096];
  if (strlen(below) >= 500) return;
  snprintf(path, sizeof path, "%s%s%s", top, *below ? "/" : "", below);
  // made, removed, changed, moved away, moved here, attributes
  int w = inotify_add_watch(in, path, 0x100 | 0x200 | 0x2 | 0x40 | 0x80 | 0x4);
  if (w < 1 || w >= 512) return;
  memcpy(watched_at[w], below, strlen(below) + 1);
  if (!recursive) return;
  void *d = opendir(path);
  if (!d) return;
  for (char *e; (e = readdir(d)); ) {
    if (!strcmp(e + 19, ".") || !strcmp(e + 19, "..") || e[18] != 4) continue;
    char next[512];
    if (snprintf(next, sizeof next, "%s%s%s", below, *below ? "/" : "", e + 19) < 500) add_watch(in, top, next, 1);
  }
  closedir(d);
}

// A line of JSON for each change, until it is stopped.
// As envd: NFS, SMB, CIFS and FUSE, which virtio-fs is too. What changes such a
// folder from outside is not seen, so it is watched only when asked for.
extern int statfs(const char *, void *);
static int network_mount(const char *path) {
  long seen[32] = {0};
  if (statfs(path, seen)) return 0;
  return seen[0] == 0x6969 || seen[0] == 0x517b || seen[0] == 0xff534d42L || seen[0] == 0xfe534d42L || seen[0] == 0x65735546;
}

static int watch(char **w) {
  static char top[4096], buffer[8192], name[1024];
  if (!w[0] || !full_path(w[0], top, sizeof top)) return 22;
  int recursive = w[1] && w[1][0] == '1';
  if (!is_folder(top)) {
    if (plain_file(top) < 0) return no_file(top);
    say(2, "path "); say(2, top); say(2, " not a directory\n");
    return 20;
  }
  if (!(w[1] && w[2] && w[2][0] == '1') && network_mount(top)) {
    say(2, "path "); say(2, top); say(2, " is on a network mount; set allowNetworkMounts to watch it\n");
    return 20;
  }
  int in = inotify_init1(CLOEXEC);
  add_watch(in, top, "", recursive);
  say(1, "{}\n"); // it watches from now on
  for (;;) {
    long n = read(in, buffer, sizeof buffer);
    if (n <= 0) return 1;
    for (long at = 0; at + 16 <= n; ) {
      int wd;
      unsigned mask, len;
      memcpy(&wd, buffer + at, 4);
      memcpy(&mask, buffer + at + 4, 4);
      memcpy(&len, buffer + at + 12, 4);
      const char *file = len ? buffer + at + 16 : "";
      at += 16 + len;
      if (wd < 1 || wd >= 512 || !len) continue;
      snprintf(name, sizeof name, "%s%s%s", watched_at[wd], *watched_at[wd] ? "/" : "", file);
      const char *kind = mask & 0x100 ? "EVENT_TYPE_CREATE" : mask & 0x200 ? "EVENT_TYPE_REMOVE" : mask & 0x2 ? "EVENT_TYPE_WRITE" :
        mask & 0x40 ? "EVENT_TYPE_RENAME" : mask & 0x80 ? "EVENT_TYPE_CREATE" : "EVENT_TYPE_CHMOD";
      say(1, "{\"name\":\""); escaped(name); say(1, "\""); field("type", kind); say(1, "}\n");
      if (recursive && (mask & 0x40000000) && (mask & (0x100 | 0x80))) add_watch(in, top, name, 1);
    }
  }
}

// How busy the machine is -------------------------------------------------------

static long read_file(const char *path, char *text, size_t cap) {
  int f = open(path, RDONLY | CLOEXEC);
  long have = 0, got;
  while (f >= 0 && (got = read(f, text + have, cap - 1 - have)) > 0) have += got;
  close(f);
  text[have] = 0;
  return have;
}

// Only smaps headers start with a hexadecimal range. Skip offset, device
// and inode without pulling the general scanf machinery into the guest.
static int mapping_range(const char *row, unsigned long *lo, unsigned long *hi) {
  char *p;
  *lo = strtoul(row, &p, 16);
  if (p == row || *p != '-') return 0;
  const char *right = p + 1;
  *hi = strtoul(right, &p, 16);
  if (p == right || *p != ' ') return 0;
  while (*p == ' ') ++p;
  if (strncmp(p, "rw-p ", 5)) { *hi = 0; return 1; }
  p += 5;
  for (int i = 0; i < 3; ++i) {
    while (*p == ' ') ++p;
    if (!*p) { *hi = 0; return 1; }
    while (*p && *p != ' ') ++p;
  }
  while (*p == ' ') ++p;
  if (*p && strcmp(p, "[heap]")) *hi = 0;
  return 1;
}

// Request huge pages in the persistent guest agent, before the command forks.
// Only complete 2 MiB spans of private anonymous writable mappings are eligible.
static int collapse_pages(char *reply, size_t cap) {
  const unsigned long huge = 2UL << 20;
  unsigned long started = now_ms(), start = 0, end = 0, already = 0;
  unsigned regions = 0, chunks = 0, collapsed = 0, present = 0, skipped = 0;
  static char maps[256 * 1024];
  long n = read_file("/proc/self/smaps", maps, sizeof maps);
  if (!n || n == sizeof maps - 1) return -1;
  for (char *row = maps; ; ) {
    char *next = strchr(row, '\n');
    if (next) *next++ = 0;
    unsigned long lo, hi;
    if (!*row || mapping_range(row, &lo, &hi)) {
      if (end > start) {
        regions++;
        unsigned long first = (start + huge - 1) & ~(huge - 1);
        unsigned count = end > first ? (end - first) / huge : 0;
        chunks += count;
        if (already * 1024 >= count * huge) present += count;
        else for (unsigned i = 0; i < count; i++) {
          if (madvise((void *)(first + i * huge), huge, 25 /* MADV_COLLAPSE */)) skipped++;
          else collapsed++;
        }
      }
      if (!*row) break;
      start = lo;
      end = hi;
      already = 0;
    } else if (end && !strncmp(row, "AnonHugePages:", 14)) already = strtoul(row + 14, 0, 10);
    row = next ? next : maps + n;
  }
  return snprintf(reply, cap,
    "{\"regions\":%u,\"chunks\":%u,\"collapsed\":%u,\"alreadyHuge\":%u,\"skipped\":%u,\"elapsedMs\":%lu}",
    regions, chunks, collapsed, present, skipped, now_ms() - started);
}

// The ticks of all processors together: all, and those in which they did nothing.
static void ticks(unsigned long *all, unsigned long *idle) {
  static char text[8192];
  read_file("/proc/stat", text, sizeof text);
  *all = *idle = 0;
  const char *p = text + 3;
  for (int i = 0; i < 8 && *p && *p != '\n'; i++) {
    while (*p == ' ') p++;
    unsigned long v = 0;
    while (*p >= '0' && *p <= '9') v = v * 10 + (*p++ - '0');
    *all += v;
    if (i == 3 || i == 4) *idle += v;
  }
}

static unsigned long meminfo(const char *text, const char *key) {
  size_t n = strlen(key);
  for (const char *l = text; *l; l++) {
    if (!strncmp(l, key, n)) {
      unsigned long v = 0;
      for (l += n; *l == ' '; l++) {}
      while (*l >= '0' && *l <= '9') v = v * 10 + (*l++ - '0');
      return v * 1024;
    }
    while (*l && *l != '\n') l++;
    if (!*l) break;
  }
  return 0;
}

static int metrics(void) {
  static char text[8192];
  unsigned long all, idle, then_all, then_idle, cpus = 0;
  ticks(&all, &idle);
  usleep(200000);
  ticks(&then_all, &then_idle);
  read_file("/proc/stat", text, sizeof text);
  for (const char *l = text; *l; l++) if (!strncmp(l, "cpu", 3) && l[3] >= '0' && l[3] <= '9' && (l == text || l[-1] == '\n')) cpus++;
  unsigned long span = then_all - all, busy = span - (then_idle - idle);
  read_file("/proc/meminfo", text, sizeof text);
  unsigned long total = meminfo(text, "MemTotal:"), free_now = meminfo(text, "MemAvailable:"), cache = meminfo(text, "Cached:");
  unsigned long disk[15] = {0};
  if (statfs("/", disk) || !disk[2]) statfs("/tmp", disk);
  // Figures that could not be read are no answer, rather than zeros.
  if (!cpus || !total || !free_now || !disk[2]) return 1;
  char out[512];
  int n = snprintf(out, sizeof out, "{\"cpuCount\":%lu,\"cpuUsedPct\":%lu.%lu,\"memTotal\":%lu,\"memUsed\":%lu,\"memCache\":%lu,\"diskTotal\":%lu,\"diskUsed\":%lu}\n",
    cpus, span ? busy * 100 / span : 0, span ? busy * 1000 / span % 10 : 0, total, total - free_now, cache, disk[2] * disk[1], (disk[2] - disk[3]) * disk[1]);
  return !whole(1, out, n);
}

// A bucket as a folder ---------------------------------------------------------

// A file system whose files are elsewhere (FUSE): what the kernel asks of it
// goes to the host on our output, one question at a time, and the answer comes on
// our input. The host has the keys and does the work, so nothing of a bucket is
// in here until a program asks for it.

enum { PIECE = 1 << 17, NODES = 1 << 16 };

// What the kernel knows by number. The first is the folder itself, whose name is empty.
static char *node_path[NODES];
static unsigned long node_held[NODES];

static unsigned u32_at(const byte *b) { unsigned v; memcpy(&v, b, 4); return v; }
static unsigned long u64_at(const byte *b) { unsigned long v; memcpy(&v, b, 8); return v; }
static void set32(byte *b, unsigned v) { memcpy(b, &v, 4); }
static void set64(byte *b, unsigned long v) { memcpy(b, &v, 8); }

// Sends a question and waits for its answer: 0 or what the system calls the
// error, and in `said` what came with it, which the caller frees.
static int ask(char what, unsigned long at, unsigned size, const char *path, const char *other, const void *data, unsigned n, byte **said, unsigned *said_n) {
  size_t a = strlen(path) + 1, b = strlen(other) + 1;
  byte head[17];
  set32(head, 13 + a + b + n);
  head[4] = what;
  set64(head + 5, at);
  set32(head + 13, size);
  if (!whole(1, (char *)head, 17) || !whole(1, path, a) || !whole(1, other, b) || !whole(1, data, n)) _exit(1);
  byte back[8];
  if (!fill(0, (char *)back, 8)) _exit(0);
  unsigned len = u32_at(back) - 4;
  byte *body = malloc(len + 1);
  if (!body || !fill(0, (char *)body, len)) _exit(1);
  if (said) *said = body, *said_n = len; else free(body);
  return u32_at(back + 4);
}

static long node_of(const char *path) {
  long free_at = -1;
  for (long i = 1; i < NODES; i++) {
    if (!node_path[i]) { if (free_at < 0) free_at = i; continue; }
    if (!strcmp(node_path[i], path)) return i;
  }
  if (free_at < 0) return -1;
  node_path[free_at] = malloc(strlen(path) + 1);
  memcpy(node_path[free_at], path, strlen(path) + 1);
  node_held[free_at] = 0;
  return free_at;
}

static void forget(unsigned long node, unsigned long times) {
  if (node < 2 || node >= NODES || !node_path[node]) return;
  node_held[node] -= times < node_held[node] ? times : node_held[node];
  if (!node_held[node]) free(node_path[node]), node_path[node] = 0;
}

// The kernel's `struct fuse_attr`, from the host's kind, size and time.
static void attributes(byte *to, unsigned long node, const byte *of, unsigned n, unsigned owner) {
  int folder = of[0] == 'd';
  unsigned long size = folder ? 4096 : u64_at(of + 1), when = u64_at(of + 9);
  memset(to, 0, 88);
  set64(to, node);
  set64(to + 8, size);
  set64(to + 16, (size + 511) / 512);
  set64(to + 24, when), set64(to + 32, when), set64(to + 40, when);
  set32(to + 60, folder ? 0040755 : 0100644);
  set32(to + 64, folder ? 2 : 1);
  set32(to + 68, owner), set32(to + 72, owner);
  // What the store keeps of a mode and an owner; all ones is none.
  if (n >= 29) {
    unsigned mode = u32_at(of + 17), uid = u32_at(of + 21), gid = u32_at(of + 25);
    if (mode != ~0u) set32(to + 60, (folder ? 0040000 : 0100000) | (mode & 07777));
    if (uid != ~0u) set32(to + 68, uid);
    if (gid != ~0u) set32(to + 72, gid);
  }
  set32(to + 80, 4096);
}

static void answer_kernel(int fuse, unsigned long unique, int error, const void *body, unsigned n) {
  static byte out[16 + PIECE];
  set32(out, 16 + n);
  set32(out + 4, -error);
  set64(out + 8, unique);
  memcpy(out + 16, body, n);
  write(fuse, out, 16 + n);
}

// `struct fuse_entry_out` for a path that the host says is there; nothing is
// kept by the kernel, so that what others change is seen.
static int entry_of(const char *path, unsigned owner, byte *out) {
  byte *said;
  unsigned n;
  int e = ask('s', 0, 0, path, "", 0, 0, &said, &n);
  if (!e && n >= 17) {
    long node = node_of(path);
    if (node < 0) e = 12;
    else {
      node_held[node]++;
      memset(out, 0, 40);
      set64(out, node);
      attributes(out + 40, node, said, n, owner);
    }
  }
  free(said);
  return e;
}

static int join_path(char *to, const char *folder, const char *name) {
  size_t a = strlen(folder), b = strlen(name);
  if (a + b + 2 > 4096) return 0;
  memcpy(to, folder, a);
  if (a) to[a++] = '/';
  memcpy(to + a, name, b + 1);
  return 1;
}

// What `opendir` kept: how long, and the host's list of kind, size, time and name.
struct listing { unsigned n; byte *all; };

static unsigned entries(const struct listing *l, unsigned long from, byte *out, unsigned cap) {
  unsigned used = 0;
  unsigned long i = 0;
  for (unsigned at = 0; at + 17 < l->n; i++) {
    const char *name = (const char *)l->all + at + 17;
    unsigned len = strlen(name), size = (24 + len + 7) & ~7u;
    if (i >= from) {
      if (used + size > cap) break;
      memset(out + used, 0, size);
      set64(out + used, i + 2);
      set64(out + used + 8, i + 1);
      set32(out + used + 16, len);
      set32(out + used + 20, l->all[at] == 'd' ? 4 : 8);
      memcpy(out + used + 24, name, len);
      used += size;
    }
    at += 18 + len;
  }
  return used;
}

// What a rename took with it: the file or folder and all that is below.
static void renamed(const char *from, const char *to) {
  size_t a = strlen(from), b = strlen(to);
  for (long i = 2; i < NODES; i++) {
    char *old = node_path[i];
    if (!old || strncmp(old, from, a) || (old[a] && old[a] != '/')) continue;
    size_t rest = strlen(old + a) + 1;
    char *now = malloc(b + rest);
    memcpy(now, to, b);
    memcpy(now + b, old + a, rest);
    free(old);
    node_path[i] = now;
  }
}

static int mounted_bucket(const char *place, const char *mode, unsigned owner, const char *index) {
  static byte in[PIECE + 4096], out[PIECE];
  static char path[4096], to[4096], options[256], layers[48], lower[64], upper[64], work[64];
  int overlay = !strcmp(mode, "overlay"), read_only = strcmp(mode, "writeback") != 0;
  umount2(place, 2); // what an earlier one left
  folders_to(place);
  const char *at = place;
  // An overlay is the guest's own, as vibemon's is: the store's folder below,
  // read-only, and what the machine writes above, on its disk.
  if (overlay) {
    snprintf(layers, sizeof layers, "/var/lib/microvm/s3/%s", index);
    snprintf(lower, sizeof lower, "%s/lower", layers);
    snprintf(upper, sizeof upper, "%s/upper", layers);
    snprintf(work, sizeof work, "%s/work", layers);
    folders_to(layers);
    // A disk that is itself a layer cannot hold one; memory does then.
    long seen[32];
    if (!statfs(layers, seen) && seen[0] == 0x794c7630 && mount("tmpfs", layers, "tmpfs", 0, 0)) return failed("mount", layers);
    umount2(lower, 2);
    folders_to(lower), folders_to(upper), folders_to(work);
    at = lower;
  }
  int fuse = open("/dev/fuse", RDWR | CLOEXEC);
  if (fuse < 0) return failed("open", "/dev/fuse");
  snprintf(options, sizeof options, "fd=%u,rootmode=40000,user_id=0,group_id=0,allow_other", fuse);
  if (mount("bucket", at, "fuse.microvm", MS_NOSUID | MS_NODEV | (read_only ? MS_RDONLY : 0), options)) return failed("mount", at);
  node_path[1] = "";
  // Mounting the overlay asks this very file system about its folder, so
  // another process does it, and says here whether it went.
  int mounting[2] = {-1, -1};
  if (!overlay) ask('!', 0, 0, "", "", 0, 0, 0, 0);
  else {
    if (pipe2(mounting, CLOEXEC)) return failed("open", "a pipe");
    if (!fork()) {
      close(fuse);
      chmod(upper, 0777);
      snprintf(options, sizeof options, "lowerdir=%s,upperdir=%s,workdir=%s", lower, upper, work);
      byte went = !mount("overlay", place, "overlay", MS_NOSUID | MS_NODEV, options);
      write(mounting[1], &went, 1);
      _exit(0);
    }
    close(mounting[1]);
  }
  for (;;) {
    if (mounting[0] >= 0) {
      struct { int fd; short events, revents; } w[2] = {{fuse, IN, 0}, {mounting[0], IN, 0}};
      if (poll(w, 2, -1) <= 0) continue;
      if (w[1].revents) {
        byte went = 0;
        read(mounting[0], &went, 1);
        close(mounting[0]);
        mounting[0] = -1;
        if (!went) { complain("mount", place); return 1; }
        ask('!', 0, 0, "", "", 0, 0, 0, 0);
      }
      if (!w[0].revents) continue;
    }
    long got = read(fuse, in, sizeof in - 1);
    if (got < 0 && (*__errno_location() == 4 /* interrupted */ || *__errno_location() == 2 /* taken back */)) continue;
    if (got < 40) return 0; // unmounted
    in[got] = 0;
    unsigned what = u32_at(in + 4), n = 0;
    unsigned long unique = u64_at(in + 8), node = u64_at(in + 16);
    byte *body = in + 40;
    const char *here = node < NODES && node_path[node] ? node_path[node] : 0;
    int e = 0;
    byte *said = 0;
    unsigned said_n = 0;
    memset(out, 0, 256);
    if (what == 2) { forget(node, u64_at(body)); continue; }
    if (what == 42) { for (unsigned i = 0; i < u32_at(body); i++) forget(u64_at(body + 8 + 16 * i), u64_at(body + 16 + 16 * i)); continue; }
    if (what == 36) continue; // interrupt: the question is under way and will be answered
    if (what == 26) { // init
      set32(out, 7);
      set32(out + 4, u32_at(body + 4) < 31 ? u32_at(body + 4) : 31);
      set32(out + 8, PIECE);
      set32(out + 12, u32_at(body + 12) & 1); // reads side by side
      set32(out + 20, PIECE); // the most in one write
      set32(out + 24, 1);
      n = 64;
    } else if (!here) e = 2;
    else if (what == 1) { // lookup
      if (!join_path(path, here, (char *)body)) e = 36; else e = entry_of(path, owner, out), n = 128;
    } else if (what == 3 || what == 4) { // getattr, setattr
      if (what == 4 && u32_at(body) & 8) e = ask('t', u64_at(body + 16), 0, here, "", 0, 0, 0, 0);
      // Mode, owner and time are metadata of the object.
      if (what == 4 && !e && u32_at(body) & (1 | 2 | 4 | 32 | 256)) {
        byte set[24];
        set32(set, u32_at(body)), set32(set + 4, u32_at(body + 68)), set32(set + 8, u32_at(body + 76)), set32(set + 12, u32_at(body + 80));
        set64(set + 16, u64_at(body + 40));
        e = ask('a', 0, 0, here, "", set, 24, 0, 0);
      }
      if (!e) e = ask('s', 0, 0, here, "", 0, 0, &said, &said_n);
      if (!e && said_n >= 17) attributes(out + 16, node, said, said_n, owner), n = 104;
    } else if (what == 27) { // opendir
      struct listing *l = malloc(sizeof *l);
      e = ask('l', 0, 0, here, "", 0, 0, &l->all, &l->n);
      if (e) free(l->all), free(l); else set64(out, (unsigned long)l), n = 16;
    } else if (what == 28) { // readdir
      unsigned cap = u32_at(body + 16);
      n = entries((struct listing *)u64_at(body), u64_at(body + 8), out, cap < sizeof out ? cap : sizeof out);
    } else if (what == 29) { // releasedir
      struct listing *l = (struct listing *)u64_at(body);
      free(l->all), free(l);
    } else if (what == 14) n = 16; // open: all is asked of the host by name
    else if (what == 15) { // read
      unsigned want = u32_at(body + 16);
      e = ask('r', u64_at(body + 8), want < PIECE ? want : PIECE, here, "", 0, 0, &said, &said_n);
      if (!e) { n = said_n < PIECE ? said_n : PIECE; memcpy(out, said, n); }
    } else if (what == 16) { // write
      unsigned size = u32_at(body + 16);
      e = ask('w', u64_at(body + 8), 0, here, "", body + 40, size, 0, 0);
      set32(out, size), n = 8;
    } else if (what == 25 || what == 20) e = ask('f', 0, 0, here, "", 0, 0, 0, 0); // flush, fsync
    else if (what == 18) e = ask('z', 0, 0, here, "", 0, 0, 0, 0); // release
    else if (what == 35) { // create
      if (!join_path(path, here, (char *)body + 16)) e = 36;
      else {
        // The mode asked for, and who asks.
        byte made[12];
        set32(made, u32_at(body + 4)), set32(made + 4, u32_at(in + 24)), set32(made + 8, u32_at(in + 28));
        if (!(e = ask('c', 0, 0, path, "", made, 12, 0, 0))) e = entry_of(path, owner, out), n = 144;
      }
    } else if (what == 9) { // mkdir
      if (!join_path(path, here, (char *)body + 8)) e = 36;
      else {
        byte made[12];
        set32(made, u32_at(body)), set32(made + 4, u32_at(in + 24)), set32(made + 8, u32_at(in + 28));
        if (!(e = ask('m', 0, 0, path, "", made, 12, 0, 0))) e = entry_of(path, owner, out), n = 128;
      }
    } else if (what == 10 || what == 11) { // unlink, rmdir
      if (!join_path(path, here, (char *)body)) e = 36; else e = ask(what == 10 ? 'u' : 'd', 0, 0, path, "", 0, 0, 0, 0);
    } else if (what == 12 || what == 45) { // rename
      unsigned long into = u64_at(body);
      const char *old = (char *)body + (what == 12 ? 8 : 16), *new = old + strlen(old) + 1;
      unsigned flags = what == 45 ? u32_at(body + 8) : 0;
      if (flags & ~1u) e = 22; // only "do not replace"
      else if (into >= NODES || !node_path[into] || !join_path(path, here, old) || !join_path(to, node_path[into], new)) e = 2;
      // The kernel keeps the numbers under the new names.
      else if (!(e = ask('n', 0, flags, path, to, 0, 0, 0, 0))) renamed(path, to);
    } else if (what == 17) { // statfs: a store has no size
      set64(out, 1ul << 30), set64(out + 8, 1ul << 30), set64(out + 16, 1ul << 30);
      set64(out + 24, 1 << 20), set64(out + 32, 1 << 20);
      set32(out + 40, 4096), set32(out + 44, 255), set32(out + 48, 4096);
      n = 80;
    } else if (what == 38) return 0; // destroy
    else if (what == 5 || what == 6 || what == 8 || what == 13) e = 1; // no links or devices in a store
    else e = 38;
    free(said);
    answer_kernel(fuse, unique, e, out, e ? 0 : n);
  }
}

// Whether `name` can be started here: 0 yes, 1 there is no such program, 2 it
// may not be run. The search is execvp's.
static int can_run(const char *name) {
  if (strstr(name, "/")) {
    if (!access(name, 1)) return is_folder(name) ? 2 : 0;
    return *__errno_location() == 2 ? 1 : 2;
  }
  const char *at = getenv("PATH");
  int denied = 0;
  static char path[4400];
  size_t k = strlen(name);
  while (at && *at) {
    size_t n = 0;
    while (at[n] && at[n] != ':') n++;
    if (n + k + 2 < sizeof path) {
      memcpy(path, at, n);
      path[n] = '/';
      memcpy(path + n + 1, name, k + 1);
      if (!access(path, 1) && !is_folder(path)) return 0;
      denied |= *__errno_location() == 13;
    }
    at += n + (at[n] == ':');
  }
  return denied ? 2 : 1;
}

static int ourselves(char **w) {
  static char path[4400];
  if (!strcmp(w[0], "\1can-run") && w[1]) return can_run(w[1]);
  if (!strcmp(w[0], "\1give") && w[1]) { size_t n = strlen(w[1]); if (n > 4000) return 1; memcpy(path, w[1], n + 1); while (n > 1 && path[n - 1] == '/') path[--n] = 0; return give(path, n, n); }
  if (!strcmp(w[0], "\1take") && w[1] && w[1][0] && w[2] && w[3]) return take(w[1], w[2], w[3], w[4] != 0);
  if (!strcmp(w[0], "\1unpack") && w[1]) return unpack_archive(w[1], w[2] != 0);
  if (!strcmp(w[0], "\1folder") && w[1]) { folders_to(w[1]); return !is_folder(w[1]); }
  if (!strcmp(w[0], "\1sync")) { sync(); return 0; }
  if (!strcmp(w[0], "\1join") && w[1]) return join_port(atoi(w[1]), w[2] != 0);
  if (!strcmp(w[0], "\1egress")) return egress();
  if (!strcmp(w[0], "\1volume") && w[1] && w[2] && w[3]) return given_volume(w[1], w[2], atoi(w[3]));
  if (!strcmp(w[0], "\1mount") && w[1] && w[2] && w[3] && w[4]) return mounted_bucket(w[1], w[2], atoi(w[3]), w[4]);
  if (!strcmp(w[0], "\1freeze") && w[1]) return all_programs(atoi(w[1]), w[2] && !strcmp(w[2], "hierarchy"), w[2] && w[3] ? atoi(w[3]) : 0, w[2] && w[3] && w[4] ? atoi(w[4]) : 0);
  if (!strcmp(w[0], "\1fsfreeze") && w[1]) return disk_writes(atoi(w[1]));
  if (!strcmp(w[0], "\1cpus") && w[1]) return processors(atoi(w[1]));
  if (!strncmp(w[0], "\1file-", 6)) return files(w[0] + 6, w + 1);
  if (!strcmp(w[0], "\1watch")) return watch(w + 1);
  if (!strcmp(w[0], "\1metrics")) return metrics();
  return 127;
}

// Commands -----------------------------------------------------------------------

enum { CHANNELS = 255, ROOM = 1 << 18, TERMINAL = 2 };

struct channel {
  int used, child, in, out, err, over, code, held, last; // `last`: no more input comes
  int signalled; // ended by a signal, not by its own exit
  int ours; // run by the host for its own use, and waited for by it
  char *input;
  unsigned at, len;
};
static struct channel all[CHANNELS];
static unsigned user;
static int bell[2];

static void ring(int number) { (void)number; write(bell[1], "", 1); }

struct watched { int fd; short events, revents; };

static void size_to(int fd, const byte *b) { unsigned short w[4] = {b[0] | b[1] << 8, b[2] | b[3] << 8, 0, 0}; ioctl(fd, 0x5414, w); }

static char *next(char **at, char *end) {
  char *s = *at;
  if (s >= end) return end;
  *at = s + strlen(s) + 1;
  return s;
}

// Body: flags, rows and columns, then words that each end in a zero byte: who
// runs it (empty for the user of the Mac), the folder, the environment, an empty word, the command.
static void start(int id, char *body, unsigned n) {
  struct channel *c = &all[id];
  if (id >= CHANNELS || c->used || n < 6) return;
  int flags = body[0], in[2] = {-1, -1}, out[2] = {-1, -1}, err[2] = {-1, -1}, tty = -1;
  char *end = body + n, *at = body + 5, *who = next(&at, end), *folder = next(&at, end);
  static char home[208];
  unsigned uid = user, gid = user;
  memcpy(home, "HOME=/tmp", 10);
  int known = !who[0] || who_is(who, &uid, &gid, home + 5);
  static char *env[1024], *command[4096];
  int envs = 0, argc = 0;
  for (char *e; *(e = next(&at, end)) && envs < 1000; ) env[envs++] = e;
  // Who the command is, as envd tells it.
  static char as_user[80], logname[80], shell[220], number[16], theirs[208];
  char name[64];
  unsigned u, g;
  name_of("/etc/passwd", uid, name, sizeof name);
  snprintf(number, sizeof number, "%u", uid);
  memcpy(login_shell, "/bin/sh", 8);
  look_up("/etc/passwd", number, strlen(number), &u, &g, theirs);
  snprintf(as_user, sizeof as_user, "USER=%s", name);
  snprintf(logname, sizeof logname, "LOGNAME=%s", name);
  snprintf(shell, sizeof shell, "SHELL=%s", login_shell);
  char *usual[] = {"PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", home, "LANG=C.UTF-8", as_user, logname, shell, 0};
  int given = envs;
  for (char **u = usual; *u; u++) {
    size_t k = 0;
    int have = 0;
    while ((*u)[k] != '=') k++;
    for (int i = 0; i < given; i++) have |= !strncmp(env[i], *u, k + 1);
    if (!have) env[envs++] = *u;
  }
  env[envs] = 0;
  while (at < end && argc < 4095) command[argc++] = next(&at, end);
  command[argc] = 0;
  if (!argc) return;
  if (known && !uid && (flags & (32 | 4)) == 32 && !strcmp(command[0], "\1collapse")) {
    char reply[256];
    int n = collapse_pages(reply, sizeof reply);
    if (n <= 0 || n >= sizeof reply) { tell('x', id, "\1", 1); return; }
    tell('o', id, reply, n);
    tell('x', id, "\0", 1);
    return;
  }
  if (flags & TERMINAL) {
    int zero = 0;
    in[1] = open("/dev/ptmx", RDWR | NOCTTY | CLOEXEC);
    ioctl(in[1], 0x40045431, &zero);
    tty = ioctl(in[1], 0x5441, RDWR | NOCTTY | CLOEXEC);
    if (tty < 0) { tell('e', id, "microvm: no terminal\n", 21); tell('x', id, "\x7d", 1); close(in[1]); return; }
    fchown(tty, uid, 5);
    size_to(in[1], (byte *)body + 1);
    out[0] = in[1];
  } else { pipe2(in, CLOEXEC); pipe2(out, CLOEXEC); pipe2(err, CLOEXEC); }
  int child = fork();
  if (!child) {
    setsid();
    signal(17, (void (*)(int))0); signal(13, (void (*)(int))0);
    dup2(tty < 0 ? in[0] : tty, 0); dup2(tty < 0 ? out[1] : tty, 1); dup2(tty < 0 ? err[1] : tty, 2);
    if (tty >= 0) ioctl(0, 0x540e, 0);
    // What the server runs for itself stays outside, and so does a builtin.
    if (groups[0] && (flags & (32 | 4)) != 32 && command[0][0] != 1) {
      char procs[256];
      snprintf(procs, sizeof procs, "%s/%s/cgroup.procs", groups, tty < 0 ? "user" : "ptys");
      put(procs, "0", 1);
    }
    if (setgroups(0, 0)) _exit(125);
    if (!known) { complain("find the user", who); _exit(125); }
    if (setgid(gid) || setuid(uid)) _exit(125);
    if (chdir(folder)) { complain("enter", folder); _exit(125); }
    environ = env;
    if (command[0][0] == 1) {
      // No other program starts, so nothing closes these for us, and our own
      // input would never end.
      for (int i = 3; i < 4 + 3 * CHANNELS + 8; i++) close(i);
      _exit(ourselves(command));
    }
    execvp(command[0], command);
    complain("run", command[0]);
    _exit(127);
  }
  close(in[0]); close(out[1]); close(err[1]); close(tty);
  memset(c, 0, sizeof *c);
  c->ours = (flags & (32 | 4)) == 32;
  c->used = 1; c->child = child; c->in = in[1]; c->out = out[0]; c->err = err[0];
  c->input = malloc(ROOM);
  // envd names a process by its own number.
  unsigned pid = child;
  tell('P', id, &pid, 4);
}

static void close_input(struct channel *c, int id) {
  if (c->in < 0) return;
  if (c->in == c->out) { // a terminal ends its input with a sign
    write(c->in, "\4", 1);
    c->last = 0;
    return;
  }
  close(c->in);
  c->in = -1;
  // What did not fit is gone; the host may go on.
  unsigned left = c->len - c->at;
  if (left) tell('c', id, &left, 4);
  c->at = c->len = 0;
}

// Passes on what is there; false once there is no more to come.
static int pass(int id, int from, char kind) {
  static char piece[32768];
  long k = read(from, piece, sizeof piece);
  if (k > 0) tell(kind, id, piece, k);
  return k > 0;
}

// What a command left running may hold its pipes open, so only what is there is read.
static void finish(int id) {
  struct channel *c = &all[id];
  int from[2] = {c->out, c->err};
  for (int i = 0; i < 2; i++) {
    struct watched w = {from[i], IN, 0};
    while (w.fd >= 0 && poll(&w, 1, 0) > 0 && pass(id, w.fd, i ? 'e' : 'o')) {}
  }
  if (c->in >= 0 && c->in != c->out) close(c->in);
  close(c->out); close(c->err);
  free(c->input);
  char how[2] = {c->code, c->signalled};
  c->used = 0;
  tell('x', id, how, 2);
}

// After a pause, and in a copy, the host end of what the host ran for itself is
// gone. Those end now, or they would hold their channels for good.
static void drop_ours(void) {
  for (int i = 0; i < CHANNELS; i++) {
    struct channel *c = &all[i];
    if (!c->used || !c->ours) continue;
    int how;
    kill(-c->child, KILL);
    waitpid(c->child, &how, 0);
    if (c->in >= 0 && c->in != c->out) close(c->in);
    close(c->out);
    close(c->err);
    free(c->input);
    c->used = 0;
  }
}

static void listen_to_host(void) {
  byte head[6];
  if (!fill(line, (char *)head, 6)) end();
  int id = head[1];
  unsigned n = head[2] | head[3] << 8 | head[4] << 16 | (unsigned)head[5] << 24;
  if (n >= sizeof words || !fill(line, words, n)) end();
  words[n] = 0;
  struct channel *c = id < CHANNELS ? &all[id] : 0;
  if (head[0] == 'r') return start(id, words, n);
  if (head[0] == 'w' && n == 46) {
    drop_ours();
    const char *trouble = wake((byte *)words);
    if (trouble) tell('f', 0, trouble, strlen(trouble)); else tell('y', 0, 0, 0);
    return;
  }
  if (!c || !c->used) return;
  if (head[0] == 'k') kill(-c->child, n ? words[0] : KILL);
  if (head[0] == 'z' && n == 4 && c->in >= 0) size_to(c->in, (byte *)words);
  if (head[0] == 'h') c->held = 1;
  if (head[0] == 'g') c->held = 0;
  if (head[0] == 'i') {
    if (!n) { c->last = 1; if (c->at == c->len) close_input(c, id); return; }
    if (c->in < 0) { tell('c', id, &n, 4); return; }
    if (c->at) { for (unsigned i = c->at; i < c->len; i++) c->input[i - c->at] = c->input[i]; c->len -= c->at; c->at = 0; }
    if (c->len + n > ROOM) end(); // the host keeps to what it was allowed
    memcpy(c->input + c->len, words, n);
    c->len += n;
  }
}

_Noreturn static void serve(void) {
  static struct watched w[2 + 3 * CHANNELS];
  pipe2(bell, CLOEXEC | NONBLOCK);
  signal(17, ring);
  signal(13, (void (*)(int))1);
  tell('y', 0, 0, 0);
  for (;;) {
    w[0] = (struct watched){line, IN, 0};
    w[1] = (struct watched){bell[0], IN, 0};
    for (int i = 0; i < CHANNELS; i++) {
      struct channel *c = &all[i];
      struct watched *v = &w[2 + 3 * i];
      v[0].fd = v[1].fd = v[2].fd = -1;
      if (!c->used) continue;
      if (c->at < c->len) v[0] = (struct watched){c->in, OUT, 0};
      if (!c->held) { v[1] = (struct watched){c->out, IN, 0}; v[2] = (struct watched){c->err, IN, 0}; }
    }
    if (poll(w, 2 + 3 * CHANNELS, -1) < 0) continue;
    if (w[1].revents) { char rung[64]; while (read(bell[0], rung, sizeof rung) > 0) {} }
    for (int i = 0; i < CHANNELS; i++) {
      struct channel *c = &all[i];
      struct watched *v = &w[2 + 3 * i];
      if (!c->used) continue;
      if (v[1].fd >= 0 && v[1].revents && !pass(i, c->out, 'o')) { if (c->in == c->out) c->in = -1; close(c->out); c->out = -1; }
      if (v[2].fd >= 0 && v[2].revents && !pass(i, c->err, 'e')) { close(c->err); c->err = -1; }
      if (v[0].fd >= 0 && v[0].revents && c->in >= 0) {
        // A pipe that can take anything takes this much without waiting.
        unsigned part = c->len - c->at < 4096 ? c->len - c->at : 4096;
        long k = write(c->in, c->input + c->at, part);
        if (k > 0) { unsigned did = k; c->at += did; tell('c', i, &did, 4); }
        if (k <= 0) close_input(c, i); else if (c->last && c->at == c->len) close_input(c, i);
      }
    }
    for (int who, one; (who = waitpid(-1, &one, 1)) > 0; )
      for (int i = 0; i < CHANNELS; i++)
        if (all[i].used && all[i].child == who) { all[i].over = 1; all[i].signalled = !!(one & 127); all[i].code = one & 127 ? 128 + (one & 127) : one >> 8 & 255; }
    for (int i = 0; i < CHANNELS; i++) if (all[i].used && all[i].over && !all[i].held) finish(i);
    if (w[0].revents) listen_to_host();
  }
}

// An image with systemd or OpenRC has it as its first process, which its services
// and their tools expect, and this program goes on as a process beside it. Told
// by what the image holds; `ready` is there once the init takes orders.
static void hand_to_init(const char *init, const char *ready) {
  if (!init) return;
  if (fork() > 0) {
    close(line);
    char *words[2] = {(char *)init, 0};
    execvp(init, words);
    // It cannot be run. The first process must not end, so it only reaps.
    for (;;) waitpid(-1, 0, 0);
  }
  setsid();
  beside = getpid();
  put("/proc/self/oom_score_adj", "-1000", 5);
  byte s[256];
  for (int i = 0; i < 200 && stat(ready, s); i++) poll(0, 0, 50);
}

// What the machine is made of, each part ending in a zero byte: the user;
// "disk", "own" or ""; "net" or ""; then the places of the folders. Gives the
// second.
static char *read_setup(char *at, char *stop) {
  user = atoi(next(&at, stop));
  char *disk = next(&at, stop);
  has_net = !strcmp(next(&at, stop), "net");
  while (at < stop && share_count < 17) {
    struct share *s = &shares[share_count];
    memcpy(s->tag, "share0", 7);
    if (share_count < 10) s->tag[5] = '0' + share_count; else { s->tag[5] = '1'; s->tag[6] = '0' + share_count - 10; s->tag[7] = 0; }
    s->path = next(&at, stop);
    share_count++;
  }
  return disk;
}

static int join_network(void);

// In a system that a firmware started, this program is one of its services: the
// disk is mounted and the init runs. It says that it listens, is told how the
// machine is made, and goes on as beside an init.
_Noreturn static void service(void) {
  static char setup[1 << 17];
  byte head[6];
  // What a firmware put on this line comes before; the host passes over it.
  whole(line, "==microvm-service==", 19);
  if (!fill(line, (char *)head, 6) || head[0] != 'm') end();
  unsigned n = head[2] | head[3] << 8 | head[4] << 16 | (unsigned)head[5] << 24;
  if (n >= sizeof setup || !fill(line, setup, n)) end();
  read_setup(setup, setup + n);
#ifndef STANDIN
  const char *trouble = mount_shares() ? "cannot mount the folders" : has_net && join_network() ? "the network gives no address" : 0;
  if (trouble) { tell('f', 0, trouble, strlen(trouble)); end(); }
  beside = getpid();
  put("/proc/self/oom_score_adj", "-1000", 5);
  byte there[256];
  if (!stat("/sys/fs/cgroup/cgroup.controllers", there)) program_groups("/sys/fs/cgroup");
#endif
  serve();
}

#ifdef STANDIN
// Run by standin/vm.c on Linux, as a plain process: nothing is mounted, and the
// line to the host is handed to us.
int main(int argc, char **argv) {
  line = 3;
  user = 1000;
  has_net = argc > 1 && !strcmp(argv[1], "net");
  test_disk = getenv("MV_FREEZE");
  test_cpus = getenv("MV_CPUS");
  test_volumes = getenv("MV_VOLUMES");
  // A control group that a test made: each machine takes a folder in it.
  const char *top = getenv("MV_CGROUP");
  // Or the top one itself, where a test has a real init's groups beside them.
  const char *whole = getenv("MV_CGROUP_TOP");
  if (whole && *whole) program_groups(whole), top = 0;
  for (int i = 0; top && i < 1000; i++) {
    char mine[200];
    snprintf(mine, sizeof mine, "%s/mv%u", top, getpid() * 1000 + i);
    if (mkdir(mine, 0755)) continue;
    program_groups(mine);
    break;
  }
  // A test puts a program here to stand for the init of an image.
  const char *init = getenv("MV_INIT");
  byte s[256];
  if (init && !stat(init, s)) hand_to_init(init, "/tmp/fake-init.up");
  if (argc > 1 && !strcmp(argv[1], "service")) service();
  serve();
}
#else
// With a balloon, part of the memory can be taken back: a compressed swap in
// what is left lets programs go on where they would be killed. Nothing when the
// kernel has no zram.
static void compressed_swap(void) {
  static char cmdline[4096];
  static unsigned char head[1 << 16];
  int in = open("/proc/cmdline", RDONLY | CLOEXEC);
  long n = read(in, cmdline, sizeof cmdline - 1);
  close(in);
  if (n <= 0 || !strstr(cmdline, "microvm.zram=1")) return;
  unsigned long page = getpagesize(), pages = 0;
  if (page > sizeof head) return;
  // Half of the memory the machine has, counted in pages.
  unsigned long bytes = sysconf(PHYS_PAGES) * page / 2;
  pages = bytes / page;
  char size[32];
  size_t len = 0;
  for (unsigned long v = bytes; v; v /= 10) len++;
  unsigned long v = bytes;
  for (size_t i = len; i--; v /= 10) size[i] = '0' + v % 10;
  // /sys is read-only for programs of the machine.
  mount("sysfs", "sys", "sysfs", MS_REMOUNT | MS_NOSUID | MS_NODEV, 0);
  int sized = pages >= 16 && put("/sys/block/zram0/disksize", size, len) == (long)len;
  mount("sysfs", "sys", "sysfs", MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, 0);
  if (!sized) return;
  // The header that mkswap writes: version 1, the last page, and the mark.
  *(unsigned *)(head + 1024) = 1;
  *(unsigned *)(head + 1028) = pages - 1;
  memcpy(head + page - 10, "SWAPSPACE2", 10);
  int out = open("/dev/zram0", RDWR | CLOEXEC);
  long wrote = write(out, head, page);
  close(out);
  if (wrote != (long)page || swapon("/dev/zram0", 0)) return;
  int log = open("/dev/kmsg", RDWR | CLOEXEC);
  say(log, "<2>microvm: compressed swap is on\n");
  close(log);
}

int main(int argc, char **argv) {
  static char setup[1 << 17];
  if (argc > 1 && !strcmp(argv[1], "service")) {
    // The port appears when its driver does.
    for (int i = 0; i < 600 && (line = open("/dev/hvc1", RDWR | NOCTTY | CLOEXEC)) < 0; i++) poll(0, 0, 100);
    if (line < 0) return 1;
    char tty[256];
    tcgetattr(line, tty); cfmakeraw(tty); tcsetattr(line, 0, tty);
    service();
  }
  system_folders("/");
  compressed_swap();
  for (int i = 0; i < 3; i++) open("/dev/null", RDWR);
  const char *port = getenv("microvm_serial") ? "/dev/ttyS1" : "/dev/hvc1";
  line = open(port, RDWR | NOCTTY | CLOEXEC);
  char tty[256];
  tcgetattr(line, tty); cfmakeraw(tty); tcsetattr(line, 0, tty);

  // the user; "disk", "own" or ""; "net" or ""; then the places of the folders
  int in = open("/setup", RDONLY | CLOEXEC);
  long n = 0, got;
  while ((got = read(in, setup + n, sizeof setup - 1 - n)) > 0) n += got;
  close(in);
  char *disk = read_setup(setup, setup + n);

  if (disk[0]) {
    mkdir("/lower", 0755); mkdir("/over", 0755); mkdir("/root", 0755);
    root = "/root";
    if (!strcmp(disk, "own")) need(mount("/dev/vda", "/root", "ext4", 0, 0), "cannot mount the disk");
    else {
      need(mount("/dev/vda", "/lower", "ext4", MS_RDONLY, "noload"), "cannot mount the disk");
      mount("tmpfs", "/over", "tmpfs", 0, 0);
      mkdir("/over/up", 0755); mkdir("/over/work", 0755);
      need(mount("overlay", "/root", "overlay", 0, "lowerdir=/lower,upperdir=/over/up,workdir=/over/work"), "cannot layer the disk");
    }
    system_folders(root);
  }
  chdir(root);
  need(chroot("."), "cannot enter the disk");
  mkdir("/root", 0700);
  need(mount_shares(), "cannot mount the folders");
  bring_up("lo");
  if (has_net) need(join_network(), "the network gives no address");
  byte s[256];
  if (!stat("/usr/lib/systemd/systemd", s)) hand_to_init("/usr/lib/systemd/systemd", "/run/systemd/private");
  else if (!stat("/lib/systemd/systemd", s)) hand_to_init("/lib/systemd/systemd", "/run/systemd/private");
  else if (!stat("/sbin/openrc", s)) hand_to_init("/sbin/init", "/run/openrc/softlevel");
  serve();
}
#endif
