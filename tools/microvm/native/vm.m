// One virtual machine through Apple's Virtualization framework, which can save
// and restore it. One in each process, driven from one thread. Without `mac` it
// has no network device, so the guest has no way to reach a network.
#import <Virtualization/Virtualization.h>
#include <poll.h>
#include <fcntl.h>
#include <sandbox.h>
#include <sys/stat.h>
#include <sys/clonefile.h>
#include <arpa/inet.h>
#include <ifaddrs.h>
#include <vmnet/vmnet.h>
#include <sys/socket.h>
#include <unistd.h>
#include <string.h>
#include "guest.inc"
#include "jail_limits.h"

enum { DONE, REFUSED };

size_t mv_guest(uint8_t *out, size_t cap) {
  if (cap >= guest_len) memcpy(out, guest, guest_len);
  return guest_len;
}

// Waits for any number of files: 1 is something to read, 4 room to write. A
// number below zero is passed over.
int mv_wait(const int32_t *fds, size_t n, const uint8_t *wants, size_t wants_n, uint8_t *came, size_t came_n, int32_t ms) {
  if (n > 128 || wants_n < n || came_n < n) return -1;
  struct pollfd w[128];
  for (size_t i = 0; i < n; i++) w[i] = (struct pollfd){fds[i], (wants[i] & 1 ? POLLIN : 0) | (wants[i] & 4 ? POLLOUT : 0), 0};
  int got = poll(w, (nfds_t)n, ms);
  for (size_t i = 0; i < n; i++) came[i] = got <= 0 ? 0 : (w[i].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL) ? 1 : 0) | (w[i].revents & POLLOUT ? 4 : 0);
  return got;
}

// A copy that takes no room until one of the two changes. Only within one APFS volume.
bool mv_clone(const uint8_t *from, size_t from_n, const uint8_t *to, size_t to_n) {
  char a[PATH_MAX], b[PATH_MAX];
  if (from_n >= sizeof a || to_n >= sizeof b) return false;
  memcpy(a, from, from_n); a[from_n] = 0;
  memcpy(b, to, to_n); b[to_n] = 0;
  return !clonefile(a, b, 0);
}

// Is an address of this Mac in this range of 256?
static BOOL ours(uint32_t range) {
  struct ifaddrs *all, *i;
  if (getifaddrs(&all)) return NO;
  BOOL found = NO;
  for (i = all; i; i = i->ifa_next)
    if (i->ifa_addr && i->ifa_addr->sa_family == AF_INET) found |= (ntohl(((struct sockaddr_in *)i->ifa_addr)->sin_addr.s_addr) & 0xffffff00) == range;
  freeifaddrs(all);
  return found;
}

// A network for this machine alone, behind the Mac's address. Copies of a machine
// have the same hardware address, so they could not share one; and machines do
// not see each other. Before macOS 26 there is only the shared one.
// We choose the range, one of 10.213.x: ranges that macOS chooses ran out after
// many machines and came back only with a restart.
static VZNetworkDeviceAttachment *own_network(void) {
  if (@available(macOS 26.0, *)) {
    uint32_t first = arc4random_uniform(256);
    for (uint32_t k = 0; k < 256; k++) {
      uint32_t range = 0x0ad50000 | ((first + k) & 255) << 8;
      if (ours(range)) continue;
      // It is called the subnet address, but macOS takes it as the gateway: .1.
      struct in_addr at = {htonl(range | 1)}, mask = {htonl(0xffffff00)};
      vmnet_return_t status = VMNET_SUCCESS;
      vmnet_network_configuration_ref how = vmnet_network_configuration_create(VMNET_SHARED_MODE, &status);
      if (!how) return nil;
      vmnet_network_ref network = NULL;
      if (vmnet_network_configuration_set_ipv4_subnet(how, &at, &mask) == VMNET_SUCCESS) network = vmnet_network_create(how, &status);
      CFRelease(how);
      if (!network) continue; // Another machine has this range.
      VZNetworkDeviceAttachment *made = [[VZVmnetNetworkDeviceAttachment alloc] initWithNetwork:network];
      CFRelease(network);
      return made;
    }
    return nil;
  }
  return [[VZNATNetworkDeviceAttachment alloc] init];
}

static NSString *text(const uint8_t *p, size_t n) { return [[NSString alloc] initWithBytes:p length:n encoding:NSUTF8StringEncoding]; }
static NSURL *file(const uint8_t *p, size_t n) { return [NSURL fileURLWithPath:text(p, n)]; }

// The provider creates a fresh private directory and clears its child's
// environment. Resolve the user's home independently of HOME for the same
// restrictions that sandbox-exec applies to an ordinary keeper.
bool mv_agent_jail(const uint8_t *socket, size_t n, const uint8_t *profile, size_t m, uint32_t seconds) {
  @autoreleasepool {
    NSString *path = text(socket, n), *rules = text(profile, m);
    NSString *dir = path.stringByDeletingLastPathComponent.stringByResolvingSymlinksInPath;
    struct stat st;
    if (!path.isAbsolutePath || stat(dir.fileSystemRepresentation, &st) || !S_ISDIR(st.st_mode) ||
        st.st_uid != getuid() || (st.st_mode & 077) ||
        !lstat(path.fileSystemRepresentation, &st) || errno != ENOENT) return false;
    NSDictionary *params = @{@"KEPT": dir, @"HOME": NSHomeDirectory()};
    for (NSString *key in params) {
      NSData *quoted = [NSJSONSerialization dataWithJSONObject:params[key]
        options:NSJSONWritingFragmentsAllowed | NSJSONWritingWithoutEscapingSlashes error:nil];
      if (!quoted) return false;
      rules = [rules stringByReplacingOccurrencesOfString:[NSString stringWithFormat:@"(param \"%@\")", key]
        withString:[[NSString alloc] initWithData:quoted encoding:NSUTF8StringEncoding]];
    }
    umask(077);
    alarm(seconds);
    return sandbox_init(rules.UTF8String, 0, NULL) == 0;
  }
}

static int refuse(NSError *e, uint8_t *log, size_t cap, uint64_t *len) {
  const char *why = (e.localizedFailureReason ?: e.localizedDescription ?: @"unknown reason").UTF8String;
  *len = MIN(strlen(why), cap);
  memcpy(log, why, *len);
  return REFUSED;
}

@interface Watch : NSObject <VZVirtualMachineDelegate>
@property dispatch_semaphore_t over;
@end
@implementation Watch
- (void)guestDidStopVirtualMachine:(VZVirtualMachine *)vm { dispatch_semaphore_signal(self.over); }
- (void)virtualMachine:(VZVirtualMachine *)vm didStopWithError:(NSError *)error { dispatch_semaphore_signal(self.over); }
@end

static VZVirtualMachine *vm;
static dispatch_queue_t queue;
static Watch *watch;

// Asks the machine for something and waits until it is done.
static NSError *ask(void (^what)(void (^done)(NSError *))) {
  dispatch_semaphore_t over = dispatch_semaphore_create(0);
  __block NSError *error = nil;
  dispatch_async(queue, ^{ what(^(NSError *e) { error = e; dispatch_semaphore_signal(over); }); });
  dispatch_semaphore_wait(over, DISPATCH_TIME_FOREVER);
  return error;
}

static VZSerialPortConfiguration *port(NSFileHandle *from, NSFileHandle *to) {
  VZVirtioConsoleDeviceSerialPortConfiguration *p = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
  p.attachment = [[VZFileHandleSerialPortAttachment alloc] initWithFileHandleForReading:from fileHandleForWriting:to];
  return p;
}

// The keeper owns one machine. Its initrd (or EFI variables) and console
// live together in the machine's private directory. Drain the serial port
// even when the host can no longer write the log.
static NSFileHandle *console_reader;

static NSFileHandle *console_output(NSURL *initrd) {
  NSURL *url = [initrd.URLByDeletingLastPathComponent URLByAppendingPathComponent:@"console.log"];
  int fd = open(url.fileSystemRepresentation, O_APPEND | O_CREAT | O_WRONLY | O_NOFOLLOW | O_CLOEXEC, 0600);
  if (fd < 0) return [NSFileHandle fileHandleForWritingAtPath:@"/dev/null"];
  NSFileHandle *log = [[NSFileHandle alloc] initWithFileDescriptor:fd closeOnDealloc:YES];
  NSPipe *pipe = [NSPipe pipe];
  console_reader = pipe.fileHandleForReading;
  console_reader.readabilityHandler = ^(NSFileHandle *reader) {
    uint8_t bytes[16384];
    ssize_t n = read(reader.fileDescriptor, bytes, sizeof bytes);
    if (n == 0) reader.readabilityHandler = nil;
    if (n <= 0) return;
    int out = log.fileDescriptor;
    struct stat st;
    if (fstat(out, &st)) return;
    if (st.st_size + n > 4 * 1024 * 1024 && ftruncate(out, 0)) return;
    (void)write(out, bytes, (size_t)n);
  };
  return pipe.fileHandleForWriting;
}

// `shares`: for each folder "r" or "w", its path and a zero byte.
static NSArray *folders(const uint8_t *shares, size_t n) {
  NSMutableArray *all = [NSMutableArray new];
  for (size_t at = 0; at < n; ) {
    size_t len = strnlen((const char *)shares + at, n - at);
    VZVirtioFileSystemDeviceConfiguration *share = [[VZVirtioFileSystemDeviceConfiguration alloc] initWithTag:[NSString stringWithFormat:@"share%lu", all.count]];
    share.share = [[VZSingleDirectoryShare alloc] initWithDirectory:[[VZSharedDirectory alloc] initWithURL:file(shares + at + 1, len - 1) readOnly:shares[at] != 'w']];
    [all addObject:share];
    at += len + 1;
  }
  return all;
}

// The one folder for the volumes given to a running machine; nil for a machine
// made without it. It holds only the volumes named: for each "r" or "w", its
// name, a zero byte, its folder and a zero byte.
static VZMultipleDirectoryShare *granted;

static void on_queue_set_volumes(VZVirtualMachine *m, VZDirectoryShare *share) {
  for (VZDirectorySharingDevice *d in m.directorySharingDevices)
    if ([d isKindOfClass:[VZVirtioFileSystemDevice class]] && [((VZVirtioFileSystemDevice *)d).tag isEqualToString:@"volumes"])
      ((VZVirtioFileSystemDevice *)d).share = share;
}

void mv_volumes(const uint8_t *list, size_t n) {
  @autoreleasepool {
    NSMutableDictionary *all = [NSMutableDictionary new];
    for (size_t at = 0; at < n; ) {
      const char *p = (const char *)list + at + 1;
      size_t name = strnlen(p, n - at - 1), folder = strnlen(p + name + 1, n - at - name - 2);
      all[text((const uint8_t *)p, name)] = [[VZSharedDirectory alloc] initWithURL:file((const uint8_t *)p + name + 1, folder) readOnly:list[at] != 'w'];
      at += name + folder + 3;
    }
    granted = [[VZMultipleDirectoryShare alloc] initWithDirectories:all];
    if (vm) dispatch_sync(queue, ^{ on_queue_set_volumes(vm, granted); });
  }
}

// Starts a machine, from `state` if there is one. `mark` tells saved machines
// apart: it is filled for a new one and must be the same for a saved one.
// `line` receives our end of its line to the guest.
int mv_start(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *shares, size_t shares_n,
             const uint8_t *disk, size_t disk_n, bool own_disk, const uint8_t *mac, size_t mac_n, uint32_t cpus, uint64_t memory_mib,
             const uint8_t *state, size_t state_n, uint8_t *mark, size_t mark_cap, uint64_t *mark_n,
             uint8_t *log, size_t log_cap, uint64_t *log_n, int32_t *line, bool balloon, const uint8_t *agent_args, size_t agent_args_n) {
  @autoreleasepool {
    NSError *e = nil;
    int ends[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends)) return REFUSED;
    // A large write window works for ordinary serial ports. The named
    // console emitted guest EOF mid-upload with that same window. Keep
    // its writes below a single guest page and let the bridge poll.
    for (int i = 0; i < 2; i++) {
      int room = agent_args_n && i == 0 ? 2048 : 1 << 20;
      if (setsockopt(ends[i], SOL_SOCKET, SO_SNDBUF, &room, sizeof room) && agent_args_n && i == 0) {
        close(ends[0]); close(ends[1]);
        return REFUSED;
      }
    }
    NSFileHandle *guest_end = [[NSFileHandle alloc] initWithFileDescriptor:ends[1] closeOnDealloc:YES];

    VZVirtualMachineConfiguration *c = [[VZVirtualMachineConfiguration alloc] init];
    if (kernel_n) {
      VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:file(kernel, kernel_n)];
      boot.initialRamdiskURL = file(initrd, initrd_n);
      // The guest makes a compressed swap beside the balloon, if its kernel can.
      boot.commandLine = agent_args_n ? text(agent_args, agent_args_n) :
        balloon ? @"console=hvc0 quiet panic=-1 rdinit=/init microvm.zram=1" : @"console=hvc0 quiet panic=-1 rdinit=/init";
      c.bootLoader = boot;
    } else {
      // The firmware starts the disk's own system; `initrd` is where it keeps its
      // settings.
      NSURL *at = file(initrd, initrd_n);
      VZEFIVariableStore *store = [[NSFileManager defaultManager] fileExistsAtPath:at.path]
                                      ? [[VZEFIVariableStore alloc] initWithURL:at]
                                      : [[VZEFIVariableStore alloc] initCreatingVariableStoreAtURL:at options:0 error:&e];
      if (!store) return refuse(e, log, log_cap, log_n);
      VZEFIBootLoader *boot = [[VZEFIBootLoader alloc] init];
      boot.variableStore = store;
      c.bootLoader = boot;
    }
    c.CPUCount = cpus;
    c.memorySize = memory_mib << 20;
    c.entropyDevices = @[ [[VZVirtioEntropyDeviceConfiguration alloc] init] ];
    if (agent_args_n) {
      if (!kernel_n || shares_n || disk_n || mac_n || state_n || balloon || granted) return REFUSED;
      VZVirtioConsoleDeviceConfiguration *console = [[VZVirtioConsoleDeviceConfiguration alloc] init];
      VZVirtioConsolePortConfiguration *agent = [[VZVirtioConsolePortConfiguration alloc] init];
      agent.name = @"vmon.gc4";
      agent.attachment = [[VZFileHandleSerialPortAttachment alloc] initWithFileHandleForReading:guest_end fileHandleForWriting:guest_end];
      console.ports[0] = agent;
      c.consoleDevices = @[ console ];
    } else {
      c.serialPorts = @[ port(nil, console_output(file(initrd, initrd_n))), port(guest_end, guest_end) ];
    }
    // Only when asked for, as a saved machine goes on with the same devices.
    if (balloon) c.memoryBalloonDevices = @[ [[VZVirtioTraditionalMemoryBalloonDeviceConfiguration alloc] init] ];
    NSArray *devices = folders(shares, shares_n);
    if (granted) {
      VZVirtioFileSystemDeviceConfiguration *slot = [[VZVirtioFileSystemDeviceConfiguration alloc] initWithTag:@"volumes"];
      slot.share = granted;
      devices = [devices arrayByAddingObject:slot];
    }
    c.directorySharingDevices = devices;
    if (disk_n) {
      VZStorageDeviceAttachment *held = nil;
      // A disk that is partly in the object store is served over the network
      // block device protocol, by a program beside this one.
      if (disk_n > 9 && !memcmp(disk, "nbd+unix:", 9)) {
        if (@available(macOS 14.0, *)) {
          held = [[VZNetworkBlockDeviceStorageDeviceAttachment alloc] initWithURL:[NSURL URLWithString:text(disk, disk_n)] error:&e];
        } else {
          return refuse([NSError errorWithDomain:@"microvm" code:1 userInfo:@{NSLocalizedDescriptionKey : @"A lazy disk needs macOS 14 or later; resume without --lazy."}], log, log_cap, log_n);
        }
      } else {
        held = [[VZDiskImageStorageDeviceAttachment alloc] initWithURL:file(disk, disk_n)
                                                              readOnly:!own_disk
                                                           cachingMode:VZDiskImageCachingModeAutomatic
                                                   // Emptying the cache of the drive itself each time makes a
                                                   // machine many times slower, and only a power cut needs it.
                                                   synchronizationMode:VZDiskImageSynchronizationModeFsync
                                                                 error:&e];
      }
      if (!held) return refuse(e, log, log_cap, log_n);
      c.storageDevices = @[ [[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:held] ];
    }
    if (mac_n) {
      VZVirtioNetworkDeviceConfiguration *net = [[VZVirtioNetworkDeviceConfiguration alloc] init];
      net.attachment = own_network();
      if (!net.attachment) return refuse([NSError errorWithDomain:@"microvm" code:1 userInfo:@{NSLocalizedDescriptionKey : @"macOS gave the machine no network."}], log, log_cap, log_n);
      net.MACAddress = [[VZMACAddress alloc] initWithString:text(mac, mac_n)];
      c.networkDevices = @[ net ];
    }
    VZGenericPlatformConfiguration *who = [[VZGenericPlatformConfiguration alloc] init];
    if (state_n) {
      VZGenericMachineIdentifier *same = [[VZGenericMachineIdentifier alloc] initWithDataRepresentation:[NSData dataWithBytes:mark length:*mark_n]];
      if (!same) return REFUSED;
      who.machineIdentifier = same;
    } else {
      NSData *m = who.machineIdentifier.dataRepresentation;
      if (m.length > mark_cap) return REFUSED;
      memcpy(mark, m.bytes, m.length);
      *mark_n = m.length;
    }
    c.platform = who;
    if (![c validateWithError:&e] || (!agent_args_n && ![c validateSaveRestoreSupportWithError:&e])) return refuse(e, log, log_cap, log_n);

    queue = dispatch_queue_create("microvm", DISPATCH_QUEUE_SERIAL);
    vm = [[VZVirtualMachine alloc] initWithConfiguration:c queue:queue];
    watch = [Watch new];
    watch.over = dispatch_semaphore_create(0);
    dispatch_sync(queue, ^{ vm.delegate = watch; });
    if (state_n) {
      NSURL *from = file(state, state_n);
      e = ask(^(void (^done)(NSError *)) { [vm restoreMachineStateFromURL:from completionHandler:done]; });
      if (!e) e = ask(^(void (^done)(NSError *)) { [vm resumeWithCompletionHandler:done]; });
    } else e = ask(^(void (^done)(NSError *)) { [vm startWithCompletionHandler:done]; });
    if (e) return refuse(e, log, log_cap, log_n);
    *line = ends[0];
    return DONE;
  }
}

// How much of its memory the machine may have now; the guest gives up the rest.
void mv_balloon(uint64_t mib) {
  @autoreleasepool {
    dispatch_sync(queue, ^{
      for (VZMemoryBalloonDevice *d in vm.memoryBalloonDevices)
        if ([d isKindOfClass:[VZVirtioTraditionalMemoryBalloonDevice class]])
          ((VZVirtioTraditionalMemoryBalloonDevice *)d).targetVirtualMachineMemorySize = mib << 20;
    });
  }
}

// Holds the machine still and writes its memory to a file. After a failure it runs on.
int mv_save(const uint8_t *path, size_t path_n, uint8_t *log, size_t log_cap, uint64_t *log_n) {
  @autoreleasepool {
    NSURL *to = file(path, path_n);
    NSError *e = ask(^(void (^done)(NSError *)) { [vm pauseWithCompletionHandler:done]; });
    if (e) return refuse(e, log, log_cap, log_n);
    e = ask(^(void (^done)(NSError *)) { [vm saveMachineStateToURL:to completionHandler:done]; });
    if (!e) return DONE;
    ask(^(void (^done)(NSError *)) { [vm resumeWithCompletionHandler:done]; });
    return refuse(e, log, log_cap, log_n);
  }
}

bool mv_go_on(void) {
  @autoreleasepool { return !ask(^(void (^done)(NSError *)) { [vm resumeWithCompletionHandler:done]; }); }
}

// Whether it still runs, by itself or because we have not ended it.
bool mv_alive(void) { return dispatch_semaphore_wait(watch.over, DISPATCH_TIME_NOW) != 0; }

void mv_end(void) {
  @autoreleasepool { ask(^(void (^done)(NSError *)) { if (vm.canStop) [vm stopWithCompletionHandler:done]; else done(nil); }); }
}

// Linux host calls are absent on a Mac. The Blood wrappers treat these as
// unavailable rather than as a successful virtualization backend.
bool mv_linux_here(void) { return false; }
size_t mv_host_probe(uint8_t *out, size_t cap) {
  const char *text = "{\"os\":\"macos\",\"kvm\":false,\"tap\":false,\"ksm\":0,\"hugepages\":0,\"vfio\":false,\"userfaultfd\":false,\"landlock\":false,\"conntrack\":false,\"nvidia\":false,\"windows\":false}";
  size_t n = strlen(text);
  if (n > cap) n = cap;
  memcpy(out, text, n);
  return n;
}
int mv_ksm_set(int on) { (void)on; return -1; }
int mv_ksm_run(void) { return -1; }
int mv_hugepage_reserve(uint64_t mb) { (void)mb; return -1; }
int mv_hugepage_touch(uint64_t bytes) { (void)bytes; return -1; }
int mv_pageout_file(const uint8_t *path, size_t n) { (void)path; (void)n; return -1; }
int mv_cow_check(const uint8_t *path, size_t n) { (void)path; (void)n; return -1; }
int mv_uffd_fill(const uint8_t *path, size_t n) { (void)path; (void)n; return -1; }
int mv_tap_open(const uint8_t *name, size_t n) { (void)name; (void)n; return -1; }
int mv_tap_close(int fd) { (void)fd; return 0; }
size_t mv_conntrack(uint8_t *out, size_t cap) { (void)out; (void)cap; return 0; }
size_t mv_vfio_list(uint8_t *out, size_t cap) {
  const char *none = "none";
  if (cap < 4) return 0;
  memcpy(out, none, 4);
  return 4;
}
int mv_vfio_open(void) { return -1; }
int mv_kvm_probe(void) { return -1; }
int mv_kvm_vm_smoke(void) { return -1; }
int mv_linux_jail(const uint8_t *kept, size_t n, uint32_t uid, uint32_t gid) { (void)kept; (void)n; (void)uid; (void)gid; return -1; }
int mv_cgroup_limit(const uint8_t *name, size_t n, uint64_t memory_max) { (void)name; (void)n; (void)memory_max; return -1; }
int mv_whp_probe(void) { return -1; }
size_t mv_whp_describe(uint8_t *out, size_t cap) {
  const char *text = "windows-host: not this process";
  size_t n = strlen(text);
  if (n > cap) n = cap;
  memcpy(out, text, n);
  return n;
}
