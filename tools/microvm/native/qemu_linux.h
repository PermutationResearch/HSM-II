// Linux x86 keeper transport. Only the guest kernel runs the initramfs.
// A socketpair carries the same framed agent protocol as the VZ console.
#include <sys/prctl.h>

static int x86_start(const char *accel, const uint8_t *kernel, size_t kernel_n,
                     const uint8_t *initrd, size_t initrd_n, const uint8_t *disk,
                     size_t disk_n, bool own, uint32_t cpus, uint64_t memory,
                     int32_t *line) {
  char image[PATH_MAX], archive[PATH_MAX], drive[PATH_MAX + 128];
  char cores[16], ram[32];
  if ((strcmp(accel, "kvm") && strcmp(accel, "tcg")) ||
      !kernel_n || !initrd_n || !cpus || !memory ||
      !text_of(image, kernel, kernel_n) || !text_of(archive, initrd, initrd_n)) return -1;
  if (disk_n) {
    char path[PATH_MAX];
    if (!text_of(path, disk, disk_n) || path[0] != '/' || strchr(path, ',')) return -1;
    snprintf(drive, sizeof drive, "if=virtio,format=raw,readonly=%s,file.driver=file,file.filename=%s",
             own ? "off" : "on", path);
  }
  snprintf(cores, sizeof cores, "%u", cpus);
  snprintf(ram, sizeof ram, "%llu", (unsigned long long)memory);
  const char *exe = getenv("MICROVM_QEMU");
  if (!exe || !*exe) exe = "qemu-system-x86_64";
  int pair[2];
  if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair)) return -1;
  pid_t owner = getpid();
  guest = fork();
  if (!guest) {
    close(pair[0]);
    if (setsid() < 0 || prctl(PR_SET_PDEATHSIG, SIGKILL) || getppid() != owner ||
        dup2(pair[1], 3) < 0 || fcntl(3, F_SETFD, 0)) _exit(126);
    closefrom(4);
    // COM2 works on stock distribution kernels even when virtio-console
    // is a module. The Linux console stays on COM1, outside the protocol.
    execlp(exe, exe, "-machine", "q35", "-accel", accel,
           "-cpu", !strcmp(accel, "kvm") ? "host" : "max",
           "-smp", cores, "-m", ram, "-display", "none", "-monitor", "none",
           "-nic", "none", "-no-reboot", "-serial", "null",
           "-chardev", "socket,id=guest,fd=3", "-serial", "chardev:guest",
           "-kernel", image, "-initrd", archive,
           "-append", "console=ttyS0 rdinit=/init panic=-1 microvm_serial=1",
           disk_n ? "-drive" : NULL, drive, (char *)NULL);
    _exit(127);
  }
  close(pair[1]);
  if (guest < 0) { close(pair[0]); return -1; }
  *line = pair[0];
  return 0;
}
