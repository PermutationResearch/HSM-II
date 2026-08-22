#!/usr/bin/env node

/**
 * A tiny operator-owned anchor store for exported Company OS event-stream heads.
 *
 * PostgreSQL records the receipt after an operator has retained the exported
 * head somewhere else. This file-backed store is deliberately separate from
 * the database: it only appends newline-delimited entries, fsyncs each write,
 * and chains entries so a later verification can detect replacement,
 * reordering, duplication, or torn writes. A clean suffix truncation requires
 * an outside witness (for example WORM object versioning); the chain alone
 * cannot distinguish that from a store that never received the suffix.
 * Deployments may replace this module
 * with an object store or notarization service that implements the same
 * receipt/proof shape.
 */

import { createHash } from 'node:crypto'
import { mkdir, open, readFile, unlink } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const STORE_FILE = 'anchors.ndjson'
const LOCK_FILE = '.anchors.ndjson.lock'
const ENTRY_SCHEMA = 'company_os.external_anchor_store_entry.v1'
const PROOF_SCHEMA = 'company_os.external_anchor_store_proof.v1'
const RECEIPT_SCHEMA = 'company_os.external_event_stream_anchor.v1'
const HEAD_SCHEMA = 'company_os.event_stream_head.v1'
const ZERO_HASH = '0'.repeat(64)
const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i
const HASH_PATTERN = /^[0-9a-f]{64}$/
const MAX_NAMESPACE_LENGTH = 200
const MAX_REFERENCE_LENGTH = 1024
const MAX_LOCK_ATTEMPTS = 200

function invariant(condition, message) {
  if (!condition) throw new Error(message)
}

function stableStringify(value) {
  if (value === null) return 'null'
  if (typeof value === 'string' || typeof value === 'boolean') return JSON.stringify(value)
  if (typeof value === 'number') {
    invariant(Number.isFinite(value), 'anchor evidence contains a non-finite number')
    return JSON.stringify(value)
  }
  if (Array.isArray(value)) return `[${value.map(stableStringify).join(',')}]`
  if (typeof value === 'object') {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${stableStringify(value[key])}`)
      .join(',')}}`
  }
  throw new Error(`anchor evidence contains unsupported value type ${typeof value}`)
}

function sha256(value) {
  return createHash('sha256').update(value, 'utf8').digest('hex')
}

function isUuid(value) {
  return typeof value === 'string' && UUID_PATTERN.test(value)
}

function validateText(value, label, maxLength) {
  invariant(typeof value === 'string', `${label} must be a string`)
  const trimmed = value.trim()
  invariant(trimmed.length > 0, `${label} must not be empty`)
  invariant(trimmed.length <= maxLength, `${label} is too long`)
  invariant(!/[\r\n]/u.test(trimmed), `${label} must not contain a newline`)
  return trimmed
}

function validateHead(head) {
  invariant(head && typeof head === 'object' && !Array.isArray(head), 'event-stream head must be an object')
  invariant(head.schema === HEAD_SCHEMA, `event-stream head schema must be ${HEAD_SCHEMA}`)
  invariant(isUuid(head.company_id), 'event-stream head company_id must be a UUID')
  invariant(typeof head.aggregate_kind === 'string' && head.aggregate_kind.trim() !== '', 'event-stream head aggregate_kind is required')
  invariant(isUuid(head.aggregate_id), 'event-stream head aggregate_id must be a UUID')
  invariant(Number.isSafeInteger(head.aggregate_version) && head.aggregate_version > 0, 'event-stream head aggregate_version must be a positive integer')
  invariant(Number.isSafeInteger(head.event_count) && head.event_count > 0, 'event-stream head event_count must be a positive integer')
  invariant(isUuid(head.source_event_id), 'event-stream head source_event_id must be a UUID')
  invariant(typeof head.head_hash === 'string' && HASH_PATTERN.test(head.head_hash), 'event-stream head head_hash must be a lowercase SHA-256 hash')
  if (head.aggregate_kind === 'company') {
    invariant(head.aggregate_id === head.company_id, 'company event-stream aggregate_id must equal company_id')
  }
  return head
}

function normalizeInput({ storeDir, head, namespace, reference, requestId }) {
  invariant(typeof storeDir === 'string' && storeDir.trim() !== '', 'storeDir is required')
  validateHead(head)
  const normalizedNamespace = validateText(namespace, 'namespace', MAX_NAMESPACE_LENGTH)
  const normalizedReference = validateText(reference, 'reference', MAX_REFERENCE_LENGTH)
  invariant(isUuid(requestId), 'requestId must be a UUID')
  return {
    storeDir: resolve(storeDir),
    head,
    namespace: normalizedNamespace,
    reference: normalizedReference,
    requestId,
  }
}

function entryWithoutHash(entry) {
  const { entry_hash: ignored, ...payload } = entry
  return payload
}

function entryHash(entry) {
  return sha256(stableStringify(entryWithoutHash(entry)))
}

function makeReceipt(entry) {
  const head = entry.head
  return {
    schema: RECEIPT_SCHEMA,
    namespace: entry.namespace,
    reference: entry.reference,
    company_id: head.company_id,
    aggregate_kind: head.aggregate_kind,
    aggregate_id: head.aggregate_id,
    aggregate_version: head.aggregate_version,
    event_count: head.event_count,
    source_event_id: head.source_event_id,
    head_hash: head.head_hash,
    proof: {
      schema: PROOF_SCHEMA,
      entry_hash: entry.entry_hash,
      previous_entry_hash: entry.previous_entry_hash,
      chain_length: entry.chain_length,
    },
  }
}

function validateEntry(entry, index, previousHash) {
  invariant(entry && typeof entry === 'object' && !Array.isArray(entry), `anchor entry ${index} must be an object`)
  invariant(entry.schema === ENTRY_SCHEMA, `anchor entry ${index} has an unknown schema`)
  invariant(Number.isSafeInteger(entry.chain_length) && entry.chain_length === index + 1, `anchor entry ${index} has an invalid chain length`)
  invariant(entry.previous_entry_hash === previousHash, `anchor entry ${index} has a broken previous-entry link`)
  validateText(entry.namespace, `anchor entry ${index} namespace`, MAX_NAMESPACE_LENGTH)
  validateText(entry.reference, `anchor entry ${index} reference`, MAX_REFERENCE_LENGTH)
  invariant(isUuid(entry.request_id), `anchor entry ${index} request_id must be a UUID`)
  invariant(typeof entry.recorded_at === 'string' && entry.recorded_at.length > 0, `anchor entry ${index} recorded_at is required`)
  validateHead(entry.head)
  invariant(typeof entry.entry_hash === 'string' && HASH_PATTERN.test(entry.entry_hash), `anchor entry ${index} entry_hash must be a lowercase SHA-256 hash`)
  invariant(entry.entry_hash === entryHash(entry), `anchor entry ${index} entry hash mismatch`)
}

function parseEntries(contents) {
  if (contents.length === 0) return []
  const lines = contents.split('\n')
  if (lines.at(-1) === '') lines.pop()
  return lines.map((line, index) => {
    invariant(line.trim() !== '', `anchor store contains an empty line at ${index}`)
    try {
      return JSON.parse(line)
    } catch (error) {
      throw new Error(`anchor store entry ${index} is not valid JSON: ${error.message}`)
    }
  })
}

function verifyEntries(entries) {
  let previousHash = ZERO_HASH
  const references = new Map()
  const requests = new Map()
  const streamVersions = new Map()
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index]
    validateEntry(entry, index, previousHash)
    const referenceKey = `${entry.namespace}\u0000${entry.reference}`
    const requestKey = `${entry.namespace}\u0000${entry.request_id}`
    invariant(!references.has(referenceKey), `anchor store contains a duplicate reference at entry ${index}`)
    invariant(!requests.has(requestKey), `anchor store contains a duplicate request at entry ${index}`)
    references.set(referenceKey, entry)
    requests.set(requestKey, entry)

    const streamKey = [
      entry.namespace,
      entry.head.company_id,
      entry.head.aggregate_kind,
      entry.head.aggregate_id,
      entry.head.aggregate_version,
    ].join('\u0000')
    const prior = streamVersions.get(streamKey)
    invariant(!prior, `anchor store has duplicate evidence for stream version at entry ${index}`)
    streamVersions.set(streamKey, entry)
    previousHash = entry.entry_hash
  }
  return entries
}

async function readEntries(storeDir) {
  try {
    const contents = await readFile(join(storeDir, STORE_FILE), 'utf8')
    return verifyEntries(parseEntries(contents))
  } catch (error) {
    if (error.code === 'ENOENT') return []
    throw error
  }
}

async function sleep(milliseconds) {
  await new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds))
}

async function withExclusiveLock(storeDir, callback) {
  const lockPath = join(storeDir, LOCK_FILE)
  for (let attempt = 0; attempt < MAX_LOCK_ATTEMPTS; attempt += 1) {
    let lock
    try {
      lock = await open(lockPath, 'wx', 0o600)
    } catch (error) {
      if (error.code !== 'EEXIST') throw error
      await sleep(Math.min(5 + attempt, 50))
      continue
    }
    try {
      await lock.writeFile(`${process.pid}\n`, 'utf8')
      await lock.sync()
      return await callback()
    } finally {
      await lock.close().catch(() => {})
      await unlink(lockPath).catch((error) => {
        if (error.code !== 'ENOENT') throw error
      })
    }
  }
  throw new Error(`timed out acquiring anchor store lock ${lockPath}`)
}

async function appendLine(storeDir, entry) {
  const dataPath = join(storeDir, STORE_FILE)
  const file = await open(dataPath, 'a', 0o600)
  try {
    await file.writeFile(`${stableStringify(entry)}\n`, 'utf8')
    await file.sync()
  } finally {
    await file.close()
  }
  // Sync the directory entry as well: the anchor is not considered retained
  // until both the bytes and the newly-created file name survive a crash.
  try {
    const directory = await open(storeDir, 'r')
    try {
      await directory.sync()
    } finally {
      await directory.close()
    }
  } catch (error) {
    if (!['EINVAL', 'ENOTSUP'].includes(error.code)) throw error
  }
}

function sameHead(left, right) {
  return stableStringify(left) === stableStringify(right)
}

/**
 * Append a DB-exported head to the independent store.
 *
 * The returned `receipt` can be passed directly to
 * `company_record_event_stream_anchor(...)`. A retry with the same namespace,
 * reference, request id, and head is an idempotent read; every other attempt
 * to reuse either identity is rejected rather than overwriting evidence.
 */
export async function appendAnchor(input) {
  const normalized = normalizeInput(input)
  await mkdir(normalized.storeDir, { recursive: true, mode: 0o700 })
  return withExclusiveLock(normalized.storeDir, async () => {
    const entries = await readEntries(normalized.storeDir)
    const existingReference = entries.find(
      (entry) => entry.namespace === normalized.namespace && entry.reference === normalized.reference,
    )
    if (existingReference) {
      if (
        existingReference.request_id === normalized.requestId &&
        sameHead(existingReference.head, normalized.head)
      ) {
        return { idempotent: true, entry: existingReference, receipt: makeReceipt(existingReference) }
      }
      throw new Error('reference is already bound to different evidence')
    }

    const existingRequest = entries.find(
      (entry) => entry.namespace === normalized.namespace && entry.request_id === normalized.requestId,
    )
    if (existingRequest) throw new Error('requestId is already bound to different evidence')

    const streamVersion = entries.find(
      (entry) =>
        entry.namespace === normalized.namespace &&
        sameHead(entry.head, normalized.head),
    )
    if (streamVersion) throw new Error('event-stream head is already anchored with another reference')

    const previousEntry = entries.at(-1)
    const entry = {
      schema: ENTRY_SCHEMA,
      chain_length: entries.length + 1,
      previous_entry_hash: previousEntry?.entry_hash ?? ZERO_HASH,
      namespace: normalized.namespace,
      reference: normalized.reference,
      request_id: normalized.requestId,
      recorded_at: new Date().toISOString(),
      head: normalized.head,
    }
    entry.entry_hash = entryHash(entry)
    await appendLine(normalized.storeDir, entry)
    return { idempotent: false, entry, receipt: makeReceipt(entry) }
  })
}

/** Verify the complete retained chain and return its immutable entries. */
export async function verifyAnchorStore(storeDir) {
  invariant(typeof storeDir === 'string' && storeDir.trim() !== '', 'storeDir is required')
  const entries = await readEntries(resolve(storeDir))
  return {
    entries,
    head_entry: entries.at(-1) ?? null,
    store_file: join(resolve(storeDir), STORE_FILE),
  }
}

function usage() {
  return [
    'Usage:',
    '  event-stream-anchor-store.mjs append --store DIR --head FILE --namespace NAME --reference REF --request-id UUID',
    '  event-stream-anchor-store.mjs verify --store DIR',
  ].join('\n')
}

function option(args, name) {
  const index = args.indexOf(name)
  if (index < 0 || index + 1 >= args.length) throw new Error(`missing ${name}`)
  return args[index + 1]
}

async function main(args) {
  const command = args[0]
  if (command === 'append') {
    const head = JSON.parse(await readFile(option(args, '--head'), 'utf8'))
    const result = await appendAnchor({
      storeDir: option(args, '--store'),
      head,
      namespace: option(args, '--namespace'),
      reference: option(args, '--reference'),
      requestId: option(args, '--request-id'),
    })
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`)
    return
  }
  if (command === 'verify') {
    const result = await verifyAnchorStore(option(args, '--store'))
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`)
    return
  }
  throw new Error(usage())
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href
if (isMain) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`)
    process.exitCode = 1
  })
}
