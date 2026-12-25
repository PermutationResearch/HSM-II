/* Reference checker for code-index. Same file rules, SHA-256 hashes,
   Tree-sitter chunks and trigram grep. Built with FTLC. A compare script
   fails when this program and code-index disagree. */

#define _DEFAULT_SOURCE
#include <dirent.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <tree_sitter/api.h>
#include <sqlite3.h>

enum { MAX_FILE = 1024 * 1024, MAX_CHUNK = 2400, MERGE_BELOW = 800, WINDOW = 40 };

const TSLanguage *tree_sitter_rust(void), *tree_sitter_python(void),
    *tree_sitter_javascript(void), *tree_sitter_typescript(void), *tree_sitter_tsx(void),
    *tree_sitter_go(void), *tree_sitter_java(void), *tree_sitter_c(void), *tree_sitter_cpp(void);

typedef struct { unsigned char data[64]; unsigned bitlen[2]; unsigned state[8]; } Sha;

static unsigned rotr(unsigned x, unsigned n) { return (x >> n) | (x << (32 - n)); }

static void sha_transform(Sha *s, const unsigned char *data) {
  static const unsigned k[64] = {
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2};
  unsigned m[64], a, b, c, d, e, f, g, h, t1, t2;
  for (unsigned i = 0, j = 0; i < 16; i++, j += 4)
    m[i] = ((unsigned)data[j] << 24) | ((unsigned)data[j + 1] << 16) | ((unsigned)data[j + 2] << 8) | data[j + 3];
  for (unsigned i = 16; i < 64; i++) {
    unsigned s0 = rotr(m[i - 15], 7) ^ rotr(m[i - 15], 18) ^ (m[i - 15] >> 3);
    unsigned s1 = rotr(m[i - 2], 17) ^ rotr(m[i - 2], 19) ^ (m[i - 2] >> 10);
    m[i] = m[i - 16] + s0 + m[i - 7] + s1;
  }
  a = s->state[0]; b = s->state[1]; c = s->state[2]; d = s->state[3];
  e = s->state[4]; f = s->state[5]; g = s->state[6]; h = s->state[7];
  for (unsigned i = 0; i < 64; i++) {
    t1 = h + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + k[i] + m[i];
    t2 = (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c));
    h = g; g = f; f = e; e = d + t1; d = c; c = b; b = a; a = t1 + t2;
  }
  s->state[0] += a; s->state[1] += b; s->state[2] += c; s->state[3] += d;
  s->state[4] += e; s->state[5] += f; s->state[6] += g; s->state[7] += h;
}

static void sha_init(Sha *s) {
  s->bitlen[0] = s->bitlen[1] = 0;
  s->state[0] = 0x6a09e667; s->state[1] = 0xbb67ae85; s->state[2] = 0x3c6ef372; s->state[3] = 0xa54ff53a;
  s->state[4] = 0x510e527f; s->state[5] = 0x9b05688c; s->state[6] = 0x1f83d9ab; s->state[7] = 0x5be0cd19;
}

static void sha_update(Sha *s, const unsigned char *data, size_t len) {
  for (size_t i = 0; i < len; i++) {
    s->data[s->bitlen[0] / 8 % 64] = data[i];
    s->bitlen[0] += 8;
    if (s->bitlen[0] == 0) s->bitlen[1]++;
    if (s->bitlen[0] % 512 == 0) sha_transform(s, s->data);
  }
}

static void sha_hex(Sha *s, char out[65]) {
  unsigned i = s->bitlen[0] / 8 % 64;
  s->data[i++] = 0x80;
  if (i > 56) { while (i < 64) s->data[i++] = 0; sha_transform(s, s->data); i = 0; }
  while (i < 56) s->data[i++] = 0;
  unsigned long long bits = ((unsigned long long)s->bitlen[1] << 32) | s->bitlen[0];
  for (int b = 7; b >= 0; b--) s->data[56 + (7 - b)] = (unsigned char)(bits >> (b * 8));
  sha_transform(s, s->data);
  for (int n = 0; n < 8; n++)
    sprintf(out + n * 8, "%08x", s->state[n]);
}

static void sha256_hex(const void *data, size_t len, char out[65]) {
  Sha s; sha_init(&s); sha_update(&s, data, len); sha_hex(&s, out);
}

static int secret_name(const char *name) {
  char lower[256];
  size_t n = strlen(name);
  if (n >= sizeof lower) return 0;
  for (size_t i = 0; i <= n; i++) lower[i] = (char)((name[i] >= 'A' && name[i] <= 'Z') ? name[i] + 32 : name[i]);
  if (!strcmp(lower, ".env") || !strcmp(lower, ".envrc") || !strcmp(lower, ".netrc") ||
      !strcmp(lower, ".npmrc") || !strcmp(lower, ".pypirc") || !strcmp(lower, ".pgpass") ||
      !strcmp(lower, "credentials.json") || !strcmp(lower, "id_rsa") || !strcmp(lower, "id_ed25519"))
    return 1;
  if (!strncmp(lower, ".env.", 5) && strcmp(lower, ".env.example") && strcmp(lower, ".env.sample") &&
      strcmp(lower, ".env.template"))
    return 1;
  const char *suf[] = {".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"};
  for (size_t i = 0; i < sizeof suf / sizeof suf[0]; i++) {
    size_t m = strlen(suf[i]);
    if (n >= m && !strcmp(lower + n - m, suf[i])) return 1;
  }
  return 0;
}

static char *read_text(const char *path, size_t *len_out) {
  struct stat st;
  if (lstat(path, &st) || !S_ISREG(st.st_mode) || st.st_size > MAX_FILE) return NULL;
  const char *slash = strrchr(path, '/');
  if (secret_name(slash ? slash + 1 : path)) return NULL;
  FILE *f = fopen(path, "rb");
  if (!f) return NULL;
  char *buf = malloc((size_t)st.st_size + 1);
  if (!buf) { fclose(f); return NULL; }
  size_t n = fread(buf, 1, (size_t)st.st_size, f);
  fclose(f);
  buf[n] = 0;
  if (memchr(buf, 0, n)) { free(buf); return NULL; }
  /* Reject bytes that are not UTF-8, as the Rust reader does. */
  for (size_t i = 0; i < n; ) {
    unsigned char c = (unsigned char)buf[i];
    size_t need = c < 0x80 ? 1 : (c & 0xe0) == 0xc0 ? 2 : (c & 0xf0) == 0xe0 ? 3 : (c & 0xf8) == 0xf0 ? 4 : 0;
    if (!need || i + need > n) { free(buf); return NULL; }
    for (size_t k = 1; k < need; k++) if (((unsigned char)buf[i + k] & 0xc0) != 0x80) { free(buf); return NULL; }
    i += need;
  }
  *len_out = n;
  return buf;
}

typedef struct { char **path; size_t n, cap; } Paths;

static void paths_push(Paths *p, const char *rel) {
  if (p->n == p->cap) { p->cap = p->cap ? p->cap * 2 : 64; p->path = realloc(p->path, p->cap * sizeof *p->path); }
  p->path[p->n++] = strdup(rel);
}

static int cmp_str(const void *a, const void *b) { return strcmp(*(char *const *)a, *(char *const *)b); }

/* Gitignore, as code-index applies it. The root must sit in a git checkout. */
static int ignored(const char *root, const char *rel) {
  char cmd[8192];
  if (snprintf(cmd, sizeof cmd, "git -C '%s' check-ignore -q -- '%s'", root, rel) >= (int)sizeof cmd)
    return 0;
  int status = system(cmd);
  return status == 0;
}

static void walk(const char *root, const char *rel, Paths *out) {
  char dir[4096];
  if (rel[0]) snprintf(dir, sizeof dir, "%s/%s", root, rel);
  else snprintf(dir, sizeof dir, "%s", root);
  DIR *d = opendir(dir);
  if (!d) return;
  struct dirent *ent;
  while ((ent = readdir(d))) {
    if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, "..") || !strcmp(ent->d_name, ".git")) continue;
    /* code-index sets hidden(false), so dotfiles such as .gitignore are indexed. */
    char child[4096], full[4096];
    if (rel[0]) snprintf(child, sizeof child, "%s/%s", rel, ent->d_name);
    else snprintf(child, sizeof child, "%s", ent->d_name);
    if (ignored(root, child)) continue;
    snprintf(full, sizeof full, "%s/%s", root, child);
    struct stat st;
    if (lstat(full, &st)) continue;
    if (S_ISLNK(st.st_mode)) continue;
    if (S_ISDIR(st.st_mode)) walk(root, child, out);
    else if (S_ISREG(st.st_mode)) paths_push(out, child);
  }
  closedir(d);
}

typedef struct { char **line; size_t *len; size_t n; } Lines;

static Lines split_lines(const char *text, size_t n) {
  Lines L = {0};
  size_t cap = 0, start = 0;
  for (size_t i = 0; i <= n; i++) {
    if (i == n || text[i] == '\n') {
      if (i == n && start == n) break;
      size_t end = i;
      if (end > start && text[end - 1] == '\r') end--;
      if (L.n == cap) { cap = cap ? cap * 2 : 32; L.line = realloc(L.line, cap * sizeof *L.line); L.len = realloc(L.len, cap * sizeof *L.len); }
      L.line[L.n] = (char *)text + start;
      L.len[L.n] = end - start;
      L.n++;
      start = i + 1;
      if (i == n) break;
    }
  }
  return L;
}

static int blank(Lines *L, size_t i) {
  for (size_t k = 0; k < L->len[i]; k++) if (L->line[i][k] != ' ' && L->line[i][k] != '\t') return 0;
  return 1;
}

static size_t span_size(Lines *L, size_t a, size_t b) {
  size_t n = 0;
  for (size_t i = a; i < b; i++) n += L->len[i] + 1;
  return n;
}

static const TSLanguage *language_of(const char *path) {
  const char *dot = strrchr(path, '.');
  if (!dot) return NULL;
  const char *ext = dot + 1;
  if (!strcmp(ext, "rs")) return tree_sitter_rust();
  if (!strcmp(ext, "py") || !strcmp(ext, "pyi")) return tree_sitter_python();
  if (!strcmp(ext, "js") || !strcmp(ext, "jsx") || !strcmp(ext, "mjs") || !strcmp(ext, "cjs")) return tree_sitter_javascript();
  if (!strcmp(ext, "ts") || !strcmp(ext, "mts") || !strcmp(ext, "cts")) return tree_sitter_typescript();
  if (!strcmp(ext, "tsx")) return tree_sitter_tsx();
  if (!strcmp(ext, "go")) return tree_sitter_go();
  if (!strcmp(ext, "java")) return tree_sitter_java();
  if (!strcmp(ext, "c") || !strcmp(ext, "h")) return tree_sitter_c();
  if (!strcmp(ext, "cc") || !strcmp(ext, "cpp") || !strcmp(ext, "cxx") || !strcmp(ext, "hh") || !strcmp(ext, "hpp") || !strcmp(ext, "hxx")) return tree_sitter_cpp();
  return NULL;
}

static int leads(const char *kind) {
  return !strcmp(kind, "comment") || !strcmp(kind, "line_comment") || !strcmp(kind, "block_comment") ||
         !strcmp(kind, "attribute_item") || !strcmp(kind, "decorator") || !strcmp(kind, "inner_attribute_item");
}

typedef struct { unsigned start; int big; } Unit;

static void collect_units(TSNode node, Unit **units, size_t *n, size_t *cap) {
  unsigned count = ts_node_named_child_count(node);
  int have_lead = 0;
  unsigned lead = 0;
  for (unsigned i = 0; i < count; i++) {
    TSNode child = ts_node_named_child(node, i);
    const char *kind = ts_node_type(child);
    unsigned row = ts_node_start_point(child).row;
    if (leads(kind)) { if (!have_lead) { lead = row; have_lead = 1; } continue; }
    unsigned bytes = ts_node_end_byte(child) - ts_node_start_byte(child);
    if (*n == *cap) { *cap = *cap ? *cap * 2 : 16; *units = realloc(*units, *cap * sizeof **units); }
    (*units)[*n].start = have_lead ? lead : row;
    (*units)[*n].big = bytes >= MERGE_BELOW;
    (*n)++;
    have_lead = 0;
    if (bytes > MAX_CHUNK) collect_units(child, units, n, cap);
  }
}

typedef struct { unsigned first, last; char hash[65]; } Chunk;

static void push_piece(Lines *L, size_t start, size_t end, Chunk **out, size_t *n, size_t *cap) {
  while (start < end && blank(L, start)) start++;
  while (end > start && blank(L, end - 1)) end--;
  if (start == end) return;
  if (end - start > 1 && span_size(L, start, end) > MAX_CHUNK * 2) {
    size_t mid = start + (end - start) / 2;
    push_piece(L, start, mid, out, n, cap);
    push_piece(L, mid, end, out, n, cap);
    return;
  }
  size_t bytes = 0;
  for (size_t i = start; i < end; i++) bytes += L->len[i] + (i + 1 < end ? 1 : 0);
  char *piece = malloc(bytes + 1);
  size_t at = 0;
  for (size_t i = start; i < end; i++) {
    memcpy(piece + at, L->line[i], L->len[i]);
    at += L->len[i];
    if (i + 1 < end) piece[at++] = '\n';
  }
  if (*n == *cap) { *cap = *cap ? *cap * 2 : 8; *out = realloc(*out, *cap * sizeof **out); }
  (*out)[*n].first = (unsigned)start + 1;
  (*out)[*n].last = (unsigned)end;
  sha256_hex(piece, bytes, (*out)[*n].hash);
  free(piece);
  (*n)++;
}

static size_t chunks_of(const char *path, const char *text, size_t n, Chunk **out) {
  Lines L = split_lines(text, n);
  *out = NULL;
  if (!L.n) { free(L.line); free(L.len); return 0; }
  size_t *starts = NULL, ns = 0, scap = 0;
  const TSLanguage *lang = language_of(path);
  int used = 0;
  if (lang) {
    TSParser *parser = ts_parser_new();
    if (ts_parser_set_language(parser, lang)) {
      TSTree *tree = ts_parser_parse_string(parser, NULL, text, (uint32_t)n);
      if (tree) {
        Unit *units = NULL; size_t un = 0, ucap = 0;
        collect_units(ts_tree_root_node(tree), &units, &un, &ucap);
        if (un) {
          starts = malloc(sizeof *starts); starts[0] = 0; ns = 1; scap = 1;
          for (size_t i = 0; i < un; i++) {
            size_t current = starts[ns - 1];
            size_t start = units[i].start;
            if (start <= current) continue;
            size_t end = i + 1 < un ? (units[i + 1].start > start ? units[i + 1].start : start) : L.n;
            if (units[i].big || span_size(&L, current, start) >= MERGE_BELOW || span_size(&L, current, end) > MAX_CHUNK) {
              if (ns == scap) { scap *= 2; starts = realloc(starts, scap * sizeof *starts); }
              starts[ns++] = start;
            }
          }
          used = 1;
        }
        free(units);
        ts_tree_delete(tree);
      }
    }
    ts_parser_delete(parser);
  }
  if (!used) {
    for (size_t i = 0; i < L.n; i += WINDOW) {
      if (ns == scap) { scap = scap ? scap * 2 : 8; starts = realloc(starts, scap * sizeof *starts); }
      starts[ns++] = i;
    }
  }
  size_t cn = 0, ccap = 0;
  for (size_t i = 0; i < ns; i++) {
    size_t end = i + 1 < ns ? starts[i + 1] : L.n;
    push_piece(&L, starts[i], end, out, &cn, &ccap);
  }
  free(starts); free(L.line); free(L.len);
  return cn;
}

static void die(sqlite3 *db, const char *what) {
  fprintf(stderr, "%s: %s\n", what, db ? sqlite3_errmsg(db) : "sqlite");
  exit(1);
}

static int index_root(const char *root, const char *dbpath) {
  Paths paths = {0};
  walk(root, "", &paths);
  qsort(paths.path, paths.n, sizeof *paths.path, cmp_str);
  remove(dbpath);
  sqlite3 *db = NULL;
  if (sqlite3_open(dbpath, &db)) die(db, "open");
  sqlite3_exec(db, "PRAGMA journal_mode=WAL;", NULL, NULL, NULL);
  if (sqlite3_exec(db,
      "CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT UNIQUE, hash TEXT);"
      "CREATE TABLE chunks(file INTEGER, start_line INTEGER, end_line INTEGER, hash TEXT);"
      "CREATE VIRTUAL TABLE trigrams USING fts5(body, content='', contentless_delete=1, detail=none, tokenize='trigram');",
      NULL, NULL, NULL))
    die(db, "schema");
  sqlite3_stmt *ins_f, *ins_c, *ins_t;
  sqlite3_prepare_v2(db, "INSERT INTO files(path, hash) VALUES(?, ?)", -1, &ins_f, NULL);
  sqlite3_prepare_v2(db, "INSERT INTO chunks(file, start_line, end_line, hash) VALUES(?, ?, ?, ?)", -1, &ins_c, NULL);
  sqlite3_prepare_v2(db, "INSERT INTO trigrams(rowid, body) VALUES(?, ?)", -1, &ins_t, NULL);
  sqlite3_exec(db, "BEGIN", NULL, NULL, NULL);
  size_t files = 0, chunks = 0;
  for (size_t i = 0; i < paths.n; i++) {
    char full[4096];
    snprintf(full, sizeof full, "%s/%s", root, paths.path[i]);
    size_t len = 0;
    char *text = read_text(full, &len);
    if (!text) continue;
    char hash[65];
    sha256_hex(text, len, hash);
    sqlite3_bind_text(ins_f, 1, paths.path[i], -1, SQLITE_TRANSIENT);
    sqlite3_bind_text(ins_f, 2, hash, -1, SQLITE_TRANSIENT);
    if (sqlite3_step(ins_f) != SQLITE_DONE) die(db, "file");
    sqlite3_reset(ins_f); sqlite3_clear_bindings(ins_f);
    sqlite3_int64 id = sqlite3_last_insert_rowid(db);
    Chunk *ch = NULL;
    size_t cn = chunks_of(paths.path[i], text, len, &ch);
    for (size_t c = 0; c < cn; c++) {
      sqlite3_bind_int64(ins_c, 1, id);
      sqlite3_bind_int(ins_c, 2, (int)ch[c].first);
      sqlite3_bind_int(ins_c, 3, (int)ch[c].last);
      sqlite3_bind_text(ins_c, 4, ch[c].hash, -1, SQLITE_TRANSIENT);
      if (sqlite3_step(ins_c) != SQLITE_DONE) die(db, "chunk");
      sqlite3_reset(ins_c); sqlite3_clear_bindings(ins_c);
    }
    chunks += cn;
    free(ch);
    sqlite3_bind_int64(ins_t, 1, id);
    sqlite3_bind_text(ins_t, 2, text, (int)len, SQLITE_TRANSIENT);
    if (sqlite3_step(ins_t) != SQLITE_DONE) die(db, "trigram");
    sqlite3_reset(ins_t); sqlite3_clear_bindings(ins_t);
    free(text);
    files++;
  }
  sqlite3_exec(db, "COMMIT", NULL, NULL, NULL);
  printf("%zu files, %zu chunks\n", files, chunks);
  sqlite3_finalize(ins_f); sqlite3_finalize(ins_c); sqlite3_finalize(ins_t);
  sqlite3_close(db);
  for (size_t i = 0; i < paths.n; i++) free(paths.path[i]);
  free(paths.path);
  return 0;
}

static int utf8_chars(const char *s, size_t n) {
  int chars = 0;
  for (size_t i = 0; i < n; ) {
    unsigned char c = (unsigned char)s[i];
    i += c < 0x80 ? 1 : (c & 0xe0) == 0xc0 ? 2 : (c & 0xf0) == 0xe0 ? 3 : 4;
    chars++;
  }
  return chars;
}

static int grep_db(const char *root, const char *dbpath, const char *pattern, int limit) {
  sqlite3 *db = NULL;
  if (sqlite3_open_v2(dbpath, &db, SQLITE_OPEN_READONLY, NULL)) die(db, "open");
  sqlite3_stmt *q = NULL;
  int chars = utf8_chars(pattern, strlen(pattern));
  if (chars >= 3) {
    /* Quote each character trigram the way the Rust query does for ASCII. */
    char query[4096];
    size_t at = 0;
    const unsigned char *p = (const unsigned char *)pattern;
    size_t n = strlen(pattern);
    size_t offs[2048];
    size_t nc = 0;
    for (size_t i = 0; i < n && nc < 2047; ) {
      offs[nc++] = i;
      unsigned char c = p[i];
      i += c < 0x80 ? 1 : (c & 0xe0) == 0xc0 ? 2 : (c & 0xf0) == 0xe0 ? 3 : 4;
    }
    offs[nc] = n;
    for (size_t i = 0; i + 2 < nc; i++) {
      if (i) { memcpy(query + at, " AND ", 5); at += 5; }
      query[at++] = '"';
      for (size_t k = offs[i]; k < offs[i + 3]; k++) {
        if (pattern[k] == '"') query[at++] = '"';
        query[at++] = pattern[k];
      }
      query[at++] = '"';
    }
    query[at] = 0;
    sqlite3_prepare_v2(db,
      "SELECT f.path FROM trigrams t JOIN files f ON f.id = t.rowid WHERE trigrams MATCH ? ORDER BY f.path",
      -1, &q, NULL);
    sqlite3_bind_text(q, 1, query, -1, SQLITE_TRANSIENT);
  } else {
    sqlite3_prepare_v2(db, "SELECT path FROM files ORDER BY path", -1, &q, NULL);
  }
  int found = 0;
  while (sqlite3_step(q) == SQLITE_ROW && found < limit) {
    const char *path = (const char *)sqlite3_column_text(q, 0);
    char full[4096];
    snprintf(full, sizeof full, "%s/%s", root, path);
    size_t len = 0;
    char *text = read_text(full, &len);
    if (!text) continue;
    if (!strstr(text, pattern)) { free(text); continue; }
    Lines L = split_lines(text, len);
    for (size_t i = 0; i < L.n && found < limit; i++) {
      char saved = L.line[i][L.len[i]];
      L.line[i][L.len[i]] = 0;
      if (strstr(L.line[i], pattern)) {
        printf("%s:%zu:%s\n", path, i + 1, L.line[i]);
        found++;
      }
      L.line[i][L.len[i]] = saved;
    }
    free(L.line); free(L.len); free(text);
  }
  sqlite3_finalize(q);
  sqlite3_close(db);
  return 0;
}

static int dump_db(const char *dbpath) {
  sqlite3 *db = NULL;
  if (sqlite3_open_v2(dbpath, &db, SQLITE_OPEN_READONLY, NULL)) die(db, "open");
  sqlite3_stmt *q = NULL;
  sqlite3_prepare_v2(db, "SELECT path, hash FROM files ORDER BY path", -1, &q, NULL);
  while (sqlite3_step(q) == SQLITE_ROW)
    printf("file %s %s\n", sqlite3_column_text(q, 0), sqlite3_column_text(q, 1));
  sqlite3_finalize(q);
  sqlite3_prepare_v2(db,
    "SELECT f.path, c.start_line, c.end_line, c.hash FROM chunks c JOIN files f ON f.id = c.file ORDER BY f.path, c.start_line, c.end_line",
    -1, &q, NULL);
  while (sqlite3_step(q) == SQLITE_ROW)
    printf("chunk %s %d %d %s\n", sqlite3_column_text(q, 0), sqlite3_column_int(q, 1), sqlite3_column_int(q, 2), sqlite3_column_text(q, 3));
  sqlite3_finalize(q);
  sqlite3_close(db);
  return 0;
}

int main(int argc, char **argv) {
  if (argc == 4 && !strcmp(argv[1], "index")) return index_root(argv[2], argv[3]);
  if (argc == 5 && !strcmp(argv[1], "grep")) return grep_db(argv[2], argv[3], argv[4], 1000);
  if (argc == 3 && !strcmp(argv[1], "dump")) return dump_db(argv[2]);
  fprintf(stderr, "usage: check index ROOT DB | grep ROOT DB PATTERN | dump DB\n");
  return 2;
}
