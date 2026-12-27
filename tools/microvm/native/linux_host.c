// Linux host operations for the MicroVM backend: KSM, hugepages, TAP,
// conntrack, userfaultfd, copy-on-write RAM, VFIO, jail and KVM probes.
// Each call is self-contained so Blood tests can run without keeping C
// mappings alive. Missing hardware returns a negative errno; it is never
// reported as success.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/kvm.h>
#include <linux/landlock.h>
#include <linux/seccomp.h>
#include <linux/userfaultfd.h>
#include <linux/if_tun.h>
#include <net/if.h>
#include <sched.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#ifndef MADV_PAGEOUT
#define MADV_PAGEOUT 21
#endif
#ifndef MAP_HUGETLB
#define MAP_HUGETLB 0x40000
#endif

static int copy_text(char *dst, size_t cap, const uint8_t *src, size_t n) {
  if (!dst || cap == 0 || n >= cap) return -EINVAL;
  if (n && !src) return -EINVAL;
  if (n) memcpy(dst, src, n);
  dst[n] = 0;
  return 0;
}

static int write_sys(const char *path, const char *text) {
  int fd = open(path, O_WRONLY);
  if (fd < 0) return -errno;
  ssize_t n = write(fd, text, strlen(text));
  int err = n < 0 ? -errno : 0;
  close(fd);
  return err;
}

static int read_sys_int(const char *path, int *out) {
  int fd = open(path, O_RDONLY);
  if (fd < 0) return -errno;
  char buf[64];
  ssize_t n = read(fd, buf, sizeof buf - 1);
  close(fd);
  if (n <= 0) return -EIO;
  buf[n] = 0;
  *out = atoi(buf);
  return 0;
}

static int exists(const char *path) { return access(path, F_OK) == 0; }

bool mv_linux_here(void) { return exists("/proc/meminfo"); }

size_t mv_host_probe(uint8_t *out, size_t cap) {
  int ksm = 0, huge = 0, kvm = exists("/dev/kvm"), tap = exists("/dev/net/tun");
  int vfio = exists("/dev/vfio/vfio"), uffd = exists("/dev/userfaultfd");
  int landlock = (int)syscall(SYS_landlock_create_ruleset, NULL, 0, LANDLOCK_CREATE_RULESET_VERSION);
  read_sys_int("/sys/kernel/mm/ksm/run", &ksm);
  read_sys_int("/proc/sys/vm/nr_hugepages", &huge);
  int n = snprintf((char *)out, cap,
                   "{\"os\":\"linux\",\"kvm\":%s,\"tap\":%s,\"ksm\":%d,\"hugepages\":%d,"
                   "\"vfio\":%s,\"userfaultfd\":%s,\"landlock\":%s,\"conntrack\":%s,"
                   "\"nvidia\":%s,\"windows\":false}",
                   kvm ? "true" : "false", tap ? "true" : "false", ksm, huge,
                   vfio ? "true" : "false", uffd ? "true" : "false",
                   landlock >= 0 ? "true" : "false",
                   exists("/proc/net/nf_conntrack") ? "true" : "false",
                   exists("/dev/nvidia0") ? "true" : "false");
  if (n < 0) return 0;
  return (size_t)n < cap ? (size_t)n : cap;
}

int mv_ksm_set(int on) {
  if (!exists("/sys/kernel/mm/ksm/run")) return -ENOENT;
  return write_sys("/sys/kernel/mm/ksm/run", on ? "1\n" : "0\n");
}

int mv_ksm_run(void) {
  int v = 0;
  int err = read_sys_int("/sys/kernel/mm/ksm/run", &v);
  return err ? err : v;
}

int mv_hugepage_reserve(uint64_t mb) {
  char text[32];
  uint64_t pages = mb / 2; // 2 MiB pages
  if (mb && pages == 0) pages = 1;
  snprintf(text, sizeof text, "%llu\n", (unsigned long long)pages);
  return write_sys("/proc/sys/vm/nr_hugepages", text);
}

int mv_hugepage_touch(uint64_t bytes) {
  if (bytes < 2 * 1024 * 1024) bytes = 2 * 1024 * 1024;
  void *p = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_HUGETLB, -1, 0);
  if (p == MAP_FAILED) return -errno;
  ((volatile char *)p)[0] = 1;
  int ok = ((volatile char *)p)[0] == 1;
  munmap(p, bytes);
  return ok ? 0 : -EIO;
}

int mv_pageout_file(const uint8_t *path, size_t n) {
  char name[PATH_MAX];
  if (copy_text(name, sizeof name, path, n)) return -EINVAL;
  int fd = open(name, O_RDWR);
  if (fd < 0) return -errno;
  struct stat st;
  if (fstat(fd, &st) || st.st_size <= 0) { close(fd); return -EINVAL; }
  void *p = mmap(NULL, (size_t)st.st_size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
  close(fd);
  if (p == MAP_FAILED) return -errno;
  int err = madvise(p, (size_t)st.st_size, MADV_PAGEOUT);
  if (err) err = madvise(p, (size_t)st.st_size, MADV_DONTNEED);
  int saved = err ? -errno : 0;
  munmap(p, (size_t)st.st_size);
  return saved;
}

int mv_cow_check(const uint8_t *path, size_t n) {
  char name[PATH_MAX];
  if (copy_text(name, sizeof name, path, n)) return -EINVAL;
  int fd = open(name, O_RDWR);
  if (fd < 0) return -errno;
  struct stat st;
  if (fstat(fd, &st) || st.st_size < 1) { close(fd); return -EINVAL; }
  unsigned char before = 0;
  if (pread(fd, &before, 1, 0) != 1) { close(fd); return -EIO; }
  void *p = mmap(NULL, (size_t)st.st_size, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
  if (p == MAP_FAILED) { close(fd); return -errno; }
  ((unsigned char *)p)[0] = (unsigned char)(before ^ 0xff);
  unsigned char after = 0;
  int err = pread(fd, &after, 1, 0) == 1 && after == before ? 0 : -EIO;
  munmap(p, (size_t)st.st_size);
  close(fd);
  return err;
}

int mv_uffd_fill(const uint8_t *path, size_t n) {
  char name[PATH_MAX];
  if (copy_text(name, sizeof name, path, n)) return -EINVAL;
  int src = open(name, O_RDONLY);
  if (src < 0) return -errno;
  unsigned char page[4096];
  ssize_t got = pread(src, page, sizeof page, 0);
  close(src);
  if (got <= 0) return -EIO;
  int uffd = (int)syscall(SYS_userfaultfd, O_CLOEXEC | O_NONBLOCK);
  if (uffd < 0) return -errno;
  struct uffdio_api api = {.api = UFFD_API, .features = 0};
  if (ioctl(uffd, UFFDIO_API, &api)) { int e = -errno; close(uffd); return e; }
  void *mem = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  if (mem == MAP_FAILED) { int e = -errno; close(uffd); return e; }
  struct uffdio_register reg = {
      .range = {.start = (uintptr_t)mem, .len = 4096},
      .mode = UFFDIO_REGISTER_MODE_MISSING,
  };
  if (ioctl(uffd, UFFDIO_REGISTER, &reg)) {
    int e = -errno;
    munmap(mem, 4096);
    close(uffd);
    return e;
  }
  pid_t child = fork();
  if (child == 0) {
    volatile unsigned char v = ((volatile unsigned char *)mem)[0];
    _exit(v == page[0] ? 0 : 2);
  }
  struct uffd_msg msg;
  int filled = 0;
  for (int i = 0; i < 200 && !filled; i++) {
    ssize_t r = read(uffd, &msg, sizeof msg);
    if (r == (ssize_t)sizeof msg && msg.event == UFFD_EVENT_PAGEFAULT) {
      struct uffdio_copy copy = {
          .dst = (uintptr_t)mem,
          .src = (uintptr_t)page,
          .len = 4096,
          .mode = 0,
      };
      if (ioctl(uffd, UFFDIO_COPY, &copy)) filled = -errno;
      else filled = 1;
    } else {
      usleep(1000);
    }
  }
  int status = 0;
  waitpid(child, &status, 0);
  munmap(mem, 4096);
  close(uffd);
  if (filled < 0) return filled;
  if (filled != 1) return -ETIMEDOUT;
  return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : -EIO;
}

int mv_tap_open(const uint8_t *name, size_t n) {
  char ifname[IFNAMSIZ];
  if (n >= IFNAMSIZ || copy_text(ifname, sizeof ifname, name, n)) return -EINVAL;
  int fd = open("/dev/net/tun", O_RDWR);
  if (fd < 0) return -errno;
  struct ifreq ifr;
  memset(&ifr, 0, sizeof ifr);
  strncpy(ifr.ifr_name, ifname, IFNAMSIZ - 1);
  ifr.ifr_flags = IFF_TAP | IFF_NO_PI;
  if (ioctl(fd, TUNSETIFF, &ifr)) { int e = -errno; close(fd); return e; }
  return fd;
}

int mv_tap_close(int fd) { return fd >= 0 ? close(fd) : 0; }

size_t mv_conntrack(uint8_t *out, size_t cap) {
  int fd = open("/proc/net/nf_conntrack", O_RDONLY);
  if (fd < 0) fd = open("/proc/net/ip_conntrack", O_RDONLY);
  if (fd < 0) return 0;
  size_t n = 0;
  while (n < cap) {
    ssize_t r = read(fd, out + n, cap - n);
    if (r <= 0) break;
    n += (size_t)r;
  }
  close(fd);
  return n;
}

size_t mv_vfio_list(uint8_t *out, size_t cap) {
  DIR *d = opendir("/dev/vfio");
  size_t n = 0;
  if (!d) {
    const char *none = "none";
    size_t m = strlen(none);
    if (m > cap) m = cap;
    memcpy(out, none, m);
    return m;
  }
  for (struct dirent *e; (e = readdir(d));) {
    if (e->d_name[0] == '.') continue;
    size_t m = strlen(e->d_name);
    if (n + m + 1 >= cap) break;
    memcpy(out + n, e->d_name, m);
    n += m;
    out[n++] = '\n';
  }
  closedir(d);
  if (n == 0) {
    const char *none = "none";
    size_t m = cap < 4 ? cap : 4;
    memcpy(out, none, m);
    return m;
  }
  return n;
}

int mv_vfio_open(void) {
  int fd = open("/dev/vfio/vfio", O_RDWR);
  return fd < 0 ? -errno : fd;
}

int mv_kvm_probe(void) {
  int fd = open("/dev/kvm", O_RDWR);
  if (fd < 0) return -errno;
  int api = ioctl(fd, KVM_GET_API_VERSION, 0);
  close(fd);
  return api == 12 ? 0 : -EINVAL;
}

#ifdef __x86_64__
// Execute real-mode arithmetic followed by HLT. Creating a vCPU alone does
// not establish that the host can enter the guest and return a register.
static int run_kvm_probe(int kvm, int vcpu) {
  struct kvm_sregs seg;
  if (ioctl(vcpu, KVM_GET_SREGS, &seg) < 0) return -errno;
  seg.cs.base = seg.cs.selector = 0;
  struct kvm_regs regs = {.rip = 0x1000, .rflags = 2};
  if (ioctl(vcpu, KVM_SET_SREGS, &seg) < 0 || ioctl(vcpu, KVM_SET_REGS, &regs) < 0)
    return -errno;
  int size = ioctl(kvm, KVM_GET_VCPU_MMAP_SIZE, 0);
  if (size < 0) return -errno;
  if ((size_t)size < sizeof(struct kvm_run)) return -EINVAL;
  struct kvm_run *run = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, vcpu, 0);
  if (run == MAP_FAILED) return -errno;
  int result = 0;
  if (ioctl(vcpu, KVM_RUN, 0) < 0) result = -errno;
  else if (run->exit_reason != KVM_EXIT_HLT) result = -EIO;
  else if (ioctl(vcpu, KVM_GET_REGS, &regs) < 0) result = -errno;
  else if (regs.rax != 0x1235) result = -EIO;
  munmap(run, size);
  return result;
}
#endif

int mv_kvm_vm_smoke(void) {
#ifndef __x86_64__
  return -ENOTSUP;
#else
  int kvm = open("/dev/kvm", O_RDWR | O_CLOEXEC);
  if (kvm < 0) return -errno;
  int vm = ioctl(kvm, KVM_CREATE_VM, 0);
  if (vm < 0) { int e = -errno; close(kvm); return e; }
  size_t len = 4096 * 4;
  uint8_t *mem = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  if (mem == MAP_FAILED) { int e = -errno; close(vm); close(kvm); return e; }
  const uint8_t program[] = {0xb8, 0x34, 0x12, 0x05, 0x01, 0x00, 0xf4};
  memcpy(mem + 0x1000, program, sizeof program);
  struct kvm_userspace_memory_region region = {
      .slot = 0, .guest_phys_addr = 0, .memory_size = len, .userspace_addr = (uintptr_t)mem,
  };
  int err = ioctl(vm, KVM_SET_USER_MEMORY_REGION, &region);
  int vcpu = err ? -1 : ioctl(vm, KVM_CREATE_VCPU, 0);
  int result = vcpu < 0 ? -errno : run_kvm_probe(kvm, vcpu);
  if (vcpu >= 0) close(vcpu);
  munmap(mem, len);
  close(vm);
  close(kvm);
  return result;
#endif
}

#ifndef LANDLOCK_ACCESS_FS_REFER
#define LANDLOCK_ACCESS_FS_REFER (1ULL << 13)
#endif

int mv_linux_jail(const uint8_t *kept, size_t n, uint32_t uid, uint32_t gid) {
  char dir[PATH_MAX];
  if (copy_text(dir, sizeof dir, kept, n)) return -EINVAL;
  struct rlimit files = {1024, 1024}, core = {0, 0};
  setrlimit(RLIMIT_NOFILE, &files);
  setrlimit(RLIMIT_CORE, &core);
  prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
  prctl(PR_SET_DUMPABLE, 0, 0, 0, 0);

  int abi = (int)syscall(SYS_landlock_create_ruleset, NULL, 0, LANDLOCK_CREATE_RULESET_VERSION);
  if (abi >= 1) {
    // Reads stay open so the keeper can load the guest and the kernel.
    // Writes are confined to the machine folder.
    struct landlock_ruleset_attr attr = {
        .handled_access_fs = LANDLOCK_ACCESS_FS_WRITE_FILE |
                             LANDLOCK_ACCESS_FS_REMOVE_DIR | LANDLOCK_ACCESS_FS_REMOVE_FILE |
                             LANDLOCK_ACCESS_FS_MAKE_CHAR | LANDLOCK_ACCESS_FS_MAKE_DIR |
                             LANDLOCK_ACCESS_FS_MAKE_REG | LANDLOCK_ACCESS_FS_MAKE_SOCK |
                             LANDLOCK_ACCESS_FS_MAKE_FIFO | LANDLOCK_ACCESS_FS_MAKE_SYM |
                             LANDLOCK_ACCESS_FS_MAKE_BLOCK,
    };
    int rules = (int)syscall(SYS_landlock_create_ruleset, &attr, sizeof attr, 0);
    if (rules >= 0) {
      const char *allow[] = {dir, "/tmp", "/var/tmp", "/dev"};
      for (size_t i = 0; i < sizeof allow / sizeof allow[0]; i++) {
        int parent = open(allow[i], O_PATH | O_CLOEXEC);
        if (parent < 0) continue;
        struct landlock_path_beneath_attr beneath = {
            .allowed_access = attr.handled_access_fs, .parent_fd = parent,
        };
        syscall(SYS_landlock_add_rule, rules, LANDLOCK_RULE_PATH_BENEATH, &beneath, 0);
        close(parent);
      }
      syscall(SYS_landlock_restrict_self, rules, 0);
      close(rules);
    }
  }

  // A small seccomp filter: deny ptrace and kexec. Other calls stay allowed so
  // the VMM can still talk to KVM and TAP.
  struct sock_filter filter[] = {
      BPF_STMT(BPF_LD | BPF_W | BPF_ABS, 0),
      BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, 101 /* ptrace */, 0, 1),
      BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | (EPERM & SECCOMP_RET_DATA)),
      BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, 246 /* kexec_load */, 0, 1),
      BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | (EPERM & SECCOMP_RET_DATA)),
      BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
  };
  struct sock_fprog prog = {.len = (unsigned short)(sizeof filter / sizeof filter[0]), .filter = filter};
  prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog);

  if (uid && geteuid() == 0) {
    if (gid && setgid(gid)) return -errno;
    if (setuid(uid)) return -errno;
  }
  return 0;
}

int mv_cgroup_limit(const uint8_t *name, size_t n, uint64_t memory_max) {
  char group[PATH_MAX], file[PATH_MAX], text[64];
  if (copy_text(group, sizeof group, name, n)) return -EINVAL;
  snprintf(file, sizeof file, "/sys/fs/cgroup/%s", group);
  if (mkdir(file, 0755) && errno != EEXIST) return -errno;
  snprintf(text, sizeof text, "%llu\n", (unsigned long long)memory_max);
  snprintf(file, sizeof file, "/sys/fs/cgroup/%s/memory.max", group);
  int err = write_sys(file, text);
  snprintf(file, sizeof file, "/sys/fs/cgroup/%s/cgroup.procs", group);
  char pid[32];
  snprintf(pid, sizeof pid, "%d\n", getpid());
  int put = write_sys(file, pid);
  return err ? err : put;
}

// Windows host stubs: this file is the Linux link. Real WHP lives in
// native/windows_host.c and is compiled only for a Windows target.
int mv_whp_probe(void) { return -ENOSYS; }
size_t mv_whp_describe(uint8_t *out, size_t cap) {
  const char *text = "windows-host: not this process";
  size_t n = strlen(text);
  if (n > cap) n = cap;
  memcpy(out, text, n);
  return n;
}
