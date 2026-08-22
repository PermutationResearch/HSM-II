import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

import { appendAnchor, verifyAnchorStore } from './event-stream-anchor-store.mjs'

const COMPANY_ID = '11111111-1111-4111-8111-111111111111'
const TASK_ID = '22222222-2222-4222-8222-222222222222'

function head(version, hash, aggregateId = TASK_ID) {
  return {
    schema: 'company_os.event_stream_head.v1',
    company_id: COMPANY_ID,
    aggregate_kind: 'task_state',
    aggregate_id: aggregateId,
    aggregate_version: version,
    event_count: version,
    source_event_id: `33333333-3333-4333-8333-${String(version).padStart(12, '0')}`,
    head_hash: hash,
  }
}

async function withStore(run) {
  const storeDir = await mkdtemp(join(tmpdir(), 'hsm-event-anchor-store-'))
  try {
    return await run(storeDir)
  } finally {
    await rm(storeDir, { recursive: true, force: true })
  }
}

test('appends immutable anchors and returns the existing database receipt shape', async () => {
  await withStore(async (storeDir) => {
    const first = await appendAnchor({
      storeDir,
      head: head(1, 'a'.repeat(64)),
      namespace: 'test-anchor-store',
      reference: 'anchor/0001',
      requestId: '44444444-4444-4444-8444-444444444444',
    })

    assert.equal(first.idempotent, false)
    assert.equal(first.entry.chain_length, 1)
    assert.equal(first.entry.previous_entry_hash, '0'.repeat(64))
    assert.equal(first.receipt.schema, 'company_os.external_event_stream_anchor.v1')
    assert.equal(first.receipt.namespace, 'test-anchor-store')
    assert.equal(first.receipt.reference, 'anchor/0001')
    assert.deepEqual(first.receipt.proof, {
      schema: 'company_os.external_anchor_store_proof.v1',
      entry_hash: first.entry.entry_hash,
      previous_entry_hash: '0'.repeat(64),
      chain_length: 1,
    })

    const retry = await appendAnchor({
      storeDir,
      head: head(1, 'a'.repeat(64)),
      namespace: 'test-anchor-store',
      reference: 'anchor/0001',
      requestId: '44444444-4444-4444-8444-444444444444',
    })
    assert.equal(retry.idempotent, true)
    assert.deepEqual(retry.receipt, first.receipt)

    const second = await appendAnchor({
      storeDir,
      head: head(2, 'b'.repeat(64)),
      namespace: 'test-anchor-store',
      reference: 'anchor/0002',
      requestId: '55555555-5555-4555-8555-555555555555',
    })
    assert.equal(second.idempotent, false)
    assert.equal(second.entry.chain_length, 2)
    assert.equal(second.entry.previous_entry_hash, first.entry.entry_hash)

    const verified = await verifyAnchorStore(storeDir)
    assert.equal(verified.entries.length, 2)
    assert.equal(verified.entries[1].entry_hash, second.entry.entry_hash)
  })
})

test('rejects conflicting references and detects tampering of retained evidence', async () => {
  await withStore(async (storeDir) => {
    await appendAnchor({
      storeDir,
      head: head(1, 'c'.repeat(64)),
      namespace: 'test-anchor-store',
      reference: 'anchor/0001',
      requestId: '66666666-6666-4666-8666-666666666666',
    })

    await assert.rejects(
      appendAnchor({
        storeDir,
        head: head(1, 'd'.repeat(64)),
        namespace: 'test-anchor-store',
        reference: 'anchor/0001',
        requestId: '77777777-7777-4777-8777-777777777777',
      }),
      /reference is already bound to different evidence/,
    )

    const path = join(storeDir, 'anchors.ndjson')
    const original = await readFile(path, 'utf8')
    const forged = JSON.parse(original.trim())
    forged.head.head_hash = 'e'.repeat(64)
    await writeFile(path, `${JSON.stringify(forged)}\n`)

    await assert.rejects(verifyAnchorStore(storeDir), /entry hash mismatch/)
  })
})

test('serializes concurrent appends without corrupting the hash chain', async () => {
  await withStore(async (storeDir) => {
    await Promise.all(
      [
        ['anchor/a', '88888888-8888-4888-8888-888888888888', 'f', TASK_ID],
        ['anchor/b', '99999999-9999-4999-8999-999999999999', '1', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'],
      ].map(([reference, requestId, hash, aggregateId]) =>
        appendAnchor({
          storeDir,
          head: head(1, hash.repeat(64), aggregateId),
          namespace: 'concurrent-store',
          reference,
          requestId,
        }),
      ),
    )

    const verified = await verifyAnchorStore(storeDir)
    assert.equal(verified.entries.length, 2)
    assert.equal(verified.entries[0].chain_length, 1)
    assert.equal(verified.entries[1].chain_length, 2)
    assert.equal(
      verified.entries[1].previous_entry_hash,
      verified.entries[0].entry_hash,
    )
  })
})
