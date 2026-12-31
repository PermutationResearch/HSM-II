// Shared Linux keeper primitives. A keeper owns at most one child.
#include <poll.h>
#include <sys/socket.h>
// The nearest Linux has: only the last part of a path is not followed.
#define O_NOFOLLOW_ANY O_NOFOLLOW
#include "serve.m"
#include "jail_limits.h"

int mv_wait(const int32_t *fds, size_t n, const uint8_t *wants, size_t wants_n, uint8_t *came, size_t came_n, int32_t ms) {
  if (n > 512 || wants_n < n || came_n < n) return -1;
  struct pollfd w[512];
  for (size_t i = 0; i < n; i++) w[i] = (struct pollfd){fds[i], (wants[i] & 1 ? POLLIN : 0) | (wants[i] & 4 ? POLLOUT : 0), 0};
  int got = poll(w, n, ms);
  for (size_t i = 0; i < n; i++) came[i] = got <= 0 ? 0 : (w[i].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL) ? 1 : 0) | (w[i].revents & POLLOUT ? 4 : 0);
  return got;
}

bool mv_clone(const uint8_t *from, size_t from_n, const uint8_t *to, size_t to_n) {
  char a[PATH_MAX], b[PATH_MAX], piece[65536];
  if (!text_of(a, from, from_n) || !text_of(b, to, to_n)) return false;
  int in = open(a, O_RDONLY | O_CLOEXEC);
  if (in < 0) return false;
  int out = open(b, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
  if (out < 0) { close(in); return false; }
  bool complete = false;
  for (;;) {
    ssize_t got = read(in, piece, sizeof piece);
    if (got < 0 && errno == EINTR) continue;
    if (got <= 0) { complete = got == 0; break; }
    ssize_t sent = 0;
    while (sent < got) {
      ssize_t n = write(out, piece + sent, got - sent);
      if (n < 0 && errno == EINTR) continue;
      if (n <= 0) break;
      sent += n;
    }
    if (sent != got) break;
  }
  close(in);
  if (close(out)) complete = false;
  if (!complete) unlink(b);
  return complete;
}

static pid_t guest;

bool mv_alive(void) {
  if (guest <= 0) return false;
  pid_t ended;
  do { ended = waitpid(guest, NULL, WNOHANG); } while (ended < 0 && errno == EINTR);
  if (!ended) return true;
  guest = 0;
  return false;
}

void mv_end(void) {
  if (!mv_alive()) return;
  // Linux QEMU and the test harness each start a new process group.
  if (kill(-guest, SIGKILL) < 0 && errno == ESRCH) kill(guest, SIGKILL);
  while (waitpid(guest, NULL, 0) < 0 && errno == EINTR) {}
  guest = 0;
}
