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

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { join, relative, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const sourceRoot = join(root, 'src/company_os')
const migrationsRoot = join(root, 'migrations')
const MAX_DEPTH = 5

// --- shared parsing helpers (mirrored from the auth inventory; that file is
// under active edit, so this script stays self-contained rather than importing)

function balancedSlice(source, start, open = '(', close = ')') {
  let depth = 0
  let string = false
  let escaped = false
  for (let i = start; i < source.length; i += 1) {
    const char = source[i]
    if (string) {
      if (escaped) escaped = false
      else if (char === '\\') escaped = true
      else if (char === '"') string = false
      continue
    }
    if (char === '"') {
      string = true
      continue
    }
    if (char === open) depth += 1
    else if (char === close) {
      depth -= 1
      if (depth === 0) return source.slice(start, i + 1)
    }
  }
  return ''
}

function productionSource(source) {
  const testModule =
    /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z0-9_]+\s*\{/g
  const ranges = []
  for (const match of source.matchAll(testModule)) {
    const bodyStart = source.indexOf('{', match.index)
    const body = balancedSlice(source, bodyStart, '{', '}')
    if (body) ranges.push([match.index, bodyStart + body.length])
  }
  if (ranges.length === 0) return source
  let cursor = 0
  let output = ''
  for (const [start, end] of ranges) {
    output += source.slice(cursor, start)
    output += '\n'.repeat((source.slice(start, end).match(/\n/g) ?? []).length)
    cursor = end
  }
  return output + source.slice(cursor)
}

function rustFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return rustFiles(path)
    return entry.isFile() && entry.name.endsWith('.rs') ? [path] : []
  })
}

function functions(source) {
  const out = new Map()
  const pattern =
    /(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*(?:<[^(]*>)?\s*\(/g
  for (const match of source.matchAll(pattern)) {
    // Match ends on the parameter list's own '(' — searching from match.index
    // would find the '(' in a `pub(crate)` qualifier instead.
    const params = balancedSlice(source, match.index + match[0].length - 1)
    const bodyStart = source.indexOf('{', match.index + match[0].length)
    if (bodyStart < 0) continue
    const body = balancedSlice(source, bodyStart, '{', '}')
    if (!body) continue
    // Overloads across files are keyed by name; first definition wins, and
    // ambiguous names are recorded so the walk can refuse to follow them.
    if (out.has(match[1])) out.get(match[1]).ambiguous = true
    else out.set(match[1], { params, body, ambiguous: false })
  }
  return out
}

// --- receipt-writing SQL functions -----------------------------------------
// Receipts written from SQL are invisible to a Rust-only scan, and their
// INSERTs are schema-qualified (INSERT INTO public.governance_events), so a
// naive `governance_events` grep over .rs files misses them entirely.

function sqlFunctionBodies() {
  const bodies = new Map()
  if (!existsSync(migrationsRoot)) return bodies
  const files = readdirSync(migrationsRoot).filter((name) => name.endsWith('.sql'))
  const createFn =
    /CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+(?:public\.)?([A-Za-z0-9_]+)\s*\(/gis
  for (const name of files) {
    const source = readFileSync(join(migrationsRoot, name), 'utf8')
    const marks = [...source.matchAll(createFn)]
    for (let i = 0; i < marks.length; i += 1) {
      const start = marks[i].index
      const end = i + 1 < marks.length ? marks[i + 1].index : source.length
      const body = source.slice(start, end)
      bodies.set(marks[i][1], body)
    }
  }
  return bodies
}

function receiptWritingSqlFunctions() {
  const bodies = sqlFunctionBodies()
  const names = new Set(
    [...bodies].filter(([, body]) =>
      /INSERT\s+INTO\s+(?:public\.)?governance_events/i.test(body),
    ).map(([name]) => name),
  )

  // A SECURITY DEFINER wrapper may delegate the mutation and its receipt to
  // another SQL function (the Gate-with-spend adapter is one example). Follow
  // that small SQL call graph so a Rust handler invoking the wrapper is not
  // reported as receipt-less merely because the INSERT lives one SQL function
  // deeper. This remains conservative: only functions defined in the
  // migrations are followed, and no Rust or arbitrary text is inferred.
  let changed = true
  while (changed) {
    changed = false
    for (const [name, body] of bodies) {
      if (names.has(name)) continue
      for (const receiptName of names) {
        if (new RegExp(`\\b${receiptName.replace(/[.*+?^${}()|[\\]\\]/g, '\\$&')}\\s*\\(`, 'i').test(body)) {
          names.add(name)
          changed = true
          break
        }
      }
    }
  }
  return names
}

// --- Rust call-chain walk ---------------------------------------------------

const RECEIPT_RUST =
  /record_governed_receipt(?:_returning_id)?_tx\s*\(|system_receipts::insert_tx\s*\(|INSERT\s+INTO\s+governance_events/i
const ADMISSION = /revalidate_mutation_admission_tx\s*\(/
// A call is followed only when it plausibly stays inside the request's
// transaction: it must be handed a transaction/executor argument.
const TX_ARG =
  /&mut\s*\*{1,2}\s*tx\b|&mut\s+tx\b|&mut\s+savepoint\b|\btx\s*,|\bsavepoint\s*,|\bexecutor\b/
// ...or the callee opens the request's transaction itself. A thin handler that
// delegates its whole body through helpers (including nested admission
// wrappers) passes no tx, but the downstream helper still owns the transaction
// the DML and receipt share. Follow only resolved free-function calls, with
// the same ambiguity and depth limits as the receipt walk.
const OWNS_TX = /(?:\.begin|begin_tenant_transaction)\s*\(/

// Match free-function and module-qualified calls, but never Rust method calls.
// Without the preceding-dot check, `tx.rollback()` can resolve to an unrelated
// free handler named `rollback` and inherit that handler's receipt evidence.
// That is a harmful false positive: the route is credited for a receipt it
// never reaches.
const CALL = /\b([a-z_][A-Za-z0-9_]*)\s*\(/g

function directCalls(body) {
  const calls = []
  for (const match of body.matchAll(CALL)) {
    let prefix = match.index - 1
    while (prefix >= 0 && /\s/.test(body[prefix])) prefix -= 1
    if (prefix >= 0 && body[prefix] === '.') continue
    calls.push({
      name: match[1],
      qualified: body.slice(Math.max(0, prefix - 1), prefix + 1) === '::',
      argsStart: match.index + match[0].length - 1,
    })
  }
  return calls
}

if (process.argv.includes('--self-test')) {
  const calls = directCalls(`
    tx.rollback().await?;
    tx . rollback().await?;
    rollback(pool).await?;
    super::record_governed_receipt_tx(&mut *tx).await?;
    pool.begin().await?;
  `).map((call) => call.name)
  const expected = ['rollback', 'record_governed_receipt_tx']
  const ok = JSON.stringify(calls) === JSON.stringify(expected)
  process.stdout.write(`${JSON.stringify({ ok, calls, expected })}\n`)
  process.exit(ok ? 0 : 1)
}

const sqlReceiptFunctions = receiptWritingSqlFunctions()

const allFunctions = new Map()
const functionsByFile = new Map()
const sourceByFile = new Map()
const importedFunctionsByFile = new Map()
const ambiguous = new Set()
for (const file of rustFiles(sourceRoot)) {
  const source = productionSource(readFileSync(file, 'utf8'))
  sourceByFile.set(file, source)
  const local = functions(source)
  functionsByFile.set(file, local)
  for (const [name, entry] of local) {
    if (allFunctions.has(name)) ambiguous.add(name)
    else allFunctions.set(name, { ...entry, file })
  }
}

// Only source-declared sibling imports are eligible for cross-file resolution.
// This covers shared receipt helpers without guessing from a global name match.
for (const [file, source] of sourceByFile) {
  const imports = new Map()
  for (const match of source.matchAll(/use\s+super::([a-z_][A-Za-z0-9_]*)::\{([^}]+)\};/g)) {
    const sibling = join(sourceRoot, `${match[1]}.rs`)
    for (const item of match[2].split(',')) {
      const name = item.trim()
      if (/^[a-z_][A-Za-z0-9_]*$/.test(name) && functionsByFile.get(sibling)?.has(name)) {
        if (imports.has(name)) imports.set(name, null)
        else imports.set(name, sibling)
      }
    }
  }
  importedFunctionsByFile.set(file, imports)
}

// Resolve a handler from its inventoried file. Within a function, an
// unqualified call can use a unique definition in the same file; globally
// ambiguous names such as `receipt` must never resolve to another module's
// writer. Qualified calls use the global table only when unambiguous.
function resolveFunction(name, file, qualified = false) {
  if (!qualified && file) {
    const local = functionsByFile.get(file)?.get(name)
    if (local) return local.ambiguous ? null : { ...local, file, name }
  }
  if (!qualified && file) {
    const importedFile = importedFunctionsByFile.get(file)?.get(name)
    if (importedFile) {
      const imported = functionsByFile.get(importedFile)?.get(name)
      if (imported && !imported.ambiguous) return { ...imported, file: importedFile, name }
    }
  }
  if (ambiguous.has(name)) return null
  const entry = allFunctions.get(name)
  return entry ? { ...entry, name } : null
}

function bodyWritesReceipt(body) {
  if (RECEIPT_RUST.test(body)) return true
  for (const name of sqlReceiptFunctions) {
    // SQL receipt functions are invoked as string literals inside sqlx queries.
    if (new RegExp(`\\b${name}\\b`).test(body)) return true
  }
  return false
}

// These handlers delegate to StateFirstRuntime methods, whose HTTP-only
// variants open the transaction, revalidate admission, write the state and
// receipt, and commit. Follow only this named owner and call chain: following
// arbitrary method calls would credit unrelated objects with a receipt.
function stateFirstRuntimeAdmission(entry) {
  const httpFile = join(sourceRoot, 'state_first_runtime/http.rs')
  const runtimeFile = join(sourceRoot, 'state_first_runtime/mod.rs')
  if (entry.file !== httpFile || !['prepare_turn', 'settle_turn'].includes(entry.name)) return null
  const authorized = `${entry.name}_authorized`
  const inner = `${entry.name}_inner`
  const runtime = functionsByFile.get(runtimeFile)
  const wrapperBody = runtime?.get(authorized)?.body ?? ''
  const innerBody = runtime?.get(inner)?.body ?? ''
  if (!entry.body.includes(`.${authorized}(`)
    || !wrapperBody.includes(`.${inner}(`)
    || !/revalidate_runtime_authority_tx\s*\(\s*&mut transaction/.test(innerBody)) return null
  return [entry.name, authorized, inner]
}

function stateFirstRuntimeReceipt(entry) {
  const admissionTrail = stateFirstRuntimeAdmission(entry)
  if (!admissionTrail) return null
  const runtimeFile = join(sourceRoot, 'state_first_runtime/mod.rs')
  const runtime = functionsByFile.get(runtimeFile)
  const innerBody = runtime?.get(`${entry.name}_inner`)?.body ?? ''
  const writerBody = runtime?.get('record_runtime_receipt_tx')?.body ?? ''
  if (!/record_runtime_receipt_tx\s*\(\s*&mut transaction/.test(innerBody)
    || !/transaction\.commit\s*\(\s*\)/.test(innerBody)
    || !bodyWritesReceipt(writerBody)) return null
  return [...admissionTrail, 'record_runtime_receipt_tx']
}

function walk(entry, depth, seen, trail) {
  if (!entry || depth > MAX_DEPTH) return null
  const identity = `${entry.file}:${entry.name}`
  if (seen.has(identity)) return null
  seen.add(identity)
  const here = [...trail, entry.name]
  if (bodyWritesReceipt(entry.body)) return here
  const runtimeTrail = stateFirstRuntimeReceipt(entry)
  if (runtimeTrail) return [...trail, ...runtimeTrail]
  for (const call of directCalls(entry.body)) {
    const callee = resolveFunction(call.name, entry.file, call.qualified)
    if (!callee) continue
    const args = balancedSlice(entry.body, call.argsStart)
    if (!TX_ARG.test(args) && !reaches(callee, OWNS_TX, depth + 1)) continue
    const found = walk(callee, depth + 1, seen, here)
    if (found) return found
  }
  return null
}

function reaches(entry, pattern, depth = 0, seen = new Set()) {
  if (!entry || depth > MAX_DEPTH) return false
  const identity = `${entry.file}:${entry.name}`
  if (seen.has(identity)) return false
  seen.add(identity)
  if (pattern.test(entry.body)) return true
  for (const call of directCalls(entry.body)) {
    const callee = resolveFunction(call.name, entry.file, call.qualified)
    if (callee && reaches(callee, pattern, depth + 1, seen)) return true
  }
  return false
}

// --- route discovery, delegated to the auth inventory ----------------------

const inventory = JSON.parse(
  execFileSync(
    'node',
    [join(root, 'scripts/company-os-mutation-auth-inventory.mjs'), '--all'],
    { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 },
  ),
)

const classified = new Set(
  (inventory.classified_exceptions ?? []).map((row) => `${row.method} ${row.path}`),
)

const analysed = []
for (const row of inventory.routes ?? []) {
  const key = `${row.method} ${row.path}`
  // Classified exceptions are non-mutating or specially authorized by the
  // inventory's own evidence; they owe no DML receipt.
  if (classified.has(key)) continue
  const handlerFile = join(root, row.handler_file ?? row.file)
  const handler = resolveFunction(row.handler, handlerFile)
  if (!handler) continue
  const handlerOwned = reaches(handler, ADMISSION) || Boolean(stateFirstRuntimeAdmission(handler))
  if (!handlerOwned) continue
  const trail = walk(handler, 0, new Set(), [])
  analysed.push({
    method: row.method,
    path: row.path,
    handler: row.handler,
    handler_file: row.handler_file ?? row.file,
    carries_receipt: Boolean(trail),
    receipt_via: trail ? trail.join(' -> ') : null,
  })
}

const withReceipt = analysed.filter((r) => r.carries_receipt)
const without = analysed.filter((r) => !r.carries_receipt)

const byFile = {}
for (const row of without) {
  ;(byFile[row.handler_file] ??= []).push(`${row.method} ${row.path}`)
}

// Ratchet: the statically visible gap may only shrink. Pin all three counts so
// a parser defect cannot remove routes and credited writers in equal numbers
// while leaving the missing count deceptively green. This deliberately does
// not claim actor provenance or exhaustive path coverage.
const baselinePath = join(root, 'config/company-os-mutation-receipt-baseline.json')
const baseline = existsSync(baselinePath)
  ? JSON.parse(readFileSync(baselinePath, 'utf8'))
  : {}
const ratchetErrors = []
if (
  typeof baseline.handler_owned_routes_baseline === 'number'
  && analysed.length !== baseline.handler_owned_routes_baseline
) {
  ratchetErrors.push(
    `receipt route universe changed from ${baseline.handler_owned_routes_baseline} to `
      + `${analysed.length}; review the added/removed routes and update all receipt baselines`,
  )
}
if (
  typeof baseline.receipt_writer_baseline === 'number'
  && withReceipt.length !== baseline.receipt_writer_baseline
) {
  ratchetErrors.push(
    `receipt-writer coverage changed from ${baseline.receipt_writer_baseline} to `
      + `${withReceipt.length}; review the changed call chains and update all receipt baselines`,
  )
}
if (typeof baseline.missing_receipt_baseline === 'number') {
  if (without.length > baseline.missing_receipt_baseline) {
    ratchetErrors.push(
      `receipt coverage regressed: ${without.length} handler-owned routes now have no `
        + `visible receipt-writer path, above the recorded baseline of `
        + `${baseline.missing_receipt_baseline}. New: `
        + without
          .slice(0, 5)
          .map((row) => `${row.method} ${row.path}`)
          .join(', '),
    )
  } else if (without.length < baseline.missing_receipt_baseline) {
    ratchetErrors.push(
      `receipt coverage improved to ${without.length} routes but the baseline still says `
        + `${baseline.missing_receipt_baseline}; review the changed call chains and update all `
        + 'receipt baselines so the ratchet holds the new floor',
    )
  }
}

const output = {
  schema: 'hsm.company-os-mutation-receipt-coverage.v1',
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
  missing_by_file: Object.fromEntries(
    Object.entries(byFile).sort((a, b) => b[1].length - a[1].length),
  ),
  routes: process.argv.includes('--summary') ? undefined : analysed,
}

process.stdout.write(`${JSON.stringify(output, null, 2)}\n`)
if (process.argv.includes('--check') && ratchetErrors.length > 0) process.exitCode = 1
