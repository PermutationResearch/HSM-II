#!/usr/bin/env node
// Measures whether each handler-owned mutation route has a statically visible
// transaction-shaped call chain to a governance receipt writer. This is an
// observability ratchet for hsm-...-tbh.1.2.5.4, not proof of that Bead's full
// authenticated-receipt acceptance.
//
// The inventory proves every mutation REVALIDATES authority. It does not check
// whether the route reaches a governance receipt writer. A route can pass the
// inventory, take the authority lock, revalidate identity, commit its DML, and
// leave no governance event. This script finds that static coverage gap.
//
// Route discovery is delegated to the auth inventory (--all) rather than
// duplicated, so both scripts always agree on what a mutation route is.
//
//   node scripts/company-os-mutation-receipt-coverage.mjs
//   node scripts/company-os-mutation-receipt-coverage.mjs --summary
//   node scripts/company-os-mutation-receipt-coverage.mjs --check
//
// A receipt candidate is credited only when a transaction-shaped call chain
// from the handler reaches a governance-event writer. Two lanes count:
//   Rust  — record_governed_receipt*_tx, or a direct governance_events INSERT
//   SQL   — a plpgsql function whose body inserts into governance_events
// Ambiguity always resolves to "no receipt": a false yes would silently retire
// a real gap, a false no only costs a review.
//
// KNOWN LIMITS — this is a conservative static call-graph scan, not control-flow
// proof. It does not prove every successful DML path reaches the writer, nor
// that the receipt actor is the revalidated one. external_adapter::
// stage_external_success_tx, for example, writes a governance event whose actor
// is read from caller-supplied run.meta. Such a route counts as carrying a
// receipt here while still failing the Bead's stricter authenticated-receipt
// wording. Closing those gaps needs path and actor-provenance checks.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const sourceRoot = join(root, "src/company_os");
const migrationsRoot = join(root, "migrations");
const MAX_DEPTH = 5;

// --- shared parsing helpers (mirrored from the auth inventory; that file is
// under active edit, so this script stays self-contained rather than importing)

function balancedSlice(source, start, open = "(", close = ")") {
  let depth = 0;
  let string = false;
  let escaped = false;
  for (let i = start; i < source.length; i += 1) {
    const char = source[i];
    if (string) {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') string = false;
      continue;
    }
    if (char === '"') {
      string = true;
      continue;
    }
    if (char === open) depth += 1;
    else if (char === close) {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  return "";
}

function productionSource(source) {
  const testModule =
    /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z0-9_]+\s*\{/g;
  const ranges = [];
  for (const match of source.matchAll(testModule)) {
    const bodyStart = source.indexOf("{", match.index);
    const body = balancedSlice(source, bodyStart, "{", "}");
    if (body) ranges.push([match.index, bodyStart + body.length]);
  }
  if (ranges.length === 0) return source;
  let cursor = 0;
  let output = "";
  for (const [start, end] of ranges) {
    output += source.slice(cursor, start);
    output += "\n".repeat((source.slice(start, end).match(/\n/g) ?? []).length);
    cursor = end;
  }
  return output + source.slice(cursor);
}

function rustFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.isFile() && entry.name.endsWith(".rs") ? [path] : [];
  });
}

function functions(source) {
  const out = new Map();
  const pattern = /(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*(?:<[^(]*>)?\s*\(/g;
  for (const match of source.matchAll(pattern)) {
    // Match ends on the parameter list's own '(' — searching from match.index
    // would find the '(' in a `pub(crate)` qualifier instead.
    const params = balancedSlice(source, match.index + match[0].length - 1);
    const bodyStart = source.indexOf("{", match.index + match[0].length);
    if (bodyStart < 0) continue;
    const body = balancedSlice(source, bodyStart, "{", "}");
    if (!body) continue;
    // Overloads across files are keyed by name; first definition wins, and
    // ambiguous names are recorded so the walk can refuse to follow them.
    if (out.has(match[1])) out.get(match[1]).ambiguous = true;
    else out.set(match[1], { params, body, ambiguous: false });
  }
  return out;
}

// Byte ranges of `impl`/`trait` bodies. A function defined inside one is an
// associated function or method: Rust never resolves an unqualified `name(`
// call to it, so file-local resolution below must not either. `-> impl Trait {`
// return types also open a range here; that only hides functions nested in
// such a body, which errs toward "no receipt".
function implRanges(source) {
  const ranges = [];
  for (const match of source.matchAll(/\b(?:impl|trait)\b[^{;]*\{/g)) {
    const bodyStart = match.index + match[0].length - 1;
    const body = balancedSlice(source, bodyStart, "{", "}");
    if (body) ranges.push([bodyStart, bodyStart + body.length]);
  }
  return ranges;
}

// Flatten Rust use trees, including grouped module aliases such as
// `use super::{store::{self, Admission}, helper as local};`. Globs remain
// unresolved; conflicting local bindings stay ambiguous rather than borrowing
// a same-named function from another module.
function useBindings(source) {
  const out = new Map();
  const bind = (segments, alias) => {
    const name = segments.at(-1);
    const local = alias ?? name;
    if (!name || !local || name === "*") return;
    out.set(local, out.has(local) ? null : { path: segments.slice(0, -1), name });
  };
  for (const match of source.matchAll(/\buse\s+([^;]+);/g)) {
    const tokens = match[1].match(/::|[A-Za-z_][A-Za-z0-9_]*|[{},*]/g) ?? [];
    let cursor = 0;
    const tree = (prefix) => {
      const segments = [...prefix];
      while (cursor < tokens.length) {
        const token = tokens[cursor++];
        if (token === "{") {
          while (cursor < tokens.length && tokens[cursor] !== "}") {
            tree(segments);
            if (tokens[cursor] === ",") cursor += 1;
            else if (tokens[cursor] !== "}") return;
          }
          if (tokens[cursor] === "}") cursor += 1;
          return;
        }
        if (token === "*" || token === "}" || token === ",") return;
        segments.push(token);
        if (tokens[cursor] === "::") {
          cursor += 1;
          continue;
        }
        let alias;
        if (tokens[cursor] === "as") {
          cursor += 1;
          alias = tokens[cursor++];
        }
        if (segments.at(-1) === "self") segments.pop();
        bind(segments, alias);
        return;
      }
    };
    tree([]);
  }
  return out;
}

// Free functions a same-module unqualified call can name, keyed by name. A
// name defined more than once at that level stays ambiguous (null).
function freeFunctions(source) {
  const impls = implRanges(source);
  const out = new Map();
  const pattern = /(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*(?:<[^(]*>)?\s*\(/g;
  for (const match of source.matchAll(pattern)) {
    if (impls.some(([start, end]) => match.index > start && match.index < end)) continue;
    const params = balancedSlice(source, match.index + match[0].length - 1);
    if (/^\(\s*(?:&\s*(?:'[A-Za-z_]+\s+)?)?(?:mut\s+)?self\b/.test(params)) continue;
    const bodyStart = source.indexOf("{", match.index + match[0].length);
    if (bodyStart < 0) continue;
    const body = balancedSlice(source, bodyStart, "{", "}");
    if (!body) continue;
    out.set(match[1], out.has(match[1]) ? null : { params, body });
  }
  return out;
}

// --- receipt-writing SQL functions -----------------------------------------
// Receipts written from SQL are invisible to a Rust-only scan, and their
// INSERTs are schema-qualified (INSERT INTO public.governance_events), so a
// naive `governance_events` grep over .rs files misses them entirely.

function sqlFunctionBodies() {
  const bodies = new Map();
  if (!existsSync(migrationsRoot)) return bodies;
  const files = readdirSync(migrationsRoot).filter((name) => name.endsWith(".sql"));
  const createFn = /CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+(?:public\.)?([A-Za-z0-9_]+)\s*\(/gis;
  for (const name of files) {
    const source = readFileSync(join(migrationsRoot, name), "utf8");
    const marks = [...source.matchAll(createFn)];
    for (let i = 0; i < marks.length; i += 1) {
      const start = marks[i].index;
      const end = i + 1 < marks.length ? marks[i + 1].index : source.length;
      const body = source.slice(start, end);
      bodies.set(marks[i][1], body);
    }
  }
  return bodies;
}

function receiptWritingSqlFunctions() {
  const bodies = sqlFunctionBodies();
  const names = new Set(
    [...bodies]
      .filter(([, body]) => /INSERT\s+INTO\s+(?:public\.)?governance_events/i.test(body))
      .map(([name]) => name),
  );

  // A SECURITY DEFINER wrapper may delegate the mutation and its receipt to
  // another SQL function (the Gate-with-spend adapter is one example). Follow
  // that small SQL call graph so a Rust handler invoking the wrapper is not
  // reported as receipt-less merely because the INSERT lives one SQL function
  // deeper. This remains conservative: only functions defined in the
  // migrations are followed, and no Rust or arbitrary text is inferred.
  let changed = true;
  while (changed) {
    changed = false;
    for (const [name, body] of bodies) {
      if (names.has(name)) continue;
      for (const receiptName of names) {
        if (
          new RegExp(`\\b${receiptName.replace(/[.*+?^${}()|[\\]\\]/g, "\\$&")}\\s*\\(`, "i").test(
            body,
          )
        ) {
          names.add(name);
          changed = true;
          break;
        }
      }
    }
  }
  return names;
}

// --- Rust call-chain walk ---------------------------------------------------

const RECEIPT_RUST =
  /record_governed_receipt(?:_returning_id)?_tx\s*\(|INSERT\s+INTO\s+governance_events/i;
// Both public canonical forms own the same authority revalidation. The auth
// inventory verifies that the tuple wrapper delegates to the envelope form.
const ADMISSION = /revalidate_mutation_admission(?:_envelope)?_tx\s*\(/;
// A call is followed only when it plausibly stays inside the request's
// transaction: it must be handed a transaction/executor argument.
const TX_ARG =
  /&mut\s*\*{1,2}\s*tx\b|&mut\s+tx\b|&mut\s+savepoint\b|\btx\s*,|\bsavepoint\s*,|\bexecutor\b/;
// ...or the callee opens the request's transaction itself. A thin handler that
// delegates its whole body through helpers (including nested admission
// wrappers) passes no tx, but the downstream helper still owns the transaction
// the DML and receipt share. Follow only resolved free-function calls, with
// the same ambiguity and depth limits as the receipt walk.
const OWNS_TX = /(?:\.begin|begin_tenant_transaction)\s*\(/;

// Match free-function and module-qualified calls, but never Rust method calls.
// Without the preceding-dot check, `tx.rollback()` can resolve to an unrelated
// free handler named `rollback` and inherit that handler's receipt evidence.
// That is a harmful false positive: the route is credited for a receipt it
// never reaches.
const CALL = /\b([a-z_][A-Za-z0-9_]*)\s*\(/g;

function directCalls(body) {
  const calls = [];
  for (const match of body.matchAll(CALL)) {
    let prefix = match.index - 1;
    while (prefix >= 0 && /\s/.test(body[prefix])) prefix -= 1;
    if (prefix >= 0 && body[prefix] === ".") continue;
    calls.push({
      name: match[1],
      qualifier: pathQualifier(body, match.index),
      argsStart: match.index + match[0].length - 1,
    });
  }
  return calls;
}

// Resolve lexical Rust module coordinates, never a global filename suffix.
function modulePathFor(pathSegments, callerPath) {
  const path = callerPath.split("/");
  for (const segment of pathSegments) {
    if (segment === "crate") path.length = 0;
    else if (segment === "self") continue;
    else if (segment === "super") {
      if (path.length === 0) return null;
      path.pop();
    } else path.push(segment);
  }
  return path.join("/");
}

// The `a::b::` path segments written before a call name, outermost first.
function pathQualifier(body, nameStart) {
  const segments = [];
  let cursor = nameStart;
  for (;;) {
    let k = cursor - 1;
    while (k >= 0 && /\s/.test(body[k])) k -= 1;
    if (k < 1 || body[k] !== ":" || body[k - 1] !== ":") break;
    k -= 2;
    while (k >= 0 && /\s/.test(body[k])) k -= 1;
    const end = k + 1;
    while (k >= 0 && /[A-Za-z0-9_]/.test(body[k])) k -= 1;
    const segment = body.slice(k + 1, end);
    if (!segment) break;
    segments.unshift(segment);
    cursor = k + 1;
  }
  return segments;
}

if (process.argv.includes("--self-test")) {
  const calls = directCalls(`
    tx.rollback().await?;
    tx . rollback().await?;
    rollback(pool).await?;
    super::record_governed_receipt_tx(&mut *tx).await?;
    pool.begin().await?;
  `).map((call) => call.name);
  const expected = ["rollback", "record_governed_receipt_tx"];
  const qualifiers = directCalls(
    "super :: decision_episodes_http::receipt(&mut tx); receipt(&mut tx); Self::receipt(x);",
  ).map((call) => call.qualifier.join("::"));
  const expectedQualifiers = ["super::decision_episodes_http", "", "Self"];
  const imports = Object.fromEntries(
    useBindings(`
      use super::decision_episodes_http::{
          idempotency_key, receipt as decision_receipt,
      };
      use crate::company_os::tool_catalog::record_tx;
      use super::nested::{a::{b}, c};
      use super::{store::{self, Admission}, other as alias};
      use super::globbed::*;
    `),
  );
  const expectedImports = {
    idempotency_key: { path: ["super", "decision_episodes_http"], name: "idempotency_key" },
    decision_receipt: { path: ["super", "decision_episodes_http"], name: "receipt" },
    record_tx: { path: ["crate", "company_os", "tool_catalog"], name: "record_tx" },
    b: { path: ["super", "nested", "a"], name: "b" },
    c: { path: ["super", "nested"], name: "c" },
    store: { path: ["super"], name: "store" },
    Admission: { path: ["super", "store"], name: "Admission" },
    alias: { path: ["super"], name: "other" },
  };
  const modules = [
    modulePathFor(["super", "store"], "company_os/workspace_baseline/http"),
    modulePathFor(["crate", "company_os", "tool_catalog"], "company_os/other"),
    modulePathFor(["self"], "company_os/workspace_baseline/http"),
  ];
  const expectedModules = [
    "company_os/workspace_baseline/store",
    "company_os/tool_catalog",
    "company_os/workspace_baseline/http",
  ];
  const free = freeFunctions(`
    fn receipt(tx: &mut Tx) {}
    impl Store { fn helper(tx: &mut Tx) {} fn get(&self) {} }
    fn twice() {}
    fn twice() {}
  `);
  const freeShape = {
    receipt: Boolean(free.get("receipt")),
    helper: free.has("helper"),
    get: free.has("get"),
    twice: free.get("twice"),
  };
  const expectedFree = { receipt: true, helper: false, get: false, twice: null };
  const ok =
    JSON.stringify(calls) === JSON.stringify(expected) &&
    JSON.stringify(qualifiers) === JSON.stringify(expectedQualifiers) &&
    JSON.stringify(imports) === JSON.stringify(expectedImports) &&
    JSON.stringify(freeShape) === JSON.stringify(expectedFree) &&
    JSON.stringify(modules) === JSON.stringify(expectedModules);
  process.stdout.write(
    `${JSON.stringify({ ok, calls, expected, qualifiers, imports, free: freeShape, modules })}\n`,
  );
  process.exit(ok ? 0 : 1);
}

const sqlReceiptFunctions = receiptWritingSqlFunctions();

const allFunctions = new Map();
const ambiguous = new Set();
// file -> name -> free function (null when the file defines it twice)
const fileFunctions = new Map();
// file -> local name -> { module, name } bound by an explicit `use`
const fileImports = new Map();
// file -> its module path under src/ (`company_os/tool_catalog`)
const modulePaths = new Map();
for (const file of rustFiles(sourceRoot)) {
  const source = productionSource(readFileSync(file, "utf8"));
  for (const [name, entry] of functions(source)) {
    if (allFunctions.has(name)) ambiguous.add(name);
    else allFunctions.set(name, { ...entry, file, name });
  }
  const local = new Map();
  for (const [name, entry] of freeFunctions(source)) {
    local.set(name, entry && { ...entry, file, name });
  }
  fileFunctions.set(file, local);
  fileImports.set(file, useBindings(source));
  const relativeFile = relative(join(root, "src"), file);
  modulePaths.set(
    file,
    relativeFile.endsWith("/mod.rs")
      ? relativeFile.slice(0, -"/mod.rs".length)
      : relativeFile.slice(0, -".rs".length),
  );
}

// Resolve module aliases in the caller's lexical namespace before looking up
// a helper. A second `store.rs` elsewhere cannot hide or supply its evidence.
function moduleFunction(pathSegments, name, callerFile, seen = new Set()) {
  const key = `${callerFile}::${pathSegments.join("::")}::${name}`;
  if (seen.has(key)) return null;
  seen.add(key);
  const [first, ...rest] = pathSegments;
  if (first && !["crate", "super", "self"].includes(first)) {
    const imported = fileImports.get(callerFile)?.get(first);
    if (imported)
      return moduleFunction([...imported.path, imported.name, ...rest], name, callerFile, seen);
  }
  const path = modulePathFor(pathSegments, modulePaths.get(callerFile));
  const target = [...modulePaths].find(([, modulePath]) => modulePath === path)?.[0];
  if (!target) return null;
  const local = fileFunctions.get(target)?.get(name);
  if (local !== undefined) return local;
  const imported = fileImports.get(target)?.get(name);
  return imported ? moduleFunction(imported.path, imported.name, target, seen) : null;
}

function resolveAmbiguous(name, qualifier, callerFile) {
  if (qualifier.length === 0 || (qualifier.length === 1 && qualifier[0] === "self")) {
    const local = fileFunctions.get(callerFile)?.get(name);
    if (local !== undefined) return local;
    if (qualifier.length > 0) return null;
    const imported = fileImports.get(callerFile)?.get(name);
    return imported ? moduleFunction(imported.path, imported.name, callerFile) : null;
  }
  return moduleFunction(qualifier, name, callerFile);
}

// Qualified calls always carry namespace identity, even if the helper happens
// to have a globally unique name today. Preserve the older conservative free
// function fallback only for otherwise unresolved unqualified names.
function resolveCall(call, callerFile) {
  if (!allFunctions.has(call.name)) return null;
  if (call.qualifier.length > 0 || ambiguous.has(call.name)) {
    return resolveAmbiguous(call.name, call.qualifier, callerFile);
  }
  return resolveAmbiguous(call.name, call.qualifier, callerFile) ?? allFunctions.get(call.name);
}

const keyOf = (entry) => `${entry.file}::${entry.name}`;

function bodyWritesReceipt(body) {
  if (RECEIPT_RUST.test(body)) return true;
  for (const name of sqlReceiptFunctions) {
    // SQL receipt functions are invoked as string literals inside sqlx queries.
    if (new RegExp(`\\b${name}\\b`).test(body)) return true;
  }
  return false;
}

function walk(entry, depth, seen, trail) {
  if (depth > MAX_DEPTH) return null;
  if (!entry || seen.has(keyOf(entry))) return null;
  seen.add(keyOf(entry));
  const here = [...trail, entry.name];
  if (bodyWritesReceipt(entry.body)) return here;
  for (const call of directCalls(entry.body)) {
    // An ambiguous name is followed only when rustc's own resolution rules
    // pick one definition; otherwise the walk cannot tell which one runs, and
    // crediting the wrong one is the harmful direction.
    const callee = resolveCall(call, entry.file);
    if (!callee || keyOf(callee) === keyOf(entry)) continue;
    const args = balancedSlice(entry.body, call.argsStart);
    if (!TX_ARG.test(args) && !reaches(callee, OWNS_TX, depth + 1)) continue;
    const found = walk(callee, depth + 1, seen, here);
    if (found) return found;
  }
  return null;
}

function reaches(entry, pattern, depth = 0, seen = new Set()) {
  if (!entry || depth > MAX_DEPTH || seen.has(keyOf(entry))) return false;
  seen.add(keyOf(entry));
  if (pattern.test(entry.body)) return true;
  for (const call of directCalls(entry.body)) {
    const callee = resolveCall(call, entry.file);
    if (!callee || keyOf(callee) === keyOf(entry)) continue;
    if (reaches(callee, pattern, depth + 1, seen)) return true;
  }
  return false;
}

// --- route discovery, delegated to the auth inventory ----------------------

const inventory = JSON.parse(
  execFileSync("node", [join(root, "scripts/company-os-mutation-auth-inventory.mjs"), "--all"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  }),
);

const classified = new Set(
  (inventory.classified_exceptions ?? []).map((row) => `${row.method} ${row.path}`),
);

const analysed = [];
const unresolvedHandlers = [];
for (const row of inventory.routes ?? []) {
  const key = `${row.method} ${row.path}`;
  // Classified exceptions are non-mutating or specially authorized by the
  // inventory's own evidence; they owe no DML receipt.
  if (classified.has(key)) continue;
  if (!row.handler || !allFunctions.has(row.handler)) continue;
  // A handler name shared by several modules is the definition in the file
  // that registered the route, never simply the first one scanned.
  const handler = ambiguous.has(row.handler)
    ? fileFunctions.get(join(root, row.handler_file ?? row.file))?.get(row.handler)
    : allFunctions.get(row.handler);
  if (!handler) {
    unresolvedHandlers.push(`${key} -> ${row.handler_file ?? row.file}::${row.handler}`);
    continue;
  }
  const handlerOwned = reaches(handler, ADMISSION);
  if (!handlerOwned) continue;
  const trail = walk(handler, 0, new Set(), []);
  analysed.push({
    method: row.method,
    path: row.path,
    handler: row.handler,
    handler_file: row.handler_file ?? row.file,
    carries_receipt: Boolean(trail),
    receipt_via: trail ? trail.join(" -> ") : null,
  });
}

const withReceipt = analysed.filter((r) => r.carries_receipt);
const without = analysed.filter((r) => !r.carries_receipt);

const byFile = {};
for (const row of without) {
  (byFile[row.handler_file] ??= []).push(`${row.method} ${row.path}`);
}

// Ratchet: the statically visible gap may only shrink. Pin all three counts so
// a parser defect cannot remove routes and credited writers in equal numbers
// while leaving the missing count deceptively green. This deliberately does
// not claim actor provenance or exhaustive path coverage.
const baselinePath = join(root, "config/company-os-mutation-receipt-baseline.json");
const baseline = existsSync(baselinePath) ? JSON.parse(readFileSync(baselinePath, "utf8")) : {};
const ratchetErrors = [];
if (unresolvedHandlers.length > 0) {
  ratchetErrors.push(
    `${unresolvedHandlers.length} route handlers share a name with another module and could ` +
      `not be resolved in their registering file, so their receipts cannot be measured: ` +
      unresolvedHandlers.join(", "),
  );
}
if (
  typeof baseline.handler_owned_routes_baseline === "number" &&
  analysed.length !== baseline.handler_owned_routes_baseline
) {
  ratchetErrors.push(
    `receipt route universe changed from ${baseline.handler_owned_routes_baseline} to ` +
      `${analysed.length}; review the added/removed routes and update all receipt baselines`,
  );
}
if (
  typeof baseline.receipt_writer_baseline === "number" &&
  withReceipt.length !== baseline.receipt_writer_baseline
) {
  ratchetErrors.push(
    `receipt-writer coverage changed from ${baseline.receipt_writer_baseline} to ` +
      `${withReceipt.length}; review the changed call chains and update all receipt baselines`,
  );
}
if (typeof baseline.missing_receipt_baseline === "number") {
  if (without.length > baseline.missing_receipt_baseline) {
    ratchetErrors.push(
      `receipt coverage regressed: ${without.length} handler-owned routes now have no ` +
        `visible receipt-writer path, above the recorded baseline of ` +
        `${baseline.missing_receipt_baseline}. New: ` +
        without
          .slice(0, 5)
          .map((row) => `${row.method} ${row.path}`)
          .join(", "),
    );
  } else if (without.length < baseline.missing_receipt_baseline) {
    ratchetErrors.push(
      `receipt coverage improved to ${without.length} routes but the baseline still says ` +
        `${baseline.missing_receipt_baseline}; review the changed call chains and update all ` +
        "receipt baselines so the ratchet holds the new floor",
    );
  }
}

const output = {
  schema: "hsm.company-os-mutation-receipt-coverage.v1",
  summary: {
    handler_owned_routes: analysed.length,
    carries_receipt: withReceipt.length,
    missing_receipt: without.length,
    handler_owned_routes_baseline: baseline.handler_owned_routes_baseline ?? null,
    receipt_writer_baseline: baseline.receipt_writer_baseline ?? null,
    missing_receipt_baseline: baseline.missing_receipt_baseline ?? null,
    ratchet_errors: ratchetErrors.length,
    coverage_pct: analysed.length
      ? Number(((withReceipt.length / analysed.length) * 100).toFixed(1))
      : 0,
    sql_receipt_functions: sqlReceiptFunctions.size,
  },
  ratchet_errors: ratchetErrors,
  unresolved_handlers: unresolvedHandlers,
  missing_by_file: Object.fromEntries(
    Object.entries(byFile).sort((a, b) => b[1].length - a[1].length),
  ),
  routes: process.argv.includes("--summary") ? undefined : analysed,
};

process.stdout.write(`${JSON.stringify(output, null, 2)}\n`);
if (process.argv.includes("--check") && ratchetErrors.length > 0) process.exitCode = 1;
