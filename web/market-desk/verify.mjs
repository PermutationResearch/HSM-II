import { authenticatedIssuer } from './official-stocks.mjs';
// The atomic unit every product on top of this indexer consumes: given one
// token address, what is it, and how sure are we? Pure composition over facts
// the indexer already holds, so it is unit-testable without a chain.
//
// Verdicts are deliberately few and conservative:
//   verified-equity      exact chain/address in the current official issuer directory
//   verified-stablecoin  address is on the configured anchor allowlist
//   impersonation-risk   shares a ticker with a verified contract but is not one
//   unverified           everything else -- most memecoins. Not "fake": unknown.
export function composeVerdict({
  token, metadata = null, equity = null, feed = null, oracle = null,
  collision = null, anchor = null, mark = null, canonicality = "unconfirmed",
  seen = false, issuer = null,
}) {
  const address = String(token || "").toLowerCase();
  const identity = authenticatedIssuer(address, issuer);
  const symbol = identity?.symbol ?? metadata?.symbol ?? null;
  if (!identity) oracle = null;
  const evidence = [];
  let kind = "unknown";
  if (metadata?.resolved) { kind = "erc20"; evidence.push("token metadata available from a probe or retained catalog"); }
  if (anchor) { kind = "trusted-stablecoin"; evidence.push(`address on the configured stablecoin allowlist as ${anchor.symbol}`); if (anchor.metadata_matches === false) evidence.push("WARNING: on-chain metadata does not match the allowlist entry"); }
  if (equity?.equity) {
    kind = "equity-compatible-contract";
    evidence.push(`contract answered uiMultiplier()=${equity.ui_multiplier_text} and oraclePaused()=${equity.oracle_paused}`);
    if (feed) evidence.push(`Chainlink feed "${feed.name}" at ${feed.proxy}`);
    else evidence.push("no Chainlink feed for this base ticker");
  } else if (equity && !equity.equity) {
    evidence.push("equity interface probe failed or reverted; this does not establish issuer identity");
  }

  if (identity) {
    kind = "robinhood-equity";
    evidence.push(`exact address listed by Robinhood for chain ${identity.chain_id}: ${identity.source}; checked ${new Date(identity.fetched_at * 1000).toISOString()}`);
    if (metadata?.resolved && (metadata.symbol !== identity.symbol || metadata.decimals !== identity.decimals)) evidence.push("WARNING: on-chain metadata differs from the official directory");
  } else evidence.push("Issuer not authenticated: no current official directory match. A ticker, name, compatible interface or matching oracle feed is not issuer proof.");

  const sharedBy = collision ? collision.peers + 1 : 1;
  const impersonationRisk = Boolean(collision?.issuerInGroup) && !identity && !anchor;
  if (collision) evidence.push(`ticker "${symbol}" is declared by ${sharedBy} contracts; this one is ${collision.dominant ? "the most traded" : "not the most traded"}`);
  if (impersonationRisk) evidence.push("another contract with this ticker IS a verified issuer token");

  let verdict = "unverified";
  if (identity) verdict = "verified-equity";
  else if (anchor) verdict = "verified-stablecoin";
  else if (impersonationRisk) verdict = "impersonation-risk";

  const price = {
    mark_usd: Number.isFinite(mark) ? mark : null,
    mark_kind: Number.isFinite(mark) ? "trade_median" : null,
    oracle: oracle && oracle.available !== false ? oracle : null,
    execution_vs_oracle_pct: Number.isFinite(mark) && oracle?.usd_approx > 0 ? ((mark - oracle.usd_approx) / oracle.usd_approx) * 100 : null,
  };

  return {
    token: address,
    symbol,
    name: identity?.name ?? metadata?.name ?? null,
    decimals: identity?.decimals ?? (Number.isInteger(metadata?.decimals) ? metadata.decimals : null),
    verdict,
    identity: { kind, evidence, issuer: identity },
    ticker: { symbol, shared_by: sharedBy, dominant: collision ? collision.dominant : null, tag: collision?.tag ?? null },
    price,
    canonicality_of_last_trade: seen ? canonicality : null,
    seen_trading: seen,
    trust_note: "stock identity from Robinhood’s published chain/address directory; stablecoins from a configured allowlist; prices are observations from one hosted RPC (provider testimony), not proofs",
  };
}
