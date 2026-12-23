// The whole C surface of code-index: SQLite and Tree-sitter behind calls that
// pass only integers, opaque handles and (pointer, length) pairs. No policy here.
#include <sqlite3.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <tree_sitter/api.h>

sqlite3 *ci_open(const char *path, size_t len) {
  char name[4096];
  if (len >= sizeof name || memchr(path, 0, len)) return NULL;
  memcpy(name, path, len);
  name[len] = 0;
  sqlite3 *db = NULL;
  if (sqlite3_open_v2(name, &db, SQLITE_OPEN_READWRITE, NULL) == SQLITE_OK) return db;
  sqlite3_close(db);
  return NULL;
}

sqlite3_stmt *ci_prepare(sqlite3 *db, const char *sql, size_t len) {
  sqlite3_stmt *stmt = NULL;
  sqlite3_prepare_v3(db, sql, (int)len, SQLITE_PREPARE_PERSISTENT, &stmt, NULL);
  return stmt;
}

// SQLite reads a NULL pointer as SQL NULL, so an empty value needs a real one.
int ci_bind_text(sqlite3_stmt *stmt, int at, const char *text, size_t len) {
  return sqlite3_bind_text(stmt, at, len ? text : "", (int)len, SQLITE_TRANSIENT);
}

int ci_bind_blob(sqlite3_stmt *stmt, int at, const void *data, size_t len) {
  return sqlite3_bind_blob(stmt, at, len ? data : "", (int)len, SQLITE_TRANSIENT);
}

void ci_rewind(sqlite3_stmt *stmt) {
  sqlite3_reset(stmt);
  sqlite3_clear_bindings(stmt);
}

// Copies at most `cap` bytes of a value and returns its full length.
static size_t copy(const void *from, size_t len, char *out, size_t cap) {
  if (from && len) memcpy(out, from, len < cap ? len : cap);
  return len;
}

size_t ci_column(sqlite3_stmt *stmt, int at, char *out, size_t cap) {
  const void *from = sqlite3_column_blob(stmt, at);
  return copy(from, (size_t)sqlite3_column_bytes(stmt, at), out, cap);
}

size_t ci_error(sqlite3 *db, char *out, size_t cap) {
  const char *text = sqlite3_errmsg(db);
  return copy(text, strlen(text), out, cap);
}

const TSLanguage *tree_sitter_rust(void), *tree_sitter_python(void),
    *tree_sitter_javascript(void), *tree_sitter_typescript(void), *tree_sitter_tsx(void),
    *tree_sitter_go(void), *tree_sitter_java(void), *tree_sitter_c(void), *tree_sitter_cpp(void);

// The order is `Language` in syntax.blood.
static const TSLanguage *(*const LANGUAGES[])(void) = {
    tree_sitter_rust, tree_sitter_python, tree_sitter_javascript, tree_sitter_typescript,
    tree_sitter_tsx,  tree_sitter_go,     tree_sitter_java,       tree_sitter_c,
    tree_sitter_cpp};

// A parsed file and a position in it.
typedef struct {
  TSTree *tree;
  TSTreeCursor at;
} Syntax;

Syntax *ci_parse(uint32_t language, const char *text, size_t len) {
  if (language >= sizeof LANGUAGES / sizeof *LANGUAGES || len > UINT32_MAX) return NULL;
  TSParser *parser = ts_parser_new();
  TSTree *tree = NULL;
  if (ts_parser_set_language(parser, LANGUAGES[language]()))
    tree = ts_parser_parse_string(parser, NULL, text, (uint32_t)len);
  ts_parser_delete(parser);
  Syntax *syntax = tree ? malloc(sizeof *syntax) : NULL;
  if (!syntax) {
    if (tree) ts_tree_delete(tree);
    return NULL;
  }
  syntax->tree = tree;
  syntax->at = ts_tree_cursor_new(ts_tree_root_node(tree));
  return syntax;
}

void ci_syntax_free(Syntax *syntax) {
  ts_tree_cursor_delete(&syntax->at);
  ts_tree_delete(syntax->tree);
  free(syntax);
}

bool ci_first_child(Syntax *syntax) { return ts_tree_cursor_goto_first_child(&syntax->at); }
bool ci_next_sibling(Syntax *syntax) { return ts_tree_cursor_goto_next_sibling(&syntax->at); }
bool ci_parent(Syntax *syntax) { return ts_tree_cursor_goto_parent(&syntax->at); }

static TSNode here(Syntax *syntax) { return ts_tree_cursor_current_node(&syntax->at); }

bool ci_is_named(Syntax *syntax) { return ts_node_is_named(here(syntax)); }
uint32_t ci_start_row(Syntax *syntax) { return ts_node_start_point(here(syntax)).row; }
uint32_t ci_byte_len(Syntax *syntax) {
  return ts_node_end_byte(here(syntax)) - ts_node_start_byte(here(syntax));
}

size_t ci_kind(Syntax *syntax, char *out, size_t cap) {
  const char *kind = ts_node_type(here(syntax));
  return copy(kind, strlen(kind), out, cap);
}
