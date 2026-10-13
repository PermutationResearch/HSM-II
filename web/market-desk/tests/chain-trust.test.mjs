import assert from "node:assert/strict";
import { parseTrustedAnchors, trustedAnchor } from "../chain-trust.mjs";

const address = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
const anchors = parseTrustedAnchors(`USDG:${address}:6`);

assert.deepEqual(trustedAnchor(anchors, address, { symbol: "USDG", decimals: 6, resolved: true }), {
  address,
  symbol: "USDG",
  decimals: 6,
  metadata_matches: true,
});
assert.equal(trustedAnchor(anchors, "0x0000000000000000000000000000000000000bad", {
  symbol: "USDG", decimals: 6, resolved: true,
}), null, "a self-declared stablecoin symbol must not create a dollar anchor");

const mismatched = trustedAnchor(anchors, address, { symbol: "FAKE", decimals: 18, resolved: true });
assert.equal(mismatched?.address, address, "contract identity must come from the configured address allowlist");
assert.equal(mismatched?.metadata_matches, false, "metadata mismatches must remain observable");

assert.throws(() => parseTrustedAnchors("USDG:not-an-address:6"), /invalid trusted anchor/i);
assert.throws(() => parseTrustedAnchors(`USDG:${address}:99`), /invalid trusted anchor/i);

console.log("chain-trust: address allowlist and metadata diagnostics passed");
