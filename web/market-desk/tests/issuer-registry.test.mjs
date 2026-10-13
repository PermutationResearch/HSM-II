import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createIssuerRegistry, ISSUER_SCHEMA } from "../issuer-registry.mjs";

const dir = mkdtempSync(join(tmpdir(), "issuers-"));
const path = join(dir, "nested", "issuers.json");
const IBM = { address: "0x980DCF6766FA79F5CF0C4AADB3AB477FF15A9619", symbol: "IBM", name: "IBM • Robinhood Token", decimals: 18, block: 55_000_000 };

// Fresh file: remember once, ignore the duplicate, persist atomically.
const errors = [];
const registry = createIssuerRegistry({ path, now: () => 1_700_000_000, onError: (e) => errors.push(e) });
assert.deepEqual(registry.load(), [], "missing file loads as empty without error");
assert.equal(registry.remember(IBM), true);
assert.equal(registry.remember({ ...IBM, name: "changed" }), false, "second remember of the same contract is a no-op");
assert.equal(registry.size, 1);
assert.equal(registry.get("0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619").name, "IBM • Robinhood Token", "lookup is case-insensitive and the first record wins");
const onDisk = JSON.parse(readFileSync(path, "utf8"));
assert.equal(onDisk.schema, ISSUER_SCHEMA);
assert.equal(onDisk.issuers[0].proved_at, 1_700_000_000);

// A new process sees what the old one proved.
const reloaded = createIssuerRegistry({ path, onError: (e) => errors.push(e) });
assert.equal(reloaded.load().length, 1);
assert.equal(reloaded.bySymbolKey("ibm")[0].address, IBM.address.toLowerCase());
assert.deepEqual(reloaded.bySymbolKey("tsla"), []);

// Garbage entries are dropped, not trusted.
writeFileSync(path, JSON.stringify({ schema: ISSUER_SCHEMA, issuers: [
  { address: "not-an-address", symbol: "X" },
  { address: "0x" + "1".repeat(40), symbol: "" },
  { address: "0x" + "2".repeat(40), symbol: "OK", decimals: "18" },
] }));
const partial = createIssuerRegistry({ path, onError: (e) => errors.push(e) });
assert.equal(partial.load().length, 1, "only the well-formed entry survives");
assert.equal(partial.get("0x" + "2".repeat(40)).decimals, null, "non-integer decimals are nulled");

// A corrupt file is reported and treated as empty; the process keeps running.
writeFileSync(path, "{ not json");
const corrupt = createIssuerRegistry({ path, onError: (e) => errors.push(e) });
assert.deepEqual(corrupt.load(), []);
assert.equal(errors.length, 1, "corrupt file is surfaced through onError");
assert.equal(errors[0] instanceof SyntaxError, true);

// No path: memory only, still answers.
const memory = createIssuerRegistry();
assert.equal(memory.remember(IBM), true);
assert.equal(memory.has(IBM.address), true);
assert.deepEqual(memory.load(), [], "load with no path clears to empty");

console.log("issuer-registry: remember/dedupe, atomic persist, reload, invalid entries dropped, corrupt file tolerated, memory-only passed");
