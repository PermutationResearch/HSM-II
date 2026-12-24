// One virtual machine through Apple's Virtualization framework. It gets a
// kernel, the guest program, one shared folder and two consoles. No network
// device is attached, so the guest has no way to reach one.
#import <Virtualization/Virtualization.h>
#include <pthread.h>
#include <stdatomic.h>
#include <unistd.h>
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

// `sizes` receives how much of `out` and of `log` was written.
int mv_run(const uint8_t *kernel, size_t kernel_n, const uint8_t *initrd, size_t initrd_n, const uint8_t *folder, size_t folder_n,
           const uint8_t *disk, size_t disk_n, bool writable, uint32_t cpus, uint64_t memory_mib, uint32_t seconds,
           uint8_t *out, size_t out_cap, uint8_t *log, size_t log_cap, uint64_t *sizes, size_t sizes_n) {
  @autoreleasepool {
    if (sizes_n < 2) return REFUSED;
    NSError *e = nil;
    VZVirtualMachineConfiguration *c = [[VZVirtualMachineConfiguration alloc] init];
    VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:file(kernel, kernel_n)];
    boot.initialRamdiskURL = file(initrd, initrd_n);
    boot.commandLine = @"console=hvc0 quiet panic=-1 rdinit=/init";
    c.bootLoader = boot;
    c.CPUCount = cpus;
    c.memorySize = memory_mib << 20;
    c.entropyDevices = @[ [[VZVirtioEntropyDeviceConfiguration alloc] init] ];

    dispatch_semaphore_t wake = dispatch_semaphore_create(0);
    Sink sinks[2] = {{.to = log, .cap = log_cap}, {.to = out, .cap = out_cap, .wake = wake}};
    NSMutableArray *ports = [NSMutableArray new];
    NSMutableArray<NSPipe *> *pipes = [NSMutableArray new];
    for (int i = 0; i < 2; i++) {
      NSPipe *p = [NSPipe pipe];
      sinks[i].fd = p.fileHandleForReading.fileDescriptor;
      VZVirtioConsoleDeviceSerialPortConfiguration *port = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
      port.attachment = [[VZFileHandleSerialPortAttachment alloc] initWithFileHandleForReading:nil fileHandleForWriting:p.fileHandleForWriting];
      [ports addObject:port];
      [pipes addObject:p];
    }
    c.serialPorts = ports;

    VZVirtioFileSystemDeviceConfiguration *share = [[VZVirtioFileSystemDeviceConfiguration alloc] initWithTag:@"work"];
    share.share = [[VZSingleDirectoryShare alloc] initWithDirectory:[[VZSharedDirectory alloc] initWithURL:file(folder, folder_n) readOnly:!writable]];
    c.directorySharingDevices = @[ share ];
    if (disk_n) {
      VZDiskImageStorageDeviceAttachment *image = [[VZDiskImageStorageDeviceAttachment alloc] initWithURL:file(disk, disk_n) readOnly:YES error:&e];
      if (!image) return refuse(e, log, log_cap, &sizes[1]);
      c.storageDevices = @[ [[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:image] ];
    }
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
