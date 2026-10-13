// Where did our stored chain and the provider's chain diverge? Walk our stored
// canonical blocks (newest first, possibly sparse) and ask the chain for the
// hash at each height; the first agreement is the common ancestor and every
// stored height above it is orphaned. Bounded: without an agreeing ancestor
// inside the search window, only that window is orphaned and `bounded` says so.
export async function findForkPoint({ stored, readChainHash }) {
  if (!Array.isArray(stored) || !stored.length) return { ancestor: null, orphan_from: null, searched: 0, bounded: false };
  let orphanFrom = stored[0].number;
  let searched = 0;
  for (const block of stored) {
    const chainHash = await readChainHash(block.number);
    searched += 1;
    if (!chainHash) throw new Error("cannot read the chain while searching for the fork point");
    if (String(chainHash).toLowerCase() === String(block.hash).toLowerCase()) {
      return { ancestor: block.number, orphan_from: orphanFrom, searched, bounded: false };
    }
    orphanFrom = block.number;
  }
  return { ancestor: null, orphan_from: orphanFrom, searched, bounded: true };
}
