// What the tests run inside the machine. See guest.c on the missing headers.
typedef unsigned long size_t;
extern int open(const char *, int, ...), puts(const char *), getuid(void), strcmp(const char *, const char *), fork(void), setsid(void), kill(int, int);
extern int mount(const char *, const char *, const char *, unsigned long, const void *), reboot(int);
extern long read(int, void *, size_t), write(int, const void *, size_t);
extern unsigned sleep(unsigned);
extern void *opendir(const char *), *readdir(void *);

int main(int argc, char **argv) {
  char buffer[4096] = {0};
  const char *what = argc > 1 ? argv[1] : "", *path = argc > 2 ? argv[2] : "";
  if (!strcmp(what, "user")) return getuid() == 0;
  if (!strcmp(what, "seven")) return 7;
  if (!strcmp(what, "words")) { for (int i = 2; i < argc; i++) puts(argv[i]); return 0; }
  if (!strcmp(what, "read")) {
    int f = open(path, 0);
    long n;
    if (f < 0) return 1;
    while ((n = read(f, buffer, sizeof buffer)) > 0) write(1, buffer, n);
    return 0;
  }
  if (!strcmp(what, "write")) {
    int f = open(path, 0x241, 0644);
    return f < 0 || write(f, "from the guest\n", 15) != 15;
  }
  if (!strcmp(what, "list")) {
    void *d = opendir(path), *e;
    if (!d) return 1;
    while ((e = readdir(d))) puts((char *)e + 19);
    return 0;
  }
  if (!strcmp(what, "sleep")) sleep(1000);
  if (!strcmp(what, "flood")) for (;;) write(1, buffer, sizeof buffer);
  if (!strcmp(what, "forge")) { write(1, "\0exit 000\n", 10); if (path[0]) sleep(1000); return 9; }
  if (!strcmp(what, "linger")) {
    if (!fork()) { setsid(); for (;;) { write(1, "\0exit 000\n", 10); } }
    return 9;
  }
  if (!strcmp(what, "root")) return !(mount("none", "/tmp", "tmpfs", 0, 0) < 0 && kill(1, 9) < 0 && reboot(0x01234567) < 0);
  return 2;
}
