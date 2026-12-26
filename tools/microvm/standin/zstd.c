// The guest's zstd decoder as a program: standard input to standard output.
// standin/zstd.sh builds and tries it.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
typedef unsigned char byte;
static int fill(int fd, char *p, size_t n) {
  while (n) { long k = read(fd, p, n); if (k <= 0) return 0; p += k; n -= k; }
  return 1;
}
#include "../native/zstd.h"

int main(void) {
  struct zstd *z = calloc(1, sizeof *z);
  const byte *piece;
  long n;
  while ((n = zstd_next(z, &piece)) > 0) fwrite(piece, 1, n, stdout);
  if (n < 0) fprintf(stderr, "%s\n", z->why);
  free(z->window);
  free(z);
  return n < 0;
}
