# vmm: our own machine on Hypervisor.framework

Stage 1 of a machine of our own, apart from microvm, which keeps using Apple's
Virtualization framework. It boots an arm64 kernel with one processor and prints
its serial console:

    bash build.sh
    ./vmm ~/hsm-stack/assets-0.4.1/vmon-assets-aarch64/vmon-kernel-aarch64

There is no disk yet, so the kernel should end with "Unable to mount root fs"
and power off. It needs macOS 15 or later.

On Apple silicon with macOS 26, the three Blood tests passed and the
vibemon 0.4.1 kernel reached the expected root filesystem panic. This
checks the serial console and boot path only. Use [microvm](../microvm/README.md)
for a guest with a disk and a working shell.

On Linux, `check.sh` type-checks the Mac target and validates the generated
device tree with `dtc`.
