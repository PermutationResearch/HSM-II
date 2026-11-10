// Product cases on pinned snapshots (owner, 2026-11-10). Owner-written: each case names a pinned research_workspace
// snapshot (snapshot.id), a question that names it, and the figures the engine computed from that snapshot. This file
// is part of the critic (learning/critic.mjs): the loop never edits it, and agents never write cases into it. Drafts
// come from `node web/market-desk/scripts/research/product-eval.mjs draft` and are reviewed by the owner before they
// are copied here. Scored per product by learning/product-score.mjs; never blended across products.
//   { id, product: 'trenches'|'pinechart'|'thelma', snapshot_id, question, expected: [{ label, value, path }] }
export const PRODUCT_CASES = Object.freeze([]);
