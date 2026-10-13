import assert from 'node:assert/strict';
import { findForkPoint } from '../fork-point.mjs';

const stored = [{ number: 110, hash: '0xa110' }, { number: 107, hash: '0xa107' }, { number: 101, hash: '0xa101' }, { number: 90, hash: '0xa90' }];
const chainWith = (diverged) => async (number) => number >= diverged ? `0xb${number}` : `0xa${number}`;
let reads = 0;
const counted = (read) => async (number) => { reads += 1; return read(number); };

// A one-block reorg orphans one stored height, not the whole tracked range.
assert.deepEqual(await findForkPoint({ stored, readChainHash: chainWith(110) }), { ancestor: 107, orphan_from: 110, searched: 2, bounded: false });
// Deeper divergence stops at the first agreeing stored block (heights are sparse).
reads = 0;
assert.deepEqual(await findForkPoint({ stored, readChainHash: counted(chainWith(102)) }), { ancestor: 101, orphan_from: 107, searched: 3, bounded: false });
assert.equal(reads, 3, 'the search stops at the ancestor; older history is never re-read');
// Case-insensitive hash comparison.
assert.equal((await findForkPoint({ stored: [{ number: 5, hash: '0xABC' }], readChainHash: async () => '0xabc' })).ancestor, 5);
// No ancestor inside the window: only the window is orphaned and the result says it was bounded.
assert.deepEqual(await findForkPoint({ stored, readChainHash: chainWith(0) }), { ancestor: null, orphan_from: 90, searched: 4, bounded: true });
// An unreadable chain is an error, never a silent "no reorg".
await assert.rejects(findForkPoint({ stored, readChainHash: async () => null }), /cannot read the chain/);
assert.deepEqual(await findForkPoint({ stored: [], readChainHash: chainWith(0) }), { ancestor: null, orphan_from: null, searched: 0, bounded: false });
console.log('fork-point: shallow and sparse reorgs orphan only above the common ancestor; bounded search is reported');
