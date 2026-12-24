// The first program of the guest. It mounts what the host shared, runs one
// command as an ordinary user, reports how it ended and powers off. Without a
// command it stays, and runs what the host sends, one command at a time.
// Built without headers: the Mac has none for Linux, only Rust's musl library.
typedef unsigned long size_t;
extern int mkdir(const char *, unsigned), mount(const char *, const char *, const char *, unsigned long, const void *);
extern int open(const char *, int, ...), close(int), dup2(int, int), chroot(const char *), chdir(const char *);
extern long read(int, void *, size_t), write(int, const void *, size_t);
extern int fork(void), setsid(void), setgroups(size_t, const unsigned *), setgid(unsigned), setuid(unsigned);
extern int execvpe(const char *, char *const[], char *const[]), waitpid(int, int *, int), kill(int, int), reboot(int);
extern int tcgetattr(int, void *), tcsetattr(int, int, const void *), tcdrain(int), atoi(const char *);
extern int pipe(int *), poll(void *, unsigned long, int), umount2(const char *, int), ioctl(int, unsigned long, ...), clock_settime(int, const long *);
extern void cfmakeraw(void *), sync(void), _exit(int);

enum { RDONLY = 0, RDWR = 2, MS_RDONLY = 1, MS_NOSUID = 2, MS_NODEV = 4, MS_REMOUNT = 32, KILL = 9, POWER_OFF = 0x4321fedc };

static char words[1 << 20];

static void say(int out, const char *text) {
  size_t n = 0;
  while (text[n]) n++;
  write(out, text, n);
}

_Noreturn static void end(int out, int code) {
  char line[] = "\0exit 000\n";
  for (int i = 8; i > 5; i--, code /= 10) line[i] = '0' + code % 10;
  write(out, line, sizeof line - 1);
  tcdrain(out);
  sync();
  reboot(POWER_OFF);
  for (;;) waitpid(-1, 0, 0);
}

static void need(int out, int failed, const char *what) {
  if (failed) { say(out, "microvm: cannot "); say(out, what); say(out, "\n"); end(out, 125); }
}

static void system_folders(const char *root) {
  chdir(root);
  mkdir("proc", 0755); mkdir("sys", 0755); mkdir("dev", 0755); mkdir("tmp", 01777); mkdir("work", 0755);
  mount("proc", "proc", "proc", MS_NOSUID | MS_NODEV, 0);
  mount("sysfs", "sys", "sysfs", MS_NOSUID | MS_NODEV | MS_RDONLY, 0);
  mount("devtmpfs", "dev", "devtmpfs", MS_NOSUID, 0);
  mount("tmpfs", "tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777");
}

static char *home_env[] = {"PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME=/tmp", "LANG=C.UTF-8", 0};

static int start(char **command, unsigned user, int out, int err) {
  int child = fork();
  if (child) return child;
  setsid();
  dup2(out, 1); dup2(err, 2);
  for (int i = 3; i < 16; i++) close(i);
  if (chdir("/work") || setgroups(0, 0) || setgid(user) || setuid(user)) _exit(125);
  execvpe(command[0], command, home_env);
  say(2, "microvm: cannot run "); say(2, command[0]); say(2, "\n");
  _exit(127);
  return 0;
}

static int code_of(int status) { return (status & 127) ? 128 + (status & 127) : (status >> 8) & 255; }

static int split(char **argv, long n) {
  int argc = 0;
  for (long at = 0; at < n && argc < 4095; ) { argv[argc++] = words + at; while (words[at++]) {} }
  argv[argc] = 0;
  return argc;
}

// Staying -----------------------------------------------------------------------
// Both sides send a letter, a length in four bytes, and that many bytes.

static void whole(int fd, const char *p, size_t n) {
  while (n) { long k = write(fd, p, n); if (k <= 0) return; p += k; n -= k; }
}

static void tell(int line, char kind, const char *body, unsigned n) {
  char head[5] = {kind, n, n >> 8, n >> 16, n >> 24};
  whole(line, head, 5);
  whole(line, body, n);
}

static void fill(int fd, char *p, size_t n) {
  while (n) { long k = read(fd, p, n); if (k <= 0) end(fd, 125); p += k; n -= k; }
}

// Returns the letter; the body is in `words`, with a NUL byte after it.
static char listen_to(int line, unsigned *n) {
  unsigned char head[5];
  fill(line, (char *)head, 5);
  *n = head[1] | head[2] << 8 | head[3] << 16 | (unsigned)head[4] << 24;
  if (*n >= sizeof words) end(line, 125);
  fill(line, words, *n);
  words[*n] = 0;
  return head[0];
}

struct watched { int fd; short events, revents; };

// Passes on what is there; false once there is no more to come.
static int pass(int line, int from, char kind) {
  static char piece[32768];
  long k = read(from, piece, sizeof piece);
  if (k > 0) tell(line, kind, piece, k);
  return k > 0;
}

static void run_for_host(int line, unsigned user, char **command) {
  int out[2], err[2], over = 0, status = 0, one;
  pipe(out); pipe(err);
  int child = start(command, user, out[1], err[1]);
  close(out[1]); close(err[1]);
  struct watched w[3] = {{line, 1, 0}, {out[0], 1, 0}, {err[0], 1, 0}};
  while (!over) {
    poll(w, 3, 50);
    if (w[1].revents && !pass(line, out[0], 'o')) w[1].fd = -1;
    if (w[2].revents && !pass(line, err[0], 'e')) w[2].fd = -1;
    unsigned n;
    // Anything the host says during a command means: stop it.
    if (w[0].revents) { listen_to(line, &n); kill(-child, KILL); }
    for (int who; (who = waitpid(-1, &one, 1)) > 0; ) if (who == child) { status = one; over = 1; }
  }
  // What it left running may hold the pipes open, so only what is there is read.
  for (int i = 1; i < 3; i++) for (;;) {
    w[i].revents = 0;
    if (w[i].fd < 0 || poll(&w[i], 1, 0) <= 0 || !pass(line, w[i].fd, i == 1 ? 'o' : 'e')) break;
  }
  close(out[0]); close(err[0]);
  char code = code_of(status);
  tell(line, 'x', &code, 1);
}

static long put(const char *path, const char *text, size_t n) {
  int f = open(path, 1);
  long k = f < 0 ? -1 : write(f, text, n);
  close(f);
  return k;
}

// The Mac forgets the folder's open session when a machine is saved, so the
// device is taken out and put back, and the folder mounted anew. A program that
// stayed in the old one has to open its files again.
static int folder_again(void) {
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_NOSUID | MS_NODEV, 0);
  char name[] = "virtio0";
  for (; name[6] <= '9'; name[6]++) if (put("/sys/bus/virtio/drivers/virtiofs/unbind", name, 7) == 7) break;
  chdir("/");
  umount2("/work", 2);
  put("/sys/bus/virtio/drivers/virtiofs/bind", name, 7);
  mount("sysfs", "/sys", "sysfs", MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, 0);
  return mount("work", "/work", "virtiofs", MS_NOSUID | MS_NODEV, 0);
}

// After a pause or in a copy: other random numbers than the copies beside this
// one, the time of day, and the folder.
static int wake(const char *body) {
  struct { int bits, size; char bytes[32]; } fresh = {256, 32, {0}};
  long now[2] = {0, 0};
  for (int i = 0; i < 32; i++) fresh.bytes[i] = body[i];
  for (int i = 7; i >= 0; i--) now[0] = now[0] << 8 | (unsigned char)body[32 + i];
  int r = open("/dev/urandom", RDWR);
  ioctl(r, 0x40085203, &fresh); // add to the kernel's store
  ioctl(r, 0x5207); // and use it at once
  close(r);
  clock_settime(0, now);
  return folder_again();
}

_Noreturn static void stay(int line, unsigned user) {
  static char *argv[4096];
  tell(line, 'y', 0, 0);
  for (;;) {
    unsigned n;
    char kind = listen_to(line, &n);
    if (kind == 'r' && split(argv, n)) run_for_host(line, user, argv);
    if (kind == 'w' && n == 40) { if (wake(words)) tell(line, 'f', 0, 0); else tell(line, 'y', 0, 0); }
    // Nothing else asks for an answer: a stop may come just after the end.
  }
}

int main(void) {
  system_folders("/");
  for (int i = 0; i < 3; i++) open("/dev/null", RDWR);
  int out = open("/dev/hvc1", RDWR);
  char tty[256];
  tcgetattr(out, tty); cfmakeraw(tty); tcsetattr(out, 0, tty);

  // user, "disk" or "", then the command, each ending in a NUL byte
  int in = open("/words", RDONLY);
  long n = 0, got;
  while ((got = read(in, words + n, sizeof words - 1 - n)) > 0) n += got;
  close(in);
  char *argv[4096];
  int argc = split(argv, n);
  need(out, argc < 2, "read the command");

  const char *root = "/";
  if (argv[1][0]) {
    mkdir("/lower", 0755); mkdir("/over", 0755); mkdir("/root", 0755);
    need(out, mount("/dev/vda", "/lower", "ext4", MS_RDONLY, "noload"), "mount the disk");
    mount("tmpfs", "/over", "tmpfs", 0, 0);
    mkdir("/over/up", 0755); mkdir("/over/work", 0755);
    need(out, mount("overlay", "/root", "overlay", 0, "lowerdir=/lower,upperdir=/over/up,workdir=/over/work"), "layer the disk");
    system_folders(root = "/root");
  }
  chdir(root);
  need(out, mount("work", "work", "virtiofs", MS_NOSUID | MS_NODEV, 0), "mount the folder");
  need(out, chroot("."), "enter the disk");

  if (argc == 2) stay(out, atoi(argv[0]));
  int child = start(argv + 2, atoi(argv[0]), out, out);
  int status = 0, one;
  for (;;) { int who = waitpid(-1, &one, 0); if (who == child) { status = one; break; } if (who < 0) break; }
  // Nothing may write after this, so the last line is ours.
  kill(-1, KILL);
  while (waitpid(-1, &one, 0) > 0) {}
  end(out, code_of(status));
}
