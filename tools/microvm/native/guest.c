// The first and only program of the guest. It mounts what the host shared,
// runs one command as an ordinary user, reports how it ended and powers off.
// Built without headers: the Mac has none for Linux, only Rust's musl library.
typedef unsigned long size_t;
extern int mkdir(const char *, unsigned), mount(const char *, const char *, const char *, unsigned long, const void *);
extern int open(const char *, int, ...), close(int), dup2(int, int), chroot(const char *), chdir(const char *);
extern long read(int, void *, size_t), write(int, const void *, size_t);
extern int fork(void), setsid(void), setgroups(size_t, const unsigned *), setgid(unsigned), setuid(unsigned);
extern int execvpe(const char *, char *const[], char *const[]), waitpid(int, int *, int), kill(int, int), reboot(int);
extern int tcgetattr(int, void *), tcsetattr(int, int, const void *), tcdrain(int), atoi(const char *);
extern void cfmakeraw(void *), sync(void), _exit(int);

enum { RDONLY = 0, RDWR = 2, MS_RDONLY = 1, MS_NOSUID = 2, MS_NODEV = 4, KILL = 9, POWER_OFF = 0x4321fedc };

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
  int argc = 0;
  for (long at = 0; at < n && argc < 4095; ) { argv[argc++] = words + at; while (words[at++]) {} }
  argv[argc] = 0;
  need(out, argc < 3, "read the command");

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

  int child = fork();
  if (child == 0) {
    setsid();
    dup2(out, 1); dup2(out, 2); close(out);
    unsigned user = atoi(argv[0]);
    char *env[] = {"PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME=/tmp", "LANG=C.UTF-8", 0};
    if (chdir("/work") || setgroups(0, 0) || setgid(user) || setuid(user)) _exit(125);
    execvpe(argv[2], argv + 2, env);
    say(2, "microvm: cannot run "); say(2, argv[2]); say(2, "\n");
    _exit(127);
  }
  int status = 0, one;
  for (;;) { int who = waitpid(-1, &one, 0); if (who == child) { status = one; break; } if (who < 0) break; }
  // Nothing may write after this, so the last line is ours.
  kill(-1, KILL);
  while (waitpid(-1, &one, 0) > 0) {}
  end(out, (status & 127) ? 128 + (status & 127) : (status >> 8) & 255);
}
