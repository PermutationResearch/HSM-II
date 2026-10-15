const ADDRESS = /^0x[0-9a-f]{40}$/i;
const SYMBOL = /^[A-Z0-9._-]{1,24}$/;

export function parseTrustedAnchors(raw) {
  const anchors = new Map();
  for (const value of String(raw || "").split(",").map((item) => item.trim()).filter(Boolean)) {
    const [symbolRaw, addressRaw, decimalsRaw] = value.split(":");
    const symbol = String(symbolRaw || "").toUpperCase();
    const address = String(addressRaw || "").toLowerCase();
    const decimals = Number(decimalsRaw);
    if (!SYMBOL.test(symbol) || !ADDRESS.test(address) || !Number.isInteger(decimals) || decimals < 0 || decimals > 36) {
      throw new Error(`invalid trusted anchor ${JSON.stringify(value)}; expected SYMBOL:0xADDRESS:DECIMALS`);
    }
    anchors.set(address, { address, symbol, decimals });
  }
  if (!anchors.size) throw new Error("at least one trusted anchor contract is required");
  return anchors;
}

export function trustedAnchor(anchors, token, metadata) {
  const entry = anchors.get(String(token || "").toLowerCase());
  if (!entry) return null;
  const metadataMatches = Boolean(
    metadata?.resolved
    && String(metadata.symbol || "").toUpperCase() === entry.symbol
    && Number(metadata.decimals) === entry.decimals
  );
  return { ...entry, metadata_matches: metadataMatches };
}
