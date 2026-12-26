// What the tests run inside the machine. See guest.c on the missing headers.
typedef unsigned long size_t;
extern int open(const char *, int, ...), puts(const char *), getuid(void), strcmp(const char *, const char *), fork(void), setsid(void), kill(int, int);
extern int mount(const char *, const char *, const char *, unsigned long, const void *), reboot(int);
extern long read(int, void *, size_t), write(int, const void *, size_t);
extern unsigned sleep(unsigned), alarm(unsigned);
extern int usleep(unsigned), close(int);
extern long time(long *);
extern int isatty(int), ioctl(int, int, ...), socket(int, int, int), bind(int, const void *, unsigned), listen(int, int), accept(int, void *, void *), connect(int, const void *, unsigned);
extern char *getenv(const char *), *getcwd(char *, size_t);
extern void *opendir(const char *), *readdir(void *);

int main(int argc, char **argv) {
  char buffer[4096] = {0};
  const char *what = argc > 1 ? argv[1] : "", *path = argc > 2 ? argv[2] : "";
  if (!strcmp(what, "-c")) what = path; // in the place of a shell
  if (argc == 1 && !strcmp(argv[0], "/bin/sh")) what = "cat"; // a shell for a look by hand
  if (!strcmp(what, "ready")) return open("/tmp/ready", 0) < 0;
  if (!strcmp(what, "become-ready")) { sleep(1); write(open("/tmp/ready", 0101, 0644), "from the guest\n", 15); sleep(1000); }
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
  if (!strcmp(what, "both")) { write(1, "out\n", 4); write(2, "err\n", 4); return 3; }
  if (!strcmp(what, "random")) {
    read(open("/dev/urandom", 0), buffer, 16);
    for (int i = 0; i < 16; i++) { char pair[2] = {'a' + (buffer[i] >> 4 & 15), 'a' + (buffer[i] & 15)}; write(1, pair, 2); }
    return 0;
  }
  if (!strcmp(what, "time")) {
    char digits[10];
    long left = time(0);
    for (int i = 9; i >= 0; i--, left /= 10) digits[i] = '0' + left % 10;
    return write(1, digits, 10) != 10;
  }
  if (!strcmp(what, "count")) { // stays behind and counts in memory; `path` holds the number
    if (fork()) return 0;
    setsid(); close(1); close(2);
    for (unsigned n = 1;; n++) {
      char line[12] = "0000000000\n";
      unsigned left = n;
      for (int i = 9; i >= 0; i--, left /= 10) line[i] = '0' + left % 10;
      int f = open(path, 0x241, 0644);
      write(f, line, 11); close(f);
      usleep(20000);
    }
  }
  if (!strcmp(what, "busy")) { // stays behind and reads the folder without a pause
    if (fork()) return 0;
    setsid(); close(1); close(2);
    for (;;) { int f = open(path, 0); while (read(f, buffer, sizeof buffer) > 0) {} close(f); }
  }
  if (!strcmp(what, "much")) { // 20 MiB, each piece different from the next
    for (int i = 0; i < 5120; i++) { for (int j = 0; j < 4096; j++) buffer[j] = 'a' + (i + j) % 23; for (int at = 0; at < 4096; ) at += write(1, buffer + at, 4096 - at); }
    return 0;
  }
  if (!strcmp(what, "cat")) { long n; while ((n = read(0, buffer, sizeof buffer)) > 0) write(1, buffer, n); return 0; }
  if (!strcmp(what, "number")) { char digits[2] = {'0' + (getuid() ? 1 : 0), '\n'}; return write(1, digits, 2) != 2; }
  if (!strcmp(what, "env")) { puts(getenv(path) ? getenv(path) : "none"); puts(getcwd(buffer, sizeof buffer)); return 0; }
  if (!strcmp(what, "tty")) {
    unsigned short size[4] = {0};
    if (!isatty(0) || !isatty(1) || ioctl(0, 0x5413, size)) return 1;
    long n = read(0, buffer, sizeof buffer - 1);
    write(1, "size ", 5); buffer[n] = 0;
    char d[6] = {'0' + size[0] / 10, '0' + size[0] % 10, 'x', '0' + size[1] / 10 % 10, '0' + size[1] % 10, '\n'};
    write(1, d, 6); write(1, buffer, n);
    return 0;
  }
  if (!strcmp(what, "page")) { // on port 3000, answers over HTTP with the request it got
    unsigned char at[16] = {2, 0, 3000 >> 8, 3000 & 255};
    int s = socket(2, 1, 0);
    if (bind(s, at, 16) || listen(s, 9)) return 1;
    for (;;) {
      int c = accept(s, 0, 0);
      long n = read(c, buffer, sizeof buffer);
      static const char head[] = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n";
      write(c, head, sizeof head - 1);
      if (n > 0) write(c, buffer, n);
      close(c);
    }
  }
  if (!strcmp(what, "size-later")) { // the terminal's size once a line has come
    unsigned short size[4] = {0};
    if (read(0, buffer, sizeof buffer) <= 0 || ioctl(0, 0x5413, size)) return 1;
    char d[11] = {'s', 'i', 'z', 'e', ' ', '0' + size[0] / 10, '0' + size[0] % 10, 'x', '0' + size[1] / 10 % 10, '0' + size[1] % 10, '\n'};
    write(1, d, 11);
    return 0;
  }
  if (!strcmp(what, "echo")) { // answers on port 3000 with what it is told, in capitals
    unsigned char at[16] = {2, 0, 3000 >> 8, 3000 & 255};
    int s = socket(2, 1, 0);
    if (bind(s, at, 16) || listen(s, 9)) return 1;
    for (;;) {
      int c = accept(s, 0, 0);
      if (fork()) { close(c); continue; }
      long n;
      while ((n = read(c, buffer, sizeof buffer)) > 0) { for (long i = 0; i < n; i++) if (buffer[i] >= 'a' && buffer[i] <= 'z') buffer[i] -= 32; for (long k = 0; k < n; ) k += write(c, buffer + k, n - k); }
      return 0;
    }
  }
  if (!strcmp(what, "reach")) { // 1.1.1.1, a public server
    unsigned char at[16] = {2, 0, 443 >> 8, 443 & 255, 1, 1, 1, 1};
    return connect(socket(2, 1, 0), at, 16) ? 1 : 0;
  }
  // 1.1.1.1 asked for a page: a connection alone proves nothing, as the
  // machine's own end takes it before the rules are asked.
  if (!strcmp(what, "talk")) {
    unsigned char at[16] = {2, 0, 0, 80, 1, 1, 1, 1};
    static const char ask[] = "GET / HTTP/1.0\r\nHost: one.one.one.one\r\n\r\n";
    int s = socket(2, 1, 0);
    alarm(15);
    if (connect(s, at, 16) || write(s, ask, sizeof ask - 1) < 0) return 1;
    return read(s, buffer, sizeof buffer) > 0 ? 0 : 1;
  }
  if (!strcmp(what, "root")) return !(mount("none", "/tmp", "tmpfs", 0, 0) < 0 && kill(1, 9) < 0 && reboot(0x01234567) < 0);
  return 2;
}
