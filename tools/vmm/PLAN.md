# Our own VMM on Hypervisor.framework

Lives in `tools/vmm` (its own Blood package). `tools/microvm` and the Virtualization.framework (VZ) machine are untouched and stay the default until ours passes the same suites.

## Why, and what it must do

VZ cannot map guest memory from a file or share it between machines, and gives no paging of memory. Those close rows 25 (copy-on-write RAM forks), 32 (idle-memory reclaim) and the memory halves of 113 (portable paused) and 114 (lazy resume).

It must boot the same kernel (arm64 Image), and give it: GICv3, timer, PSCI (more than one CPU), a serial port, virtio-mmio block (raw disk, and NBD for lazy disks), net, vsock (the guest program's whole protocol), console, balloon, file sharing (virtio-fs), entropy; snapshot with memory read on demand; warm forks that share unchanged memory.

## What stays

`native/guest.c` and everything above the machine (server, keeper, CLI, cluster) stay. The seam is the small `Machine` service in `main.blood` (start, save, go_on, alive, end, balloon, volumes, wait): ours must answer the same calls, or run as a helper process the keeper starts.

## Blood and Hypervisor.framework

- Blood can call it directly: `extern service` with `ffi.symbols: ["hv_*"]` and `frameworks: ["Hypervisor"]`. Stage 1 does, with 14 symbols; `blood build --emit ir` for arm64 macOS accepts it (not linked, not run).
- Raw addresses (mmap, copying guest memory, reading `hv_vcpu_exit_t`) need `std.Unsafe`, which a package cannot grant, so three functions are in `shim.c`.
- A vCPU belongs to the thread that created it. One CPU on the main thread is fine; for several, and for device threads, Blood's workers have to be checked for thread affinity, or the run loop goes to C. This is the main unknown.
- Entitlement `com.apple.security.hypervisor` (Apple: required for any process using the API, macOS 11+). Apple's pages say nothing of signing; that ad-hoc `codesign -s -` suffices is what vibemon does (its justfile) and what microvm already does for the virtualization entitlement.
- `hv_gic_*` (in-kernel GICv3 and saving its state) needs macOS 15. This Mac has 26.

## Stages

Line counts are estimates; vibemon's Rust for the same part is given to compare.

| #   | Runs                                                                                          | Ours (est.)                                  | vibemon                              | Rows                                                        | Provable on E2B                                                                          | Only on the Mac                  |
| --- | --------------------------------------------------------------------------------------------- | -------------------------------------------- | ------------------------------------ | ----------------------------------------------------------- | ---------------------------------------------------------------------------------------- | -------------------------------- |
| 1   | Kernel prints its console, panics for want of a root, powers off                              | written: see tools/vmm, about 450 with tests | hv/ 1.7k, arch/ 500, serial 100      | 300 begins                                                  | Type-check for macOS; device tree read by dtc; exit decoding, PSCI, serial as unit tests | Boot                             |
| 2   | virtio-mmio and block: boots our guest program from a disk, runs one command over the console | 500                                          | mmio 340, mod 1.1k, block 2k         | 301 (blk, rng)                                              | Virtqueue and block against a memory buffer in unit tests                                | Boot and run                     |
| 3   | vsock: the existing keeper drives it; `start`, `exec`, `stop`                                 | 500                                          | (in vibemon's console/agent channel) | 301 (console)                                               | Stream state machine in unit tests                                                       | `stay.test.mjs` subset           |
| 4   | Several CPUs, balloon, virtio-fs, net (through the existing egress process)                   | 1.8k, of which fs ~1k                        | net 1.1k, fs 2.5k                    | 301, 302, 32 (balloon + free-page reporting)                | FUSE replies and queue handling in unit tests                                            | All suites                       |
| 5   | Pause writes memory, GIC, CPU and device state; resume reads it                               | 600                                          | snapshot 2.7k, hvf state 300         | memory pause parity                                         | State round trip of devices                                                              | Save and resume                  |
| 6   | Memory mapped from the snapshot file, private: forks share unchanged pages                    | 200                                          | memory.rs 580                        | 25                                                          | Nothing                                                                                  | Fork 10, measure resident memory |
| 7   | Memory absent at first and filled on a fault (file or store)                                  | 500                                          | lazy_resume ~1k, pager               | 114, 113 memory halves                                      | Page source and its protocol                                                             | Fault handling                   |
| 8   | Idle reclaim and compressed pool; large pages only if measured to help                        | 600                                          | pager.rs                             | 32, 33 (KSM has no macOS equivalent we know of: stays open) | Pool logic                                                                               | Measurement                      |

Total about 5,000 lines of Blood and some C. Stage 7 is the riskiest: HVF reports a stage-2 fault as a data or instruction abort, which we can serve by mapping the page then (`hv_vm_map` per 16 KiB page); the cost of that per fault is unmeasured. A Mach exception handler or `mmap` of the file (stage 6) may make it unnecessary for local files.

Not planned: rows 303 (x86, Windows), 305 (VFIO), 265.

## What can be proven where

E2B Linux has no Hypervisor.framework: there, only type-checking for macOS, pure logic (device tree, decoding, virtqueues, device behaviour against a byte array) and independent readers (`dtc`, `qemu-img`, `qemu-nbd`). Everything that starts a machine runs only here. A KVM back end would let E2B boot it, at the price of a second platform to keep; not proposed.

## Smallest first step (done, unrun)

`tools/vmm`: `bash tools/vmm/build.sh`, then `./tools/vmm/vmm ~/.local/share/microvm/assets/Image-arm64`. It proves the whole path if the console shows "Linux version" and ends with the root-mount panic.
