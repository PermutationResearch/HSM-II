// The first program of the guest. It mounts what the host shared and runs the
// commands the host sends, several at once, each on a channel of its own.
// Built without headers: the Mac has none for Linux, only Rust's musl library.
typedef unsigned long size_t;
typedef unsigned char byte;
extern int mkdir(const char *, unsigned), mount(const char *, const char *, const char *, unsigned long, const void *), umount2(const char *, int);
extern int open(const char *, int, ...), close(int), dup2(int, int), chroot(const char *), chdir(const char *), pipe2(int *, int), unlink(const char *);
extern int symlink(const char *, const char *), chmod(const char *, unsigned), lstat(const char *, void *), stat(const char *, void *), fchown(int, unsigned, unsigned);
extern long read(int, void *, size_t), write(int, const void *, size_t), readlink(const char *, char *, size_t);
extern int fork(void), setsid(void), setgroups(size_t, const unsigned *), setgid(unsigned), setuid(unsigned), execvp(const char *, char *const[]);
extern int waitpid(int, int *, int), kill(int, int), reboot(int), poll(void *, unsigned long, int), ioctl(int, int, ...), clock_settime(int, const long *);
extern int tcgetattr(int, void *), tcsetattr(int, int, const void *), atoi(const char *);
extern int socket(int, int, int), connect(int, const void *, unsigned), bind(int, const void *, unsigned), setsockopt(int, int, int, const void *, unsigned), shutdown(int, int);
extern long sendto(int, const void *, size_t, int, const void *, unsigned);
extern void cfmakeraw(void *), sync(void), _exit(int), *malloc(size_t), free(void *), *opendir(const char *), *readdir(void *), (*signal(int, void (*)(int)))(int);
extern void *memcpy(void *, const void *, size_t), *memset(void *, int, size_t);
extern size_t strlen(const char *);
extern int strcmp(const char *, const char *), strncmp(const char *, const char *, size_t), closedir(void *);
extern int rmdir(const char *), link(const char *, const char *), mknod(const char *, unsigned, unsigned long), lchown(const char *, unsigned, unsigned), utimensat(int, const char *, const long *, int);
extern char **environ;

enum { RDONLY = 0, WRONLY = 1, RDWR = 2, CREATE = 0100, EXCL = 0200, NOCTTY = 0400, NONBLOCK = 04000, CLOEXEC = 02000000 };
enum { MS_RDONLY = 1, MS_NOSUID = 2, MS_NODEV = 4, MS_REMOUNT = 32, KILL = 9, POWER_OFF = 0x4321fedc, IN = 1, OUT = 4 };

static char words[1 << 20];
static const char *root = "/";
static int line, has_net;

static void say(int out, const char *text) { write(out, text, strlen(text)); }

_Noreturn static void end(void) {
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

static void system_folders(const char *at) {
  chdir(at);
  mkdir("proc", 0755); mkdir("sys", 0755); mkdir("dev", 0755); mkdir("tmp", 01777);
  mount("proc", "proc", "proc", MS_NOSUID | MS_NODEV, 0);
  mount("sysfs", "sys", "sysfs", MS_NOSUID | MS_NODEV | MS_RDONLY, 0);
  mount("devtmpfs", "dev", "devtmpfs", MS_NOSUID, 0);
  mkdir("dev/pts", 0755);
  mount("devpts", "dev/pts", "devpts", MS_NOSUID, "mode=620,ptmxmode=666");
  mount("tmpfs", "tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777");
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
  for (int i = 0; i < n; i++) put("/sys/bus/virtio/drivers/virtiofs/bind", gone[i], strlen(gone[i]));
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, 0);
  return mount_shares();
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

static void address(int s, int what, const byte *ip) {
  struct request r = {"eth0"};
  r.u.at.family = 2;
  memcpy(r.u.at.ip, ip, 4);
  ioctl(s, what, &r);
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
  address(s, 0x8916, leave + 16);
  if (option(leave, 1)) address(s, 0x891c, option(leave, 1));
  if (option(leave, 3)) {
    struct { unsigned long pad; byte to[16], gate[16], mask[16]; unsigned short flags; short pad2; unsigned long pad3[4]; } way;
    memset(&way, 0, sizeof way);
    way.to[0] = way.gate[0] = way.mask[0] = 2;
    memcpy(way.gate + 4, option(leave, 3), 4);
    way.flags = 3;
    ioctl(s, 0x890b, &way);
  }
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
  unsigned mode; memcpy(&mode, s + 16, 4);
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
  memcpy(&mode, s + 16, 4);
  return (mode & 0170000) == 0040000;
}

// Users --------------------------------------------------------------------------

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

static int skip(unsigned long n) {
  static char piece[65536];
  while (n) { size_t k = n < sizeof piece ? n : sizeof piece; if (!fill(0, piece, k)) return 0; n -= k; }
  return 1;
}

// Unpacks a tar archive from the input into a folder. A name that starts with
// ".wh." removes the rest of it, as layers of images do. Links on the disk are
// followed: all of this is the machine's own.
static int unpack(const char *to) {
  static char path[4200], linked[4200], name[4200], link_name[4200], pax[1 << 16], piece[65536];
  byte head[512];
  int long_name = 0, long_link = 0, bad = 0, blank = 0;
  unsigned long big = 0;
  int has_big = 0;
  size_t top = strlen(to);
  if (top > 100) return 1;
  if (top == 1) top = 0;
  memcpy(path, to, top); memcpy(linked, to, top);
  while (fill(0, (char *)head, 512)) {
    if (!head[0]) { if (++blank == 2) return skip(1 << 30), bad; continue; }
    blank = 0;
    unsigned long size = has_big ? big : number_of(head + 124, 12), rest = (512 - size % 512) % 512;
    char kind = head[156];
    if (kind == 'L' || kind == 'K') {
      if (size > 4096) return 1;
      char *into = kind == 'L' ? name : link_name;
      if (!fill(0, into, size) || !skip(rest)) return 1;
      into[size] = 0;
      if (kind == 'L') long_name = 1; else long_link = 1;
      continue;
    }
    if (kind == 'x') {
      if (size >= sizeof pax || !fill(0, pax, size) || !skip(rest)) return 1;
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
        at += n;
      }
      continue;
    }
    if (kind == 'g') { if (!skip(size + rest)) return 1; continue; }
    if (!long_name) {
      size_t n = 0;
      if (!strncmp((char *)head + 257, "ustar", 5) && head[345]) { while (n < 155 && head[345 + n]) { name[n] = head[345 + n]; n++; } name[n++] = '/'; }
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
    unsigned uid = number_of(head + 108, 8), gid = number_of(head + 116, 8), mode = number_of(head + 100, 8) & 07777;
    if (kind == '1' || kind == '2') size = rest = 0;
    if (!strncmp(path + last, ".wh.", 4)) {
      if (!strcmp(path + last, ".wh..wh..opq")) {
        path[last - 1] = 0;
        void *d = opendir(last > 1 ? path : "/");
        for (char *e; d && (e = readdir(d)); ) {
          size_t k = strlen(e + 19);
          if (!strcmp(e + 19, ".") || !strcmp(e + 19, "..")) continue;
          path[last - 1] = '/';
          memcpy(path + last, e + 19, k + 1);
          tear_down(path, last + k);
        }
        if (d) closedir(d);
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
    while (size) {
      size_t part = size < sizeof piece ? size : sizeof piece;
      if (!fill(0, piece, part)) return 1;
      if (f >= 0 && !whole(f, piece, part)) { complain("write", path); close(f); return 1; }
      size -= part;
    }
    close(f);
    if (!skip(rest)) return 1;
    if (kind == '1' || failed) continue;
    lchown(path, uid, gid);
    if (kind != '2') chmod(path, mode); // after the owner, which clears setuid
    long when[4] = {0, 0, number_of(head + 136, 12), 0};
    when[0] = when[2];
    utimensat(-100, path, when, 0x100);
  }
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

// Joins the channel to a port of the guest.
static int join_port(int port) {
  static char piece[65536];
  byte to[16] = {2, 0, port >> 8, port, 127, 0, 0, 1};
  int s = socket(2, 1 | CLOEXEC, 0);
  if (connect(s, to, 16)) { say(2, "microvm: nothing listens on that port\n"); return 1; }
  struct { int fd; short events, revents; } w[2] = {{0, IN, 0}, {s, IN, 0}};
  while (w[1].fd >= 0) {
    if (poll(w, 2, -1) <= 0) continue;
    if (w[0].revents) { long n = read(0, piece, sizeof piece); if (n <= 0) { shutdown(s, 1); w[0].fd = -1; } else if (!whole(s, piece, n)) w[0].fd = -1; }
    if (w[1].revents) { long n = read(s, piece, sizeof piece); if (n <= 0) w[1].fd = -1; else if (!whole(1, piece, n)) return 1; }
  }
  return 0;
}

static int ourselves(char **w) {
  static char path[4400];
  if (!strcmp(w[0], "\1give") && w[1]) { size_t n = strlen(w[1]); if (n > 4000) return 1; memcpy(path, w[1], n + 1); while (n > 1 && path[n - 1] == '/') path[--n] = 0; return give(path, n, n); }
  if (!strcmp(w[0], "\1take") && w[1] && w[1][0] && w[2] && w[3]) return take(w[1], w[2], w[3], w[4] != 0);
  if (!strcmp(w[0], "\1unpack") && w[1]) return unpack(w[1]);
  if (!strcmp(w[0], "\1folder") && w[1]) { folders_to(w[1]); return !is_folder(w[1]); }
  if (!strcmp(w[0], "\1sync")) { sync(); return 0; }
  if (!strcmp(w[0], "\1join") && w[1]) return join_port(atoi(w[1]));
  return 127;
}

// Commands -----------------------------------------------------------------------

enum { CHANNELS = 64, ROOM = 1 << 18, TERMINAL = 2 };

struct channel {
  int used, child, in, out, err, over, code, held, last; // `last`: no more input comes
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
  static char *usual[] = {"PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME=/tmp", "LANG=C.UTF-8", 0};
  int given = envs;
  for (char **u = usual; *u; u++) {
    size_t k = 0;
    int have = 0;
    while ((*u)[k] != '=') k++;
    for (int i = 0; i < given; i++) have |= !strncmp(env[i], *u, k + 1);
    if (!have) env[envs++] = u == usual + 1 ? home : *u;
  }
  env[envs] = 0;
  while (at < end && argc < 4095) command[argc++] = next(&at, end);
  command[argc] = 0;
  if (!argc) return;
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
  c->used = 1; c->child = child; c->in = in[1]; c->out = out[0]; c->err = err[0];
  c->input = malloc(ROOM);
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
  char code = c->code;
  c->used = 0;
  tell('x', id, &code, 1);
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
        if (all[i].used && all[i].child == who) { all[i].over = 1; all[i].code = one & 127 ? 128 + (one & 127) : one >> 8 & 255; }
    for (int i = 0; i < CHANNELS; i++) if (all[i].used && all[i].over && !all[i].held) finish(i);
    if (w[0].revents) listen_to_host();
  }
}

int main(void) {
  static char setup[1 << 17];
  system_folders("/");
  for (int i = 0; i < 3; i++) open("/dev/null", RDWR);
  line = open("/dev/hvc1", RDWR | NOCTTY | CLOEXEC);
  char tty[256];
  tcgetattr(line, tty); cfmakeraw(tty); tcsetattr(line, 0, tty);

  // the user; "disk", "own" or ""; "net" or ""; then the places of the folders
  int in = open("/setup", RDONLY | CLOEXEC);
  long n = 0, got;
  while ((got = read(in, setup + n, sizeof setup - 1 - n)) > 0) n += got;
  close(in);
  char *at = setup, *stop = setup + n;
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
  serve();
}
