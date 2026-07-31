#!/usr/bin/env node
// Bead hsm-hmd — LIVE runtime-grant assertion.
//
// Migration 20260728010000 grants runtime access with a one-time DO loop over
// the tables that existed at that moment, and pg_default_acl gives
// hsm_company_runtime nothing. So every table created afterwards silently has
// no runtime grant unless its own migration adds one. That defect is invisible
// to the Rust test suite by construction: sqlx::test runs as a rolcreatedb
// superuser that OWNS the tables it creates, so a missing grant never surfaces
// there. It only appears in the role-separated runtime, after shipping.
//
// This check therefore asserts against information_schema.role_table_grants in
// a LIVE database rather than scanning migration text, and fails closed.
//
// Contract, per table in `public`:
//   * runtime holds privileges            -> ok (and must cover `requires`)
//   * runtime holds none, classified      -> ok, reason is on record
//   * runtime holds none, NOT classified  -> FAIL (the hsm-hmd defect)
//   * classified must_never_grant, held   -> FAIL (privilege escalation)
//
// Usage:
//   node scripts/company-os-runtime-grants-check.mjs
//   DATABASE_URL=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os node scripts/...
//
// Exit 0 pass, 1 violations found, 2 could not run (missing psql/db/config).

import { existsSync, readFileSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const CONFIG = join(REPO, 'config', 'company-os-runtime-grant-classifications.json')
const ROLE = 'hsm_company_runtime'

const DB =
  process.env.DATABASE_URL ||
  process.env.HSM_COMPANY_OS_DATABASE_URL ||
  'postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os'

// psql is not always on PATH (Homebrew keg-only on macOS); probe known spots.
function findPsql() {
  const candidates = [
    'psql',
    '/opt/homebrew/opt/postgresql@16/bin/psql',
    '/usr/local/opt/postgresql@16/bin/psql',
    '/usr/bin/psql',
  ]
  for (const c of candidates) {
    try {
      execFileSync(c, ['--version'], { stdio: 'ignore' })
      return c
    } catch {
      /* try next */
    }
  }
  return null
}

function die(code, msg) {
  console.error(msg)
  process.exit(code)
}

const psql = findPsql()
if (!psql) die(2, 'FAIL(setup): psql not found on PATH or in the usual Homebrew/system locations.')
if (!existsSync(CONFIG)) die(2, `FAIL(setup): missing classification file ${CONFIG}`)

let config
try {
  config = JSON.parse(readFileSync(CONFIG, 'utf8'))
} catch (e) {
  die(2, `FAIL(setup): ${CONFIG} is not valid JSON — ${e.message}`)
}
const classified = config.tables || {}

// One round trip: every public base table with the runtime privileges it holds.
const SQL = `
select t.table_name || '|' || coalesce(
         string_agg(distinct g.privilege_type, ',' order by g.privilege_type), '')
  from information_schema.tables t
  left join information_schema.role_table_grants g
    on g.table_schema = 'public'
   and g.table_name  = t.table_name
   and g.grantee     = '${ROLE}'
 where t.table_schema = 'public' and t.table_type = 'BASE TABLE'
 group by t.table_name
 order by t.table_name;`

let raw
try {
  raw = execFileSync(psql, [DB, '-At', '-v', 'ON_ERROR_STOP=1', '-c', SQL], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  })
} catch (e) {
  die(2, `FAIL(setup): could not query the database.\n${e.stderr || e.message}`)
}

const live = new Map()
for (const line of raw.split('\n').map((l) => l.trim()).filter(Boolean)) {
  const idx = line.indexOf('|')
  if (idx === -1) continue
  const name = line.slice(0, idx)
  const privs = line.slice(idx + 1)
  live.set(name, privs ? privs.split(',').filter(Boolean) : [])
}

if (live.size === 0) die(2, 'FAIL(setup): no public tables returned — is this the Company OS database?')

const unclassified = []
const undeclaredButGranted = []
const missingPrivs = []
const escalated = []
const staleEntries = []

for (const [table, privs] of live) {
  const entry = classified[table]

  if (entry?.must_never_grant) {
    if (privs.length > 0) {
      escalated.push(`${table} holds ${privs.join(',')} — ${entry.reason.split('.')[0]}.`)
    }
    continue
  }

  if (privs.length === 0) {
    if (!entry) {
      unclassified.push(table)
    } else if (entry.consumer !== 'none' && !entry.granted_by) {
      missingPrivs.push(`${table} is declared consumer=${entry.consumer} but holds no privileges.`)
    } else if (entry.consumer !== 'none') {
      missingPrivs.push(
        `${table} expects ${(entry.requires || []).join(',')} (granted_by ${entry.granted_by}) but holds none — migration not applied?`
      )
    }
    continue
  }

  // Runtime holds something. If we declared what it needs, that must be
  // covered — but if we declared NOTHING, `need` is empty and this check
  // passes unconditionally. That is a real, narrow weakness: a PARTIAL
  // revocation (dropping UPDATE while leaving SELECT) is invisible for an
  // undeclared table, because the only other net is the zero-privilege case
  // above. Counted so the exposure is a number rather than an implication.
  if (!entry) undeclaredButGranted.push(table)
  const need = entry?.requires || []
  const held = new Set(privs)
  const absent = need.filter((p) => !held.has(p))
  if (absent.length) {
    missingPrivs.push(`${table} is missing ${absent.join(',')} (holds ${privs.join(',')}).`)
  }
}

// A classification for a table that no longer exists is a maintenance hazard.
for (const table of Object.keys(classified)) {
  if (!live.has(table)) staleEntries.push(table)
}

const problems = []
if (unclassified.length) {
  problems.push(
    `${unclassified.length} table(s) have NO ${ROLE} grant and NO classification entry.\n` +
      `  This is the hsm-hmd defect: the table will fail closed with SQLSTATE 42501 in the\n` +
      `  role-separated runtime while every test passes. Either add the grant in the table's\n` +
      `  own migration, or record why it needs none in config/company-os-runtime-grant-classifications.json.\n` +
      unclassified.map((t) => `    - ${t}`).join('\n')
  )
}
if (missingPrivs.length) {
  problems.push(
    `${missingPrivs.length} table(s) do not hold the privileges they declare:\n` +
      missingPrivs.map((m) => `    - ${m}`).join('\n')
  )
}
if (escalated.length) {
  problems.push(
    `${escalated.length} table(s) marked must_never_grant hold runtime privileges:\n` +
      escalated.map((m) => `    - ${m}`).join('\n')
  )
}
if (staleEntries.length) {
  problems.push(
    `${staleEntries.length} classification entr(ies) name a table that no longer exists:\n` +
      staleEntries.map((t) => `    - ${t}`).join('\n')
  )
}

const declaredConsumers = Object.values(classified).filter((e) => e.consumer !== 'none').length
const declaredNone = Object.values(classified).filter((e) => e.consumer === 'none').length

if (problems.length) {
  console.error(`FAIL: runtime grant check found ${problems.length} problem class(es).\n`)
  for (const p of problems) console.error(`  ${p}\n`)
  console.error(
    `Scanned ${live.size} public tables against ${Object.keys(classified).length} classifications.` +
      ` ${undeclaredButGranted.length} granted table(s) have no entry, so their verbs are unverified.`
  )
  process.exit(1)
}

console.log(
  `PASS: ${live.size} public tables checked against live ${ROLE} grants. ` +
    `${declaredConsumers} declared runtime consumers hold their required privileges; ` +
    `${declaredNone} are recorded as needing none.`
)
// Not a failure: these tables hold grants, so the runtime works today. But
// nothing declares which verbs they need, so only a TOTAL loss of privileges
// would be caught — a partial revocation would not. Reported so the number can
// be driven down deliberately rather than discovered by an outage.
console.log(
  `      ${undeclaredButGranted.length} table(s) hold ${ROLE} grants without a classification ` +
    `entry, so their required verbs are unverified (partial revocation would pass).`
)
