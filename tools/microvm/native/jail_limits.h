// What the jail of vibemon leaves the process that runs a machine
// (vmm/src/sandbox.rs, on Linux): at most 1024 open files, no core dump, and no
// way to raise what a file may grow to. Its bound on processes is that of a
// control group, which a Mac has not: here the number cannot be raised.
#include <stdbool.h>
#include <sys/resource.h>

static bool limit_to(int what, rlim_t most) {
  struct rlimit now;
  if (getrlimit(what, &now)) return false;
  rlim_t one = now.rlim_cur < most ? now.rlim_cur : most;
  struct rlimit then = {one, one};
  return !setrlimit(what, &then);
}

bool mv_limit(void) {
  return limit_to(RLIMIT_NOFILE, 1024) && limit_to(RLIMIT_CORE, 0) && limit_to(RLIMIT_FSIZE, RLIM_INFINITY) &&
         limit_to(RLIMIT_NPROC, RLIM_INFINITY);
}
