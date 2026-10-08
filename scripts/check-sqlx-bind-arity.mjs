#!/usr/bin/env node
// Fail CI when a runtime-checked sqlx statement's bind count cannot satisfy its
// placeholders (bead hsm-sqlx-bind-arity-gate-eqti).
//
// `sqlx::query` / `query_as` / `query_scalar` verify bind arity at RUN time. A
// statement whose highest placeholder is `$7` but which chains six `.bind()`
// calls compiles cleanly, passes clippy, and then fails on every execution with
// "bind message supplies 6 parameters, but prepared statement requires 7".
// While landing u2q.1 three rewritten statements briefly shipped exactly this,
// and only two of them produced so much as an unused-variable warning.
//
// What this gate does, per fluent call site:
//   max $N in the SQL literal (casts like `$7::boolean` attach to the
//   placeholder and repeats are legal — the MAX matters, not the count)
//   must equal the number of chained `.bind()` calls before the terminating
//   `.execute` / `.fetch_*`.
//
// What it deliberately does NOT decide, and reports as `unknown` instead of
// failing (the bead requires these listed, not silently skipped):
//   - builder-pattern sites: the query is stored in a variable and bound or
//     executed elsewhere (no terminator inside the statement);
//   - dynamic SQL (`format!`, a non-const identifier it cannot resolve);
//   - `query*_with` variants, whose arguments travel separately.
// Compile-time-checked macros (`query!`, `query_as!`) are out of scope: sqlx
// already verifies those against the schema at build time.
//
// A same-file `const NAME: &str = r#"..."#;` (or `"..."`) is resolved so the
// two known distant-literal sites (NATIVE_WORKER_TERMINAL_UPDATE_SQL,
// RLM_TERMINAL_UPDATE_SQL) are decided, not skipped.

import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'

// Default: scan the repository's src/ and crates/. Tests pass fixture
// directories as CLI arguments (absolute paths) instead.
const argRoots = process.argv.slice(2)
const root = argRoots.length ? '' : new URL('..', import.meta.url).pathname
const SCAN_ROOTS = argRoots.length ? argRoots : ['src', 'crates']
const CALL = /\bsqlx::(query_as|query_scalar|query)\b(::<[^;]*?>)?\s*\(/g
const TERMINATORS = /\.(execute|fetch_one|fetch_optional|fetch_all|fetch_many|fetch)\s*\(/

// Sites a human has verified by hand. Keyed `file:line` of the call site; keep
// each entry justified. Empty today — additions need a reason in the PR.
const ALLOWLIST = new Map([
])

function rustFiles(dir) {
  const out = []
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry)
    const st = statSync(path)
    if (st.isDirectory()) {
      if (entry === 'target' || entry === 'node_modules' || entry === 'vendor') continue
      out.push(...rustFiles(path))
    } else if (entry.endsWith('.rs')) {
      out.push(path)
    }
  }
  return out
}

// Consume a Rust string literal starting at `index` ("..." with escapes, or
// r/r#/r##"..."). Returns { value, end } or null.
function stringLiteralAt(source, index) {
  let i = index
  if (source[i] === 'r') {
    let hashes = 0
    let j = i + 1
    while (source[j] === '#') { hashes += 1; j += 1 }
    if (source[j] !== '"') return null
    const close = '"' + '#'.repeat(hashes)
    const start = j + 1
    const end = source.indexOf(close, start)
    if (end < 0) return null
    return { value: source.slice(start, end), end: end + close.length }
  }
  if (source[i] !== '"') return null
  let value = ''
  for (let j = i + 1; j < source.length; j += 1) {
    const ch = source[j]
    if (ch === '\\') { value += source[j + 1] ?? ''; j += 1; continue }
    if (ch === '"') return { value, end: j + 1 }
    value += ch
  }
  return null
}

// Resolve the first argument of the call at `argStart`: a string literal, a
// same-file `const NAME: &str = <literal>;`, or unresolvable (null).
function resolveSql(source, argStart, consts) {
  let i = argStart
  while (/\s/.test(source[i])) i += 1
  while (source[i] === '&' || source[i] === '*') i += 1
  const literal = stringLiteralAt(source, i)
  if (literal) return literal.value
  const ident = /^[A-Za-z_][A-Za-z0-9_]*/.exec(source.slice(i, i + 128))
  if (ident && consts.has(ident[0])) return consts.get(ident[0])
  return null
}

function fileConsts(source) {
  const consts = new Map()
  const decl = /\b(?:pub(?:\(crate\))?\s+)?(?:const|static)\s+([A-Z0-9_]+)\s*:\s*&\s*(?:'static\s+)?str\s*=\s*/g
  for (let m; (m = decl.exec(source)); ) {
    const literal = stringLiteralAt(source, decl.lastIndex)
    if (literal) consts.set(m[1], literal.value)
  }
  return consts
}

function maxPlaceholder(sql) {
  // `$N` inside a single-quoted SQL string is literal text, not a placeholder
  // (e.g. tests matching other backends' queries via
  // `query LIKE '%...hashtext($1)...%'`). Strip quoted segments first;
  // '' is the in-string escape for a quote.
  const withoutLiterals = sql.replace(/'(?:[^']|'')*'/g, "''")
  let max = 0
  for (const m of withoutLiterals.matchAll(/\$(\d+)/g)) max = Math.max(max, Number(m[1]))
  return max
}

// The statement span: from the call keyword to the first `;` at bracket depth
// zero relative to the scan start (including match-arm commas), or to the closing brace of the enclosing
// block (depth going negative) for tail expressions that end a function
// without a semicolon — without that stop, a tail-expression site would
// swallow the next function's query and mis-count its binds. A `,` at depth
// zero also ends it: that is a match arm or call argument whose expression is
// the query, and the next arm's binds are not this statement's. Callers start
// the scan at the call's opening `(` so a turbofish comma (`::<_, Row>`) is
// never mistaken for that boundary.
function statementSpan(source, from) {
  let depth = 0
  for (let i = from; i < source.length; i += 1) {
    const ch = source[i]
    if (ch === '"' || (ch === 'r' && /^r#*"/.test(source.slice(i, i + 8)))) {
      const lit = stringLiteralAt(source, i)
      if (lit) { i = lit.end - 1; continue }
    }
    if (ch === '{' && depth === 0) {
      // A bare block at chain depth means the fluent expression ended and a
      // body begins (`if let ... = query(...).fetch(...)? {`); closures open
      // their braces inside parentheses, so they never hit this.
      return source.slice(from, i)
    }
    if (ch === '(' || ch === '[' || ch === '{') depth += 1
    else if (ch === ')' || ch === ']' || ch === '}') {
      depth -= 1
      if (depth < 0) return source.slice(from, i)
    } else if ((ch === ';' || ch === ',') && depth === 0) return source.slice(from, i + 1)
  }
  return source.slice(from)
}

const violations = []
const unknowns = []
let decided = 0

for (const scanRoot of SCAN_ROOTS) {
  for (const file of rustFiles(join(root, scanRoot))) {
    const source = readFileSync(file, 'utf8')
    const rel = relative(root, file)
    const consts = fileConsts(source)
    for (let m; (m = CALL.exec(source)); ) {
      const line = source.slice(0, m.index).split('\n').length
      const site = `${rel}:${line}`
      if (ALLOWLIST.has(site)) { decided += 1; continue }
      const span = statementSpan(source, m.index + m[0].length - 1)
      const sql = resolveSql(source, m.index + m[0].length, consts)
      if (sql === null) {
        unknowns.push(`${site} (dynamic or unresolvable SQL argument)`)
        continue
      }
      if (!TERMINATORS.test(span)) {
        unknowns.push(`${site} (builder pattern: no terminator in statement)`)
        continue
      }
      const want = maxPlaceholder(sql)
      const got = (span.match(/\.bind\s*\(/g) ?? []).length
      decided += 1
      if (got !== want) {
        violations.push(
          `${site}: statement's highest placeholder is $${want} but the chain binds ${got}`,
        )
      }
    }
  }
}

if (unknowns.length > 0) {
  console.log(`undecidable sqlx call sites (${unknowns.length}) — verified by their own tests, not this gate:`)
  for (const site of unknowns) console.log(`  ${site}`)
}
if (violations.length > 0) {
  console.error(`sqlx bind arity violations (${violations.length}):`)
  for (const violation of violations) console.error(`  ${violation}`)
  console.error('A mismatched bind count fails at RUN time on every execution of the statement.')
  process.exit(1)
}
console.log(`OK: sqlx bind arity holds across ${decided} decidable call sites`)
