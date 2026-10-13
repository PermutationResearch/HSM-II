// Legacy discovery cache of interface-compatible candidates. This file never
// authenticates an issuer; official-stocks.mjs owns that trust boundary.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { symbolKey } from "./symbol-key.mjs";

export const ISSUER_SCHEMA = "issuers/v1";
export const MAX_ISSUERS = 5_000;
const ADDRESS = /^0x[0-9a-f]{40}$/;

function normalise(entry) {
  const address = String(entry?.address ?? "").toLowerCase();
  const symbol = typeof entry?.symbol === "string" ? entry.symbol.slice(0, 24) : "";
  if (!ADDRESS.test(address) || !symbolKey(symbol)) return null;
  return {
    address,
    symbol,
    name: typeof entry.name === "string" ? entry.name.slice(0, 64) : null,
    decimals: Number.isInteger(entry.decimals) ? entry.decimals : null,
    block: Number.isInteger(entry.block) ? entry.block : null,
    proved_at: Number.isInteger(entry.proved_at) ? entry.proved_at : null,
  };
}

export function createIssuerRegistry({ path = null, now = () => Math.floor(Date.now() / 1_000), onError = () => {} } = {}) {
  const issuers = new Map();

  function persist() {
    if (!path) return;
    const body = JSON.stringify({ schema: ISSUER_SCHEMA, issuers: [...issuers.values()] }, null, 1);
    const tmp = `${path}.tmp`;
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(tmp, body);
    renameSync(tmp, path);
  }

  return {
    // Returns the entries it loaded so the caller can seed derived state.
    load() {
      issuers.clear();
      if (!path) return [];
      let parsed;
      try {
        parsed = JSON.parse(readFileSync(path, "utf8"));
      } catch (error) {
        if (error.code !== "ENOENT") onError(error);
        return [];
      }
      if (parsed?.schema !== ISSUER_SCHEMA || !Array.isArray(parsed.issuers)) { onError(new Error("issuer registry: unrecognised schema")); return []; }
      for (const raw of parsed.issuers) {
        const entry = normalise(raw);
        if (entry && issuers.size < MAX_ISSUERS) issuers.set(entry.address, entry);
      }
      return [...issuers.values()];
    },
    // True when the contract was not already recorded.
    remember(entry) {
      const clean = normalise({ proved_at: now(), ...entry });
      if (!clean || issuers.has(clean.address) || issuers.size >= MAX_ISSUERS) return false;
      issuers.set(clean.address, clean);
      try { persist(); } catch (error) { onError(error); }
      return true;
    },
    has(address) { return issuers.has(String(address).toLowerCase()); },
    get(address) { return issuers.get(String(address).toLowerCase()) ?? null; },
    values() { return [...issuers.values()]; },
    bySymbolKey(key) { return [...issuers.values()].filter((entry) => symbolKey(entry.symbol) === key); },
    get size() { return issuers.size; },
    get path() { return path; },
  };
}
