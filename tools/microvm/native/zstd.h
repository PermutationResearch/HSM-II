// A zstd decoder after RFC 8878, decoding only, for the guest program, which is
// built without headers. It reads a layer that may be anyone's, as root: every
// size and offset is checked, a window is at most 128 MiB (what zstd itself
// takes by default), and checksums are verified. Dictionaries are not taken.
//
// The file that includes this has `byte`, `size_t`, `malloc`, `free`, `memcpy`,
// `memset` and `int fill(int fd, char *into, size_t n)`, which reads all of n
// bytes or says no. `zstd_next` gives one block of the output at a time.

typedef unsigned long long zu64;

enum { ZBLOCK = 1 << 17, ZWINDOW_MOST = 1 << 27 };

// A table of finite state entropy: what a state stands for and where it goes on.
struct zfse { int log; byte symbol[512], bits[512]; unsigned short base[512]; };
struct zhuff { int log; byte symbol[2048], bits[2048]; };

struct zstd {
  int fd;
  const char *why; // set when it went wrong
  int in_frame, last, checked;
  zu64 size, produced; // what the frame says it holds, if it says
  int has_size;
  byte *window; // the output so far, of which the last `reach` bytes can be named
  size_t room, at, reach;
  zu64 repeat[3];
  struct zfse lengths, offsets, matches, weights;
  struct zhuff huff;
  int has_lengths, has_offsets, has_matches, has_huff;
  byte block[ZBLOCK], literals[ZBLOCK];
  // XXH64 of the output, kept as it comes.
  zu64 hash[4];
  byte held[32];
  size_t holding;
};

static int zbad(struct zstd *z, const char *why) { if (!z->why) z->why = why; return 0; }
static int zget(struct zstd *z, void *into, size_t n) { return fill(z->fd, into, n) || zbad(z, "it is cut off"); }
static zu64 zle(const byte *p, int n) { zu64 v = 0; for (int i = 0; i < n; i++) v |= (zu64)p[i] << 8 * i; return v; }
static int zhigh(unsigned long v) { int n = 0; while (v >>= 1) n++; return n; }

// XXH64, for the checksum of a frame.
#define ZP1 0x9E3779B185EBCA87ull
#define ZP2 0xC2B2AE3D27D4EB4Full
#define ZP3 0x165667B19E3779F9ull
#define ZP4 0x85EBCA77C2B2AE63ull
#define ZP5 0x27D4EB2F165667C5ull
static zu64 zturn(zu64 v, int n) { return v << n | v >> (64 - n); }
static zu64 zround(zu64 sum, zu64 lane) { return zturn(sum + lane * ZP2, 31) * ZP1; }
static void zhash_start(struct zstd *z) {
  z->hash[0] = ZP1 + ZP2; z->hash[1] = ZP2; z->hash[2] = 0; z->hash[3] = 0 - ZP1;
  z->holding = 0;
}
static void zhash_stripe(struct zstd *z, const byte *p) { for (int i = 0; i < 4; i++) z->hash[i] = zround(z->hash[i], zle(p + 8 * i, 8)); }
static void zhash_add(struct zstd *z, const byte *p, size_t n) {
  if (z->holding) {
    while (n && z->holding < 32) { z->held[z->holding++] = *p++; n--; }
    if (z->holding < 32) return;
    zhash_stripe(z, z->held);
    z->holding = 0;
  }
  for (; n >= 32; p += 32, n -= 32) zhash_stripe(z, p);
  memcpy(z->held, p, n);
  z->holding = n;
}
static zu64 zhash_end(struct zstd *z) {
  zu64 h;
  if (z->produced >= 32) {
    h = zturn(z->hash[0], 1) + zturn(z->hash[1], 7) + zturn(z->hash[2], 12) + zturn(z->hash[3], 18);
    for (int i = 0; i < 4; i++) h = (h ^ zround(0, z->hash[i])) * ZP1 + ZP4;
  } else h = ZP5;
  h += z->produced;
  const byte *p = z->held;
  size_t n = z->holding;
  for (; n >= 8; p += 8, n -= 8) h = zturn(h ^ zround(0, zle(p, 8)), 27) * ZP1 + ZP4;
  if (n >= 4) { h = zturn(h ^ zle(p, 4) * ZP1, 23) * ZP2 + ZP3; p += 4; n -= 4; }
  while (n--) h = zturn(h ^ *p++ * ZP5, 11) * ZP1;
  h = (h ^ h >> 33) * ZP2;
  h = (h ^ h >> 29) * ZP3;
  return h ^ h >> 32;
}

// Bits of a stream that is read from its end towards its start. `left` counts
// those not yet read, and goes below zero when more are asked for than there are.
struct zback { const byte *p; long left; };
static int zback_start(struct zstd *z, struct zback *b, const byte *p, size_t n) {
  if (!n || !p[n - 1]) return zbad(z, "a bit stream has no end");
  b->p = p;
  b->left = (long)(n - 1) * 8 + zhigh(p[n - 1]);
  return 1;
}
// n is at most 31. Bits from before the start are zero.
static zu64 zback_read(struct zback *b, int n) {
  b->left -= n;
  if (!n) return 0;
  long from = b->left;
  int missing = 0;
  if (from < 0) { missing = -from < n ? (int)-from : n; from = 0; n -= missing; }
  zu64 v = 0;
  if (n) {
    long first = from >> 3, end = (from + n + 7) >> 3;
    for (long i = first; i < end; i++) v |= (zu64)b->p[i] << 8 * (i - first);
    v = v >> (from & 7) & (((zu64)1 << n) - 1);
  }
  return v << missing;
}

// The description of a table of finite state entropy, and the table it makes.
// Gives how many bytes the description took, or 0.
static size_t zfse_read(struct zstd *z, struct zfse *t, const byte *p, size_t n, int most_log, int most_symbol) {
  size_t at = 0, end = n * 8;
#define ZBITS(count) ({ unsigned v_ = 0; for (int i_ = 0; i_ < (count); i_++, at++) if (at < end) v_ |= (p[at >> 3] >> (at & 7) & 1u) << i_; v_; })
  int log = 5 + ZBITS(4);
  if (log > most_log) return zbad(z, "a table is too large");
  int left = 1 << log, symbols = 0;
  short count[256];
  while (left > 0 && symbols <= most_symbol) {
    int bits = zhigh(left + 1) + 1;
    unsigned v = ZBITS(bits), low = (1u << (bits - 1)) - 1, threshold = (1u << bits) - 1 - (left + 1);
    if ((v & low) < threshold) { at--; v &= low; }
    else if (v > low) v -= threshold;
    int share = (int)v - 1;
    left -= share < 0 ? -share : share;
    count[symbols++] = share;
    if (!share)
      for (unsigned more = ZBITS(2); ; more = ZBITS(2)) {
        for (unsigned i = 0; i < more; i++) { if (symbols > most_symbol) return zbad(z, "a table names too much"); count[symbols++] = 0; }
        if (more != 3) break;
      }
    if (at > end) return zbad(z, "it is cut off");
  }
#undef ZBITS
  if (left || at > end) return zbad(z, "a table does not add up");
  int size = 1 << log, high = size, pos = 0;
  unsigned short next[256];
  for (int s = 0; s < symbols; s++) if (count[s] == -1) { t->symbol[--high] = s; next[s] = 1; }
  for (int s = 0; s < symbols; s++) {
    if (count[s] <= 0) continue;
    next[s] = count[s];
    for (int i = 0; i < count[s]; i++) {
      t->symbol[pos] = s;
      do pos = (pos + (size >> 1) + (size >> 3) + 3) & (size - 1); while (pos >= high);
    }
  }
  if (pos) return zbad(z, "a table does not add up");
  for (int i = 0; i < size; i++) {
    unsigned state = next[t->symbol[i]]++;
    t->bits[i] = log - zhigh(state);
    t->base[i] = (state << t->bits[i]) - size;
  }
  t->log = log;
  return (at + 7) / 8;
}

// The same from shares that are known beforehand.
static void zfse_fixed(struct zfse *t, const signed char *share, int symbols, int log) {
  int size = 1 << log, high = size, pos = 0;
  unsigned short next[64];
  for (int s = 0; s < symbols; s++) if (share[s] == -1) { t->symbol[--high] = s; next[s] = 1; }
  for (int s = 0; s < symbols; s++) {
    if (share[s] <= 0) continue;
    next[s] = share[s];
    for (int i = 0; i < share[s]; i++) {
      t->symbol[pos] = s;
      do pos = (pos + (size >> 1) + (size >> 3) + 3) & (size - 1); while (pos >= high);
    }
  }
  for (int i = 0; i < size; i++) {
    unsigned state = next[t->symbol[i]]++;
    t->bits[i] = log - zhigh(state);
    t->base[i] = (state << t->bits[i]) - size;
  }
  t->log = log;
}

// The description of the Huffman code of the literals. Gives its length, or 0.
static size_t zhuff_read(struct zstd *z, const byte *p, size_t n) {
  byte weight[256];
  size_t used;
  int found = 0;
  if (!n) return zbad(z, "it is cut off");
  if (p[0] >= 128) { // written out, four bits each
    found = p[0] - 127;
    used = 1 + (found + 1) / 2;
    if (used > n) return zbad(z, "it is cut off");
    for (int i = 0; i < found; i++) weight[i] = i & 1 ? p[1 + i / 2] & 15 : p[1 + i / 2] >> 4;
  } else { // packed with finite state entropy, by two states in turn
    used = 1 + p[0];
    if (used > n) return zbad(z, "it is cut off");
    size_t head = zfse_read(z, &z->weights, p + 1, p[0], 6, 255);
    if (!head) return 0;
    struct zback b;
    if (!zback_start(z, &b, p + 1 + head, p[0] - head)) return 0;
    struct zfse *t = &z->weights;
    unsigned state[2];
    state[0] = zback_read(&b, t->log);
    state[1] = zback_read(&b, t->log);
    for (int turn = 0; ; turn ^= 1) {
      if (found >= 254) return zbad(z, "too many weights");
      unsigned s = state[turn];
      weight[found++] = t->symbol[s];
      state[turn] = t->base[s] + zback_read(&b, t->bits[s]);
      if (b.left < 0) { weight[found++] = t->symbol[state[turn ^ 1]]; break; }
    }
  }
  // The last weight is what makes the sum a power of two.
  unsigned long sum = 0;
  for (int i = 0; i < found; i++) { if (weight[i] > 11) return zbad(z, "a weight is too large"); if (weight[i]) sum += 1ul << (weight[i] - 1); }
  if (!sum) return zbad(z, "a code with no weights");
  int log = zhigh(sum) + 1;
  unsigned long rest = (1ul << log) - sum;
  if (log > 11 || rest & (rest - 1)) return zbad(z, "weights do not add up");
  weight[found++] = zhigh(rest) + 1;
  // Codes by length, the longest first.
  int count[13] = {0};
  for (int i = 0; i < found; i++) if (weight[i]) count[log + 1 - weight[i]]++;
  unsigned long start[13];
  start[log] = 0;
  for (int bits = log; bits >= 1; bits--) {
    start[bits - 1] = start[bits] + count[bits] * (1ul << (log - bits));
    if (start[bits - 1] > 1ul << log) return zbad(z, "weights do not add up");
    memset(z->huff.bits + start[bits], bits, start[bits - 1] - start[bits]);
  }
  if (start[0] != 1ul << log) return zbad(z, "weights do not add up");
  for (int i = 0; i < found; i++) {
    if (!weight[i]) continue;
    int bits = log + 1 - weight[i];
    memset(z->huff.symbol + start[bits], i, 1ul << (log - bits));
    start[bits] += 1ul << (log - bits);
  }
  z->huff.log = log;
  z->has_huff = 1;
  return used;
}

// One stream of Huffman codes, which has to hold exactly `count` of them.
static int zhuff_stream(struct zstd *z, byte *into, size_t count, const byte *p, size_t n) {
  struct zback b;
  if (!zback_start(z, &b, p, n)) return 0;
  int log = z->huff.log;
  unsigned long state = zback_read(&b, log), mask = (1ul << log) - 1;
  for (size_t i = 0; i < count; i++) {
    into[i] = z->huff.symbol[state];
    int bits = z->huff.bits[state];
    state = (state << bits | zback_read(&b, bits)) & mask;
  }
  return b.left == -log || zbad(z, "a stream of literals does not end where it should");
}

// The literals of a block: sets how many there are. Gives the section's length, or 0.
static size_t zliterals(struct zstd *z, const byte *p, size_t n, size_t *count) {
  if (!n) return zbad(z, "it is cut off");
  int type = p[0] & 3, format = p[0] >> 2 & 3;
  if (type < 2) { // as they are, or one byte repeated
    size_t head = format == 1 ? 2 : format == 3 ? 3 : 1;
    if (head > n) return zbad(z, "it is cut off");
    size_t size = head == 1 ? p[0] >> 3 : zle(p, head) >> 4;
    size_t body = type == 0 ? size : 1;
    if (size > ZBLOCK || head + body > n) return zbad(z, "literals are too long");
    if (type == 0) memcpy(z->literals, p + head, size); else memset(z->literals, p[head], size);
    *count = size;
    return head + body;
  }
  size_t head = format < 2 ? 3 : format + 2;
  int width = format < 2 ? 10 : format == 2 ? 14 : 18;
  if (head > n) return zbad(z, "it is cut off");
  zu64 v = zle(p, head);
  size_t size = v >> 4 & ((1u << width) - 1), packed = v >> (4 + width) & ((1u << width) - 1);
  if (size > ZBLOCK || head + packed > n) return zbad(z, "literals are too long");
  const byte *at = p + head;
  size_t left = packed;
  if (type == 2) {
    size_t used = zhuff_read(z, at, left);
    if (!used) return 0;
    at += used; left -= used;
  } else if (!z->has_huff) return zbad(z, "there is no code to go on with");
  if (format == 0) {
    if (!zhuff_stream(z, z->literals, size, at, left)) return 0;
  } else { // four streams
    if (left < 6) return zbad(z, "it is cut off");
    size_t each = (size + 3) / 4, at_in = 6;
    if (3 * each > size) return zbad(z, "literals do not divide");
    for (int i = 0; i < 4; i++) {
      size_t len = i < 3 ? zle(at + 2 * i, 2) : left - at_in;
      if (at_in + len > left) return zbad(z, "it is cut off");
      if (!zhuff_stream(z, z->literals + i * each, i < 3 ? each : size - 3 * each, at + at_in, len)) return 0;
      at_in += len;
    }
  }
  *count = size;
  return head + packed;
}

static const signed char zshare_length[36] = {4,3,2,2,2,2,2,2,2,2,2,2,2,1,1,1,2,2,2,2,2,2,2,2,2,3,2,1,1,1,1,1,-1,-1,-1,-1};
static const signed char zshare_offset[29] = {1,1,1,1,1,1,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,-1,-1,-1,-1,-1};
static const signed char zshare_match[53] = {1,4,3,2,2,2,2,2,2,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,-1,-1,-1,-1,-1,-1,-1};
static const unsigned zlength_base[36] = {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,18,20,22,24,28,32,40,48,64,128,256,512,1024,2048,4096,8192,16384,32768,65536};
static const byte zlength_extra[36] = {0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,1,1,1,2,2,3,3,4,6,7,8,9,10,11,12,13,14,15,16};
static const unsigned zmatch_base[53] = {3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,37,39,41,43,47,51,59,67,83,99,131,259,515,1027,2051,4099,8195,16387,32771,65539};
static const byte zmatch_extra[53] = {0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,1,1,1,2,2,3,3,4,4,5,7,8,9,10,11,12,13,14,15,16};

// One of the three tables of a block, as its mode says it is written.
static int ztable(struct zstd *z, struct zfse *t, int *has, int mode, const byte *p, size_t n, size_t *at,
                  const signed char *share, int symbols, int log, int most_log, int most_symbol) {
  if (mode == 0) zfse_fixed(t, share, symbols, log);
  else if (mode == 1) {
    if (*at >= n || p[*at] > most_symbol) return zbad(z, "a table names too much");
    t->log = 0; t->symbol[0] = p[(*at)++]; t->bits[0] = 0; t->base[0] = 0;
  } else if (mode == 2) {
    size_t used = zfse_read(z, t, p + *at, n - *at, most_log, most_symbol);
    if (!used) return 0;
    *at += used;
  } else if (!*has) return zbad(z, "there is no table to go on with");
  *has = 1;
  return 1;
}

// Appends what a compressed block stands for to the window.
static int zcompressed(struct zstd *z, const byte *p, size_t n) {
  size_t literals, at = zliterals(z, p, n, &literals), used = 0, made = 0;
  if (!at || at >= n) return zbad(z, "it is cut off");
  byte *out = z->window + z->at;
  unsigned long count = p[at++];
  if (count >= 128) {
    if (at + (count == 255 ? 2 : 1) > n) return zbad(z, "it is cut off");
    if (count == 255) { count = zle(p + at, 2) + 0x7F00; at += 2; }
    else count = (count - 128) << 8 | p[at++];
  }
  if (count) {
    if (at >= n) return zbad(z, "it is cut off");
    int modes = p[at++];
    if (modes & 3) return zbad(z, "a reserved bit is set");
    if (!ztable(z, &z->lengths, &z->has_lengths, modes >> 6, p, n, &at, zshare_length, 36, 6, 9, 35) ||
        !ztable(z, &z->offsets, &z->has_offsets, modes >> 4 & 3, p, n, &at, zshare_offset, 29, 5, 8, 31) ||
        !ztable(z, &z->matches, &z->has_matches, modes >> 2 & 3, p, n, &at, zshare_match, 53, 6, 9, 52)) return 0;
    struct zback b;
    if (!zback_start(z, &b, p + at, n - at)) return 0;
    unsigned ll = zback_read(&b, z->lengths.log), of = zback_read(&b, z->offsets.log), ml = zback_read(&b, z->matches.log);
    for (unsigned long i = 0; i < count; i++) {
      int code = z->offsets.symbol[of], lcode = z->lengths.symbol[ll], mcode = z->matches.symbol[ml];
      // Read in two parts where there are more bits than one read takes.
      zu64 value = (zu64)1 << code;
      if (code > 16) { value += zback_read(&b, code - 16) << 16; value += zback_read(&b, 16); } else value += zback_read(&b, code);
      size_t match = zmatch_base[mcode] + zback_read(&b, zmatch_extra[mcode]);
      size_t length = zlength_base[lcode] + zback_read(&b, zlength_extra[lcode]);
      zu64 offset, *rep = z->repeat;
      if (value > 3) { offset = value - 3; rep[2] = rep[1]; rep[1] = rep[0]; rep[0] = offset; }
      else {
        int which = value - 1 + !length;
        if (!which) offset = rep[0];
        else {
          offset = which < 3 ? rep[which] : rep[0] - 1;
          if (which > 1) rep[2] = rep[1];
          rep[1] = rep[0];
          rep[0] = offset;
        }
      }
      if (length > literals - used || made + length + match > ZBLOCK) return zbad(z, "a block is too long");
      memcpy(out + made, z->literals + used, length);
      used += length;
      made += length;
      // What may be named is what this frame has made, as far back as its window.
      if (!offset || offset > z->produced + made || offset > z->reach) return zbad(z, "a match is out of reach");
      for (byte *to = out + made, *end = to + match; to < end; to++) *to = to[-(long)offset];
      made += match;
      if (i + 1 < count) {
        ll = z->lengths.base[ll] + zback_read(&b, z->lengths.bits[ll]);
        ml = z->matches.base[ml] + zback_read(&b, z->matches.bits[ml]);
        of = z->offsets.base[of] + zback_read(&b, z->offsets.bits[of]);
      }
      if (b.left < 0) return zbad(z, "the sequences are cut off");
    }
    if (b.left) return zbad(z, "the sequences do not end where they should");
  } else if (at != n) return zbad(z, "a block has more than it says");
  if (made + (literals - used) > ZBLOCK) return zbad(z, "a block is too long");
  memcpy(out + made, z->literals + used, literals - used);
  made += literals - used;
  z->at += made;
  z->produced += made;
  return 1;
}

// The header of a frame, after its magic number.
static int zframe(struct zstd *z) {
  byte head[14];
  if (!zget(z, head, 1)) return 0;
  int about = head[0], single = about & 32, id = (about & 3) == 3 ? 4 : about & 3;
  if (about & 8) return zbad(z, "a reserved bit is set");
  int size_bytes = about >> 6 ? 1 << (about >> 6) : single ? 1 : 0;
  int n = !single + id + size_bytes;
  if (!zget(z, head, n)) return 0;
  zu64 window = 0;
  if (!single) window = ((zu64)(8 + (head[0] & 7)) << (10 + (head[0] >> 3))) / 8;
  if (zle(head + !single, id)) return zbad(z, "it needs a dictionary");
  z->has_size = size_bytes != 0;
  z->size = zle(head + !single + id, size_bytes) + (size_bytes == 2 ? 256 : 0);
  if (single) window = z->size;
  if (window > ZWINDOW_MOST) return zbad(z, "its window is over 128 MiB");
  z->reach = window;
  // The window, a block to make, and room so that it is not moved every block.
  size_t room = window + window / 4 + 2 * ZBLOCK;
  if (room > z->room) {
    free(z->window);
    z->window = malloc(room);
    z->room = z->window ? room : 0;
    if (!z->window) return zbad(z, "there is no memory for its window");
  }
  z->at = 0;
  z->produced = 0;
  z->last = 0;
  z->checked = about & 4;
  z->repeat[0] = 1; z->repeat[1] = 4; z->repeat[2] = 8;
  z->has_lengths = z->has_offsets = z->has_matches = z->has_huff = 0;
  zhash_start(z);
  z->in_frame = 1;
  return 1;
}

// The next piece of the output: its length, 0 when the input has ended, or -1.
static long zstd_next(struct zstd *z, const byte **piece) {
  while (!z->why) {
    byte head[4];
    if (!z->in_frame) {
      if (!fill(z->fd, (char *)head, 1)) return 0;
      if (!zget(z, head + 1, 3)) break;
      unsigned long magic = zle(head, 4);
      if ((magic & ~15ul) == 0x184D2A50) { // a frame to skip
        if (!zget(z, head, 4)) break;
        for (size_t left = zle(head, 4); left; ) {
          size_t part = left < ZBLOCK ? left : ZBLOCK;
          if (!zget(z, z->block, part)) return -1;
          left -= part;
        }
        continue;
      }
      if (magic != 0xFD2FB528) { zbad(z, "this is not zstd"); break; }
      if (!zframe(z)) break;
      continue;
    }
    if (z->last) {
      if (z->has_size && z->produced != z->size) { zbad(z, "a frame is not of the size it says"); break; }
      if (z->checked) {
        if (!zget(z, head, 4)) break;
        if (zle(head, 4) != (zhash_end(z) & 0xffffffff)) { zbad(z, "the checksum is wrong"); break; }
      }
      z->in_frame = 0;
      continue;
    }
    if (!zget(z, head, 3)) break;
    unsigned long v = zle(head, 3), type = v >> 1 & 3, size = v >> 3;
    z->last = v & 1;
    size_t most = z->reach < ZBLOCK ? z->reach : ZBLOCK;
    if (type == 3 || size > most) { zbad(z, "a block is not one"); break; }
    if (z->at + ZBLOCK > z->room) { // keep what can still be named
      size_t keep = z->at < z->reach ? z->at : z->reach, from = z->at - keep;
      for (size_t i = 0; i < keep; i++) z->window[i] = z->window[from + i];
      z->at = keep;
    }
    size_t start = z->at;
    if (type == 0) {
      if (!zget(z, z->window + z->at, size)) break;
      z->at += size; z->produced += size;
    } else if (type == 1) {
      if (!zget(z, head, 1)) break;
      memset(z->window + z->at, head[0], size);
      z->at += size; z->produced += size;
    } else {
      if (!zget(z, z->block, size) || !zcompressed(z, z->block, size)) break;
    }
    if (z->has_size && z->produced > z->size) { zbad(z, "a frame is longer than it says"); break; }
    size_t made = z->at - start;
    if (z->checked) zhash_add(z, z->window + start, made);
    *piece = z->window + start;
    if (made) return made;
  }
  return -1;
}
