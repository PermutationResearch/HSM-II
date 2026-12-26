// Windows Hypervisor Platform backend for x86_64 guests. Built only when the
// Blood Windows link is used. Linux and macOS keep the stubs in linux_host.c
// or the Mac stand-in.
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <windows.h>
#include <WinHvPlatform.h>

int mv_whp_probe(void) {
  WHV_CAPABILITY cap;
  UINT32 written = 0;
  HRESULT hr = WHvGetCapability(WHvCapabilityCodeHypervisorPresent, &cap, sizeof cap, &written);
  if (FAILED(hr) || !cap.HypervisorPresent) return -1;
  return 0;
}

size_t mv_whp_describe(uint8_t *out, size_t cap) {
  int ok = mv_whp_probe() == 0;
  const char *text = ok ? "windows-host: WHP present" : "windows-host: WHP missing";
  size_t n = strlen(text);
  if (n > cap) n = cap;
  memcpy(out, text, n);
  return n;
}

int mv_kvm_probe(void) { return -1; }
int mv_kvm_vm_smoke(void) { return -1; }
#else
int mv_whp_probe(void);
size_t mv_whp_describe(uint8_t *out, size_t cap);
#endif
