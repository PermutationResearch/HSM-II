import assert from "node:assert/strict";
import { symbolKey } from "../symbol-key.mjs";

const cases = [
  // Case is the collision actually seen live: 0X and 0x across five contracts.
  [["0X", "0x"], "fold case"],
  [["IBM", "ibm", "Ibm"], "fold mixed case"],
  // Cyrillic lookalikes render identically to ASCII in a monospace tape.
  [["IBM", "ІBM"], "fold Cyrillic I"],
  [["OPENAI", "ОPENAI"], "fold Cyrillic O"],
  [["cope", "сope"], "fold Cyrillic c"],
  // Invisible characters are the cheapest way to fake a distinct symbol.
  [["WETH", "W​ETH", "WETH﻿"], "strip zero-width"],
  // Punctuation and spacing carry no identity.
  [["VANTENEV", "VAN TENEV", "VAN-TENEV", "V.A.N.T.E.N.E.V"], "strip separators"],
  // NFKC maps fullwidth and styled forms onto plain ASCII.
  [["NVDA", "ＮＶＤＡ"], "fold fullwidth"],
];

for (const [variants, label] of cases) {
  const keys = variants.map(symbolKey);
  assert.equal(new Set(keys).size, 1, `${label}: ${JSON.stringify(variants)} -> ${JSON.stringify(keys)}`);
  assert.ok(keys[0], `${label}: produced an empty key`);
}

// Distinct symbols must not be merged, or the flag would fire on everything.
const distinct = ["WETH", "META", "AMZN", "CRC", "CRCL", "0x", "NFLX", "NOTFLIX", "GME", "GMEX"];
const distinctKeys = distinct.map(symbolKey);
assert.equal(new Set(distinctKeys).size, distinct.length,
  `distinct symbols collapsed: ${JSON.stringify(distinctKeys)}`);

// Symbols carrying no alphanumerics yield no key rather than an empty bucket
// that every such token would share.
for (const empty of ["", "   ", "​", "!!!", "---", null, undefined, 42]) {
  assert.equal(symbolKey(empty), null, `expected null key for ${JSON.stringify(empty)}`);
}

console.log(`symbol-key: ${cases.length} folding groups + ${distinct.length} distinct symbols + 7 empty cases passed`);

// --- shortTags: the disambiguator must actually disambiguate ---
import { shortTags } from "../symbol-key.mjs";

// Real RUFUS contracts observed live. Two of the nine end in "1e18", which is
// exactly the case a fixed four-character tag got wrong.
const rufus = [
  "0x430bd8beb084805ce443ffc3a7a4368fc7df4fef",
  "0xf6ad159d740664f350156ab3ff0e882c6190e59b",
  "0xf70a10f589a93dd6f05089bbe2c3d5df94065fa3",
  "0x39a0412a96bd211558c982c1b1a338c19baf26ad",
  "0x0c550d0b34c3a2939eab3d5a4e4c18c6e453521c",
  "0x2a7d3658107646301d1bb7d61cb2d2df1686d7f5",
  "0x66e5725f65d6c22b426b39c348bd0d4d46d7173c",
  "0x218d84bdd20982bd7c3cdbf2e6d8bb7fd6fe1e18",
  "0x3f5dec6fe1d27940a22c38a05595477d4d071e18",
];
assert.equal(new Set(rufus.map((a) => a.slice(-4))).size, rufus.length - 1,
  "fixture no longer reproduces the last-4 clash this test exists for");

const tags = shortTags(rufus);
assert.equal(new Set(tags.values()).size, rufus.length, "shortTags produced a duplicate tag");
for (const address of rufus) {
  assert.ok(address.endsWith(tags.get(address)), `tag for ${address} is not its own suffix`);
}
assert.ok([...tags.values()].every((tag) => tag.length === 5),
  "expected the shortest length that separates this group");

// A group that never separates must still return one entry per address rather
// than collapsing them.
const identical = ["0xabc", "0xabc"];
assert.equal(shortTags(identical).size, 1, "identical addresses collapse to one key");

// The common case stays compact.
const distinctTail = ["0x1111aaaa", "0x2222bbbb", "0x3333cccc"];
assert.ok([...shortTags(distinctTail).values()].every((tag) => tag.length === 4),
  "unambiguous groups should keep the short four-character tag");

console.log(`short-tags: grew ${rufus.length} vanity addresses to unique 5-char tags; compact case stays at 4`);

// --- displayText: chain strings are attacker-controlled ---
import { displayText, MAX_DISPLAY_LENGTH } from "../symbol-key.mjs";

// Markup is neutralised by textContent at render time, but the sanitiser must
// not be the thing that introduces it either.
for (const markup of ['<script>alert(1)</script>', '<img src=x onerror=alert(1)>', '" onmouseover="x']) {
  const out = displayText(markup);
  assert.ok(out === null || out.length <= MAX_DISPLAY_LENGTH,
    `markup input must be length-clamped, got ${JSON.stringify(out)}`);
}

// A right-to-left override visually reverses everything after it, so a symbol
// can render as a different word entirely. It must not survive.
const rlo = displayText("EVIL‮kcatta");
assert.ok(!/‮/.test(rlo), `RLO override survived: ${JSON.stringify(rlo)}`);
for (const format of ["‪", "‫", "‬", "‭", "⁦", "⁩", "​", "‍", "﻿"]) {
  const out = displayText(`AB${format}CD`);
  assert.equal(out, "ABCD", `format character ${escape(format)} survived: ${JSON.stringify(out)}`);
}

// A 5,000-character symbol pushed the tape's scroll width to 69,387px against a
// 620px viewport — unreadable for every viewer, with no script involved.
const long = displayText("X".repeat(5000));
assert.ok(long.length <= MAX_DISPLAY_LENGTH, `long symbol not clamped: ${long.length} chars`);
assert.ok(long.endsWith("…"), "a clamped symbol should show it was truncated");

// Newlines and tabs would break a monospace table layout.
assert.equal(displayText("AAA\nBBB\tCCC"), "AAA BBB CCC");

// Ordinary symbols must pass through untouched, or the sanitiser is worse than
// the problem.
for (const ok of ["WETH", "USDG", "VAN TENEV", "pBTC3x", "Rufus the Corgi", "0x"]) {
  assert.equal(displayText(ok), ok, `sanitiser altered a legitimate symbol: ${ok}`);
}

// Nothing left after cleaning must yield null so the caller can fall back to an
// address rather than render an empty cell.
for (const empty of ["", "   ", "​​", "‮", null, 42]) {
  assert.equal(displayText(empty), null, `expected null for ${JSON.stringify(empty)}`);
}

console.log(`display-text: markup clamped, ${9} format chars stripped, 5000-char symbol -> ${long.length}, 6 legitimate symbols unchanged`);
