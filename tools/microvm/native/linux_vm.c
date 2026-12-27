// Linux production backend. The host-process test implementation is linked
// only by standin/build.sh in a separate build directory.
#define _GNU_SOURCE
#include "linux_keeper.h"
#include "qemu_linux.h"
#include "linux_guest.inc"

size_t mv_guest(uint8_t *out, size_t cap) {
  if (sizeof linux_guest > cap) return 0;
  memcpy(out, linux_guest, sizeof linux_guest);
  return sizeof linux_guest;
}

// The Company OS agent socket requires a separate provider-specific jail.
bool mv_agent_jail(const uint8_t *socket, size_t n, const uint8_t *profile, size_t m, uint32_t seconds) {
  return false;
}

int mv_start(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *shares, size_t shares_n,
             const uint8_t *disk, size_t disk_n, bool own_disk, const uint8_t *mac, size_t mac_n, uint32_t cpus, uint64_t memory_mib,
             const uint8_t *state, size_t state_n, uint8_t *mark, size_t mark_cap, uint64_t *mark_n,
             uint8_t *log, size_t log_cap, uint64_t *log_n, int32_t *line, bool balloon, const uint8_t *agent_args, size_t agent_args_n) {
  if (agent_args_n) return 1;
  const char *accel = getenv("MICROVM_X86_ACCEL");
  const char *why = NULL;
  if (!accel || !*accel)
    why = "set MICROVM_X86_ACCEL to kvm or tcg";
  else if (shares_n || mac_n || state_n || balloon || !kernel_n)
    why = "the Linux x86 keeper requires --bare, no direct NIC, no saved RAM, no balloon and a Linux kernel";
  else if (x86_start(accel, kernel, kernel_n, initrd, initrd_n, disk, disk_n, own_disk, cpus, memory_mib, line))
    why = "cannot start the Linux x86 keeper (use kvm or tcg, and local paths without commas)";
  if (!why) return 0;
  *log_n = snprintf((char *)log, log_cap, "%s", why);
  return 1;
}

int mv_save(const uint8_t *path, size_t path_n, uint8_t *log, size_t log_cap, uint64_t *log_n) {
  *log_n = snprintf((char *)log, log_cap, "the x86 keeper does not support RAM snapshots");
  return 1;
}

bool mv_go_on(void) { return false; }
// Balloon and live volume requests are disabled when creating the machine.
void mv_balloon(uint64_t mib) {}
void mv_volumes(const uint8_t *list, size_t n) {}
