// Memory outside the Blood program's own: the guest's, and what HVF tells of an
// exit. Blood keeps raw addresses to std, so these three are in C.
#include <stddef.h>
#include <string.h>
#include <sys/mman.h>

unsigned long vmm_memory(unsigned long size) {
  void *at = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
  return at == MAP_FAILED ? 0 : (unsigned long)at;
}

void vmm_put(unsigned long to, const unsigned char *from, size_t n) { memcpy((void *)to, from, n); }

void vmm_take(unsigned long from, unsigned char *to, size_t n) { memcpy(to, (const void *)from, n); }
