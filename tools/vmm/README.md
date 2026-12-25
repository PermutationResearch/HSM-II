# vmm: our own machine on Hypervisor.framework

Stage 1 of a machine of our own, apart from microvm, which keeps using Apple's
Virtualization framework. It boots an arm64 kernel with one processor and prints
its serial console:

    bash build.sh
    ./vmm ~/.local/share/microvm/assets/Image-arm64

There is no disk yet, so the kernel should end with "Unable to mount root fs"
and power off. It needs macOS 15 or later.

**Not yet run.** `check.sh` shows, on Linux, that it type-checks for the Mac and
that the device tree and the exit handling do what their tests say.
