#!/usr/bin/env python3
"""List the CUDA devices and check a one-MiB host/device copy on each one."""

import ctypes as c
import sys


def library(*names):
    for name in names:
        try:
            return c.CDLL(name)
        except OSError:
            pass
    raise RuntimeError(f"cannot load {names[0]}")


def call(fn, *args):
    code = fn(*args)
    if code:
        raise RuntimeError(f"{fn.__name__} failed with CUDA error {code}")


def version(fn):
    v = c.c_int()
    call(fn, c.byref(v))
    return f"{v.value // 1000}.{v.value % 1000 // 10}"


def round_trip(runtime, index):
    call(runtime.cudaSetDevice, index)
    payload = bytes(range(256)) * 4096
    size = c.c_size_t(len(payload))
    device = c.c_void_p()
    result = c.create_string_buffer(len(payload))
    call(runtime.cudaMalloc, c.byref(device), size)
    try:
        call(runtime.cudaMemcpy, device, c.c_char_p(payload), size, 1)  # host to device
        call(runtime.cudaMemcpy, result, device, size, 2)  # device to host
    finally:
        call(runtime.cudaFree, device)
    if result.raw != payload:
        raise RuntimeError(f"GPU {index} returned corrupted data")


def main():
    driver = library("libcuda.so.1", "libcuda.so")
    call(driver.cuInit, 0)
    count = c.c_int()
    call(driver.cuDeviceGetCount, c.byref(count))
    print(f"CUDA driver API {version(driver.cuDriverGetVersion)}, {count.value} GPU(s)")
    if not count.value:
        raise RuntimeError("no GPU visible")
    runtime = library("libcudart.so.13", "libcudart.so.12", "libcudart.so")
    print(f"CUDA runtime {version(runtime.cudaRuntimeGetVersion)}")
    for index in range(count.value):
        device, memory = c.c_int(), c.c_size_t()
        name = c.create_string_buffer(256)
        call(driver.cuDeviceGet, c.byref(device), index)
        call(driver.cuDeviceGetName, name, len(name), device)
        call(driver.cuDeviceTotalMem_v2, c.byref(memory), device)
        print(f"GPU {index}: {name.value.decode(errors='replace')} ({memory.value >> 20} MiB)")
        round_trip(runtime, index)
        print(f"GPU {index}: 1 MiB device memory round trip ok")
    print("ok")


if __name__ == "__main__":
    try:
        main()
    except (AttributeError, RuntimeError) as error:
        sys.exit(f"vmon-gpu-check: {error}")
