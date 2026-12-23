#!/usr/bin/env node
//! Refuse a migration that changes the columns of a whole-row ledger table
//! without rebasing its ledger in the same file.
//!
//! Several projection tables are guarded by an append-only ledger of complete
//! row images: a BEFORE UPDATE/DELETE trigger passes `to_jsonb(OLD)` to a
//! `*_append_transition` function, which refuses the write when that image
//! differs from the last event's snapshot ("projection drift"). Adding,
//! dropping, renaming or retyping a column changes every row's image at once,
//! so the next UPDATE or DELETE on any pre-existing row fails. Empty test
//! databases never exercise the path. It happened three times before this
//! guard existed: companies (20260823030000, rebased by 20260904080000), runs
//! (20260901020000 -> 20260905020000) and memory entries (20260927010000 ->
//! 20261013120000, latent for 16 days on 707 live rows).
//!
//! The ledgered tables and their event tables are derived from the migrations
//! themselves, so a new ledger is covered as soon as its migration lands. The
//! fix this guard asks for is the one those rebases used: in the same
//! migration, INSERT rebase events into the ledger's event table, followed by
//! a fail-closed drift check. A column change that provably cannot drift (the
//! ledger's normalize function drops it, say) states that in the file with a
//! comment `-- ledger-rebase: not needed: <reason>`, which review can see.
//!
//! USAGE
//!   node scripts/ledger-column-guard.mjs migrations/<file>.sql ...   # pre-commit passes staged files
//!   node scripts/ledger-column-guard.mjs --list                     # print the derived ledgers
//!   --dir <path> reads the ledger definitions from another migrations directory
//!
//! Exit 0 clean, 1 a violation, 2 usage error.

import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { basename, dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const OVERRIDE = /--[ \t]*ledger-rebase:[ \t]*not needed:[ \t]*\S/i

function usage(message) {
  console.error(`ledger-column-guard: ${message}`)
  process.exit(2)
}

// Comments out, dollar-quoted bodies kept: function bodies and DO blocks are
// where the ledger definitions and the rebase INSERTs live.
function stripComments(sql) {
  return sql.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/--[^\n]*/g, ' ')
}

function bareName(name) {
  return name.replace(/"/g, '').replace(/^public\./i, '').toLowerCase()
}

function migrationFiles(dir) {
  return readdirSync(dir)
    .filter((name) => /^\d+__.*\.sql$/.test(name))
    .sort()
    .map((name) => join(dir, name))
}

// Latest definition of every function, by bare name.
function functionBodies(sqlFiles) {
  const bodies = new Map()
  const header = /CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+([\w."]+)\s*\(/gi
  for (const sql of sqlFiles) {
    for (const match of sql.matchAll(header)) {
      const rest = sql.slice(match.index + match[0].length)
      const quote = rest.match(/\bAS\s+(\$[\w]*\$)/i)
      if (!quote) continue
      const start = quote.index + quote[0].length
      const end = rest.indexOf(quote[1], start)
      if (end > start) bodies.set(bareName(match[1]), rest.slice(start, end))
    }
  }
  return bodies
}

// A normalizer that rebuilds the snapshot from named keys (jsonb_build_object)
// ignores new columns; one that copies the input and edits it does not.
function keepsOnlyNamedKeys(body) {
  return /jsonb_build_object\s*\(/i.test(body) && !/:=\s*p_\w+\s*;/i.test(body)
}

// table -> { events, appendFn, since } for every table whose UPDATE or DELETE
// trigger hands a whole-row image, to_jsonb(OLD) not narrowed to named keys,
// to an *_append_transition function. `events` is empty when the function
// picks its event table at run time (format('INSERT INTO public.%I ...')).
// `since` is the migration that created the first such trigger: a column
// change before it is captured by the ledger's baseline and cannot drift.
// `migrations` is [{ name, sql }] in version order.
export function deriveLedgers(migrations) {
  const bodies = functionBodies(migrations.map(({ sql }) => sql))
  const ledgers = new Map()
  const trigger =
    /CREATE\s+(?:CONSTRAINT\s+)?TRIGGER\s+[\w"]+\s+(?:BEFORE|AFTER|INSTEAD\s+OF)\s+([\w\s,]+?)\s+ON\s+([\w."]+)[\s\S]*?EXECUTE\s+(?:FUNCTION|PROCEDURE)\s+([\w."]+)\s*\(/gi
  for (const { name, sql } of migrations) {
    for (const [, events, table, fn] of sql.matchAll(trigger)) {
      if (ledgers.has(bareName(table))) continue
      if (!/\b(UPDATE|DELETE)\b/i.test(events)) continue
      const body = bodies.get(bareName(fn)) ?? ''
      const call = body.match(/([\w.]+_append_transition)\s*\(([^;]*?)\)\s*;/i)
      if (!call || !/to_jsonb\s*\(\s*OLD\s*\)/i.test(call[2])) continue
      // Narrowed at the call site (company_authority_snapshot_from_row('kind',
      // to_jsonb(OLD))) or inside the append function (a *_normalize it calls).
      const wrapper = call[2].match(/([\w.]+)\s*\((?:[^()]*?,)?\s*to_jsonb\s*\(\s*OLD\s*\)/i)
      if (wrapper && keepsOnlyNamedKeys(bodies.get(bareName(wrapper[1])) ?? '')) continue
      const appendFn = bareName(call[1])
      const appendBody = bodies.get(appendFn) ?? ''
      const normalizers = [...appendBody.matchAll(/([\w.]+_normalize)\s*\(/gi)].map(([, fn]) => bareName(fn))
      if (normalizers.some((fn) => keepsOnlyNamedKeys(bodies.get(fn) ?? ''))) continue
      const insert = appendBody.match(/INSERT\s+INTO\s+(?:public\.)?("?\w+"?)\s*\(/i)
      ledgers.set(bareName(table), { events: insert ? bareName(insert[1]) : '', appendFn, since: name })
    }
  }
  return ledgers
}

// Column changes in one migration, as [table, action] pairs.
export function columnChanges(sql) {
  const changes = []
  const statement = /ALTER\s+TABLE\s+(?:IF\s+EXISTS\s+)?(?:ONLY\s+)?([\w."]+)\s+([\s\S]*?);/gi
  const actions = [
    ['adds a column', /\bADD\s+(?:COLUMN\s+)?(?:IF\s+NOT\s+EXISTS\s+)?(?!CONSTRAINT\b|PRIMARY\b|UNIQUE\b|FOREIGN\b|CHECK\b|EXCLUDE\b)[\w"]+\s+\w/i],
    ['drops a column', /\bDROP\s+(?:COLUMN\s+)?(?:IF\s+EXISTS\s+)?(?!CONSTRAINT\b|DEFAULT\b|NOT\b|IDENTITY\b|EXPRESSION\b)[\w"]+/i],
    ['retypes a column', /\bALTER\s+(?:COLUMN\s+)?[\w"]+\s+(?:SET\s+DATA\s+)?TYPE\b/i],
    ['renames a column', /\bRENAME\s+(?:COLUMN\s+)?(?!TO\b|CONSTRAINT\b)[\w"]+\s+TO\b/i],
  ]
  for (const [, table, body] of stripComments(sql).matchAll(statement)) {
    for (const [action, pattern] of actions) {
      if (pattern.test(body)) changes.push([bareName(table), action])
    }
  }
  return changes
}

// `name` is the checked migration's file name; a ledger created by it or later
// does not apply to it.
export function violations(sql, ledgers, name = '~') {
  if (OVERRIDE.test(sql)) return []
  const code = stripComments(sql)
  const found = []
  const seen = new Set()
  for (const [table, action] of columnChanges(sql)) {
    const ledger = ledgers.get(table)
    if (!ledger || ledger.since >= name || seen.has(table)) continue
    const target = ledger.events || '\\w+_events'
    const rebased =
      new RegExp(`INSERT\\s+INTO\\s+(?:public\\.)?"?${target}"?\\s*\\(`, 'i').test(code) ||
      new RegExp(`\\b(?:public\\.)?${ledger.appendFn}\\s*\\(`, 'i').test(code)
    if (!rebased) {
      seen.add(table)
      found.push({ table, action, events: ledger.events || `the ${ledger.appendFn} event table` })
    }
  }
  return found
}

function main(argv) {
  let dir = join(root, 'migrations')
  let list = false
  const files = []
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--dir' && argv[index + 1]) dir = resolve(argv[++index])
    else if (arg === '--list') list = true
    else if (arg.startsWith('-')) usage(`unknown argument ${arg}`)
    else files.push(arg)
  }
  if (!existsSync(dir)) usage(`${dir} not found`)
  const ledgers = deriveLedgers(migrationFiles(dir).map((file) => ({ name: basename(file), sql: readFileSync(file, 'utf8') })))
  if (list) {
    for (const [table, { events, appendFn }] of [...ledgers].sort()) {
      console.log(`${table} -> ${events || `(chosen at run time by ${appendFn})`}`)
    }
    return 0
  }
  let failed = 0
  for (const file of files) {
    if (!/\.sql$/.test(file) || !existsSync(file)) continue
    for (const { table, action, events } of violations(readFileSync(file, 'utf8'), ledgers, basename(file))) {
      failed += 1
      console.error(
        `${relative(process.cwd(), file) || basename(file)}: ${action} on ${table}, whose ledger ${events} ` +
          'stores whole rows; INSERT rebase events into it in this migration (see 20260905020000), ' +
          'or add "-- ledger-rebase: not needed: <reason>".',
      )
    }
  }
  return failed ? 1 : 0
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(main(process.argv.slice(2)))
}
