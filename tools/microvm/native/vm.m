// One virtual machine through Apple's Virtualization framework. It gets a
// kernel, the guest program, one shared folder and two consoles. No network
// device is attached, so the guest has no way to reach one.
#import <Virtualization/Virtualization.h>
#include <pthread.h>
#include <stdatomic.h>
#include <unistd.h>
#include <sys/socket.h>
#include "guest.inc"

enum { STOPPED, REFUSED, OUT_OF_TIME, TOO_MUCH };

size_t mv_guest(uint8_t *out, size_t cap) {
  if (cap >= guest_len) memcpy(out, guest, guest_len);
  return guest_len;
}

typedef struct { int fd; uint8_t *to; size_t cap; _Atomic size_t len; _Atomic bool over; dispatch_semaphore_t wake; } Sink;

// Keeps what fits and reads on, so a full pipe never blocks the machine.
static void *drain(void *arg) {
  Sink *s = arg;
  uint8_t spare[65536];
  ssize_t n;
  while ((n = read(s->fd, spare, sizeof spare)) > 0) {
    size_t have = s->len, take = MIN((size_t)n, s->cap - have);
    memcpy(s->to + have, spare, take);
    s->len = have + take;
    if (take < (size_t)n && !atomic_exchange(&s->over, true) && s->wake) dispatch_semaphore_signal(s->wake);
  }
  return NULL;
}

static NSString *text(const uint8_t *p, size_t n) { return [[NSString alloc] initWithBytes:p length:n encoding:NSUTF8StringEncoding]; }
static NSURL *file(const uint8_t *p, size_t n) { return [NSURL fileURLWithPath:text(p, n)]; }

@interface Watch : NSObject <VZVirtualMachineDelegate>
@property dispatch_semaphore_t wake;
@property NSError *error;
@end
@implementation Watch
- (void)guestDidStopVirtualMachine:(VZVirtualMachine *)vm { dispatch_semaphore_signal(self.wake); }
- (void)virtualMachine:(VZVirtualMachine *)vm didStopWithError:(NSError *)error { self.error = error; dispatch_semaphore_signal(self.wake); }
@end

static int refuse(NSError *e, uint8_t *log, size_t cap, uint64_t *len) {
  const char *why = (e.localizedFailureReason ?: e.localizedDescription ?: @"unknown reason").UTF8String;
  *len = MIN(strlen(why), cap);
  memcpy(log, why, *len);
  return REFUSED;
}

// What every machine has: a kernel, the guest program, one folder and maybe a disk.
static VZVirtualMachineConfiguration *machine(NSURL *kernel, NSURL *initrd, NSURL *folder, bool writable, NSURL *disk, uint32_t cpus, uint64_t memory_mib, NSArray *ports, NSError **e) {
  VZVirtualMachineConfiguration *c = [[VZVirtualMachineConfiguration alloc] init];
  VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:kernel];
  boot.initialRamdiskURL = initrd;
  boot.commandLine = @"console=hvc0 quiet panic=-1 rdinit=/init";
  c.bootLoader = boot;
  c.CPUCount = cpus;
  c.memorySize = memory_mib << 20;
  c.entropyDevices = @[ [[VZVirtioEntropyDeviceConfiguration alloc] init] ];
  c.serialPorts = ports;
  VZVirtioFileSystemDeviceConfiguration *share = [[VZVirtioFileSystemDeviceConfiguration alloc] initWithTag:@"work"];
  share.share = [[VZSingleDirectoryShare alloc] initWithDirectory:[[VZSharedDirectory alloc] initWithURL:folder readOnly:!writable]];
  c.directorySharingDevices = @[ share ];
  if (disk) {
    VZDiskImageStorageDeviceAttachment *image = [[VZDiskImageStorageDeviceAttachment alloc] initWithURL:disk readOnly:YES error:e];
    if (!image) return nil;
    c.storageDevices = @[ [[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:image] ];
  }
  return c;
}

static VZSerialPortConfiguration *port(NSFileHandle *from, NSFileHandle *to) {
  VZVirtioConsoleDeviceSerialPortConfiguration *p = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
  p.attachment = [[VZFileHandleSerialPortAttachment alloc] initWithFileHandleForReading:from fileHandleForWriting:to];
  return p;
}

// `sizes` receives how much of `out` and of `log` was written.
int mv_run(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *folder, size_t folder_n,
           const uint8_t *disk, size_t disk_n, bool writable, uint32_t cpus, uint64_t memory_mib, uint32_t seconds,
           uint8_t *out, size_t out_cap, uint8_t *log, size_t log_cap, uint64_t *sizes, size_t sizes_n) {
  @autoreleasepool {
    if (sizes_n < 2) return REFUSED;
    NSError *e = nil;
    dispatch_semaphore_t wake = dispatch_semaphore_create(0);
    Sink sinks[2] = {{.to = log, .cap = log_cap}, {.to = out, .cap = out_cap, .wake = wake}};
    NSMutableArray *ports = [NSMutableArray new];
    NSMutableArray<NSPipe *> *pipes = [NSMutableArray new];
    for (int i = 0; i < 2; i++) {
      NSPipe *p = [NSPipe pipe];
      sinks[i].fd = p.fileHandleForReading.fileDescriptor;
      [ports addObject:port(nil, p.fileHandleForWriting)];
      [pipes addObject:p];
    }
    VZVirtualMachineConfiguration *c = machine(file(kernel, kernel_n), file(initrd, initrd_n), file(folder, folder_n), writable, disk_n ? file(disk, disk_n) : nil, cpus, memory_mib, ports, &e);
    if (!c) return refuse(e, log, log_cap, &sizes[1]);
    if (![c validateWithError:&e]) return refuse(e, log, log_cap, &sizes[1]);

    dispatch_queue_t queue = dispatch_queue_create("microvm", DISPATCH_QUEUE_SERIAL);
    VZVirtualMachine *vm = [[VZVirtualMachine alloc] initWithConfiguration:c queue:queue];
    Watch *watch = [Watch new];
    watch.wake = wake;
    pthread_t readers[2];
    for (int i = 0; i < 2; i++) pthread_create(&readers[i], NULL, drain, &sinks[i]);
    dispatch_async(queue, ^{
      vm.delegate = watch;
      [vm startWithCompletionHandler:^(NSError *error) { if (error) { watch.error = error; dispatch_semaphore_signal(wake); } }];
    });
    bool late = dispatch_semaphore_wait(wake, dispatch_time(DISPATCH_TIME_NOW, (int64_t)seconds * NSEC_PER_SEC)) != 0;

    dispatch_semaphore_t gone = dispatch_semaphore_create(0);
    dispatch_async(queue, ^{
      if (vm.canStop) [vm stopWithCompletionHandler:^(NSError *error) { dispatch_semaphore_signal(gone); }];
      else dispatch_semaphore_signal(gone);
    });
    dispatch_semaphore_wait(gone, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC));
    for (int i = 0; i < 2; i++) {
      [pipes[i].fileHandleForWriting closeFile];
      pthread_join(readers[i], NULL);
      sizes[1 - i] = sinks[i].len;
    }
    if (watch.error) return refuse(watch.error, log, log_cap, &sizes[1]);
    return sinks[1].over ? TOO_MUCH : late ? OUT_OF_TIME : STOPPED;
  }
}

// A machine that stays ----------------------------------------------------------
// One in each process, driven from one thread.

static VZVirtualMachine *kept;
static dispatch_queue_t kept_queue;
static Watch *kept_watch;

// Asks the machine for something and waits until it is done.
static NSError *ask(void (^what)(void (^done)(NSError *))) {
  dispatch_semaphore_t over = dispatch_semaphore_create(0);
  __block NSError *error = nil;
  dispatch_async(kept_queue, ^{ what(^(NSError *e) { error = e; dispatch_semaphore_signal(over); }); });
  dispatch_semaphore_wait(over, DISPATCH_TIME_FOREVER);
  return error;
}

// Starts a machine, from `state` if there is one. `mark` tells saved machines
// apart: it is filled for a new one and must be the same for a saved one.
// `line` receives our end of its line to the guest.
int mv_keep(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *folder, size_t folder_n,
            const uint8_t *disk, size_t disk_n, bool writable, uint32_t cpus, uint64_t memory_mib, const uint8_t *state, size_t state_n,
            uint8_t *mark, size_t mark_cap, uint64_t *mark_n, uint8_t *log, size_t log_cap, uint64_t *log_n, int32_t *line) {
  @autoreleasepool {
    NSError *e = nil;
    int ends[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends)) return REFUSED;
    // Room for a large piece, so that the machine seldom waits for us.
    int room = 1 << 20;
    for (int i = 0; i < 2; i++) setsockopt(ends[i], SOL_SOCKET, SO_SNDBUF, &room, sizeof room);
    NSFileHandle *guest = [[NSFileHandle alloc] initWithFileDescriptor:ends[1] closeOnDealloc:YES];
    NSArray *ports = @[ port(nil, [NSFileHandle fileHandleForWritingAtPath:@"/dev/null"]), port(guest, guest) ];
    VZVirtualMachineConfiguration *c = machine(file(kernel, kernel_n), file(initrd, initrd_n), file(folder, folder_n), writable, disk_n ? file(disk, disk_n) : nil, cpus, memory_mib, ports, &e);
    if (!c) return refuse(e, log, log_cap, log_n);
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
    if (![c validateWithError:&e] || ![c validateSaveRestoreSupportWithError:&e]) return refuse(e, log, log_cap, log_n);
    kept_queue = dispatch_queue_create("microvm", DISPATCH_QUEUE_SERIAL);
    kept = [[VZVirtualMachine alloc] initWithConfiguration:c queue:kept_queue];
    kept_watch = [Watch new];
    kept_watch.wake = dispatch_semaphore_create(0);
    dispatch_sync(kept_queue, ^{ kept.delegate = kept_watch; });
    if (state_n) {
      NSURL *from = file(state, state_n);
      e = ask(^(void (^done)(NSError *)) { [kept restoreMachineStateFromURL:from completionHandler:done]; });
      if (!e) e = ask(^(void (^done)(NSError *)) { [kept resumeWithCompletionHandler:done]; });
    } else e = ask(^(void (^done)(NSError *)) { [kept startWithCompletionHandler:done]; });
    if (e) return refuse(e, log, log_cap, log_n);
    *line = ends[0];
    return STOPPED;
  }
}

// Writes the machine to a file. It runs on afterwards if `on`, or if it could not be written.
int mv_save(const uint8_t *path, size_t path_n, bool on, uint8_t *log, size_t log_cap, uint64_t *log_n) {
  @autoreleasepool {
    NSURL *to = file(path, path_n);
    NSError *e = ask(^(void (^done)(NSError *)) { [kept pauseWithCompletionHandler:done]; });
    if (e) return refuse(e, log, log_cap, log_n);
    e = ask(^(void (^done)(NSError *)) { [kept saveMachineStateToURL:to completionHandler:done]; });
    if (on || e) {
      NSError *stuck = ask(^(void (^done)(NSError *)) { [kept resumeWithCompletionHandler:done]; });
      if (!e) e = stuck;
    }
    return e ? refuse(e, log, log_cap, log_n) : STOPPED;
  }
}

// Whether it still runs, by itself or because we have not ended it.
bool mv_alive(void) { return dispatch_semaphore_wait(kept_watch.wake, DISPATCH_TIME_NOW) != 0; }

void mv_end(void) {
  @autoreleasepool { ask(^(void (^done)(NSError *)) { if (kept.canStop) [kept stopWithCompletionHandler:done]; else done(nil); }); }
}
