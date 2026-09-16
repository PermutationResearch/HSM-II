#!/usr/bin/env node
// Target-integrity validator for evm-token-due-diligence manifests and broad
// reports. Passing means the artifact is internally consistent: requested,
// queried and reported identities agree, pins match captured headers, every
// pass is backed by evidence, and no unknown is dressed up as a pass. It does
// NOT establish RPC honesty, discovery completeness, or protocol safety.
//
//   node scripts/validate-manifest.mjs <manifest.json> [--report <report.md>]
//
import { readFileSync, existsSync } from "node:fs";
import { dirname, resolve } from "node:path";

export const MANIFEST_SCHEMA = "evm-token-dd/manifest/v1";
export const DISCLAIMER = "PASS validates internal consistency only: not RPC honesty, not discovery completeness, not protocol safety.";

const ADDRESS = /^0x[0-9a-fA-F]{40}$/;
const HASH32 = /^0x[0-9a-fA-F]{64}$/;
const ZERO32 = /^0x0{64}$/;
const PLACEHOLDER = /tbd|todo|xxx|placeholder|\.\.\.|…|example|fixme|deadbeef|cafebabe/i;
const ISO_UTC = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/;

export const ROLES = new Set(["target", "implementation", "beacon", "admin", "owner", "multisig", "timelock", "pool", "pool-manager", "position-manager", "position", "locker", "hook", "router", "factory", "launch-curve", "treasury", "fee-recipient", "vault", "rewards", "bridge", "oracle", "burn", "creator", "deployer", "funder", "other"]);
export const PROVENANCE = new Set(["rpc-log", "rpc-call", "rpc-storage", "rpc-receipt", "factory-event", "launch-tx", "eip1967-slot", "explorer-label", "project-website", "dashboard", "scanner", "user-supplied", "derived"]);
export const RUNTIME_STATUS = new Set(["has-code", "eoa", "unknown"]);
export const CHECK_STATUS = new Set(["pass", "finding", "fail", "unknown", "skipped", "not-applicable"]);
export const EVIDENCE_TYPE = new Set(["proven", "strongly-supported", "inference", "unknown"]);
export const CONFIDENCE = new Set(["high", "medium", "low"]);
export const METADATA_STATUS = new Set(["resolved", "unresolved", "nonstandard"]);
export const RATING = new Set(["critical", "high", "medium", "low", "none-found", "unknown"]);
export const SURFACES = Object.freeze([
  "token_controls", "canonical_lp_principal_custody", "side_pool_removal_risk", "sellability_exit_depth",
  "current_concentration", "historical_launch_integrity", "admin_treasury_reward_custody",
  "reward_accounting_liveness", "utility_redemption_rights", "external_dependencies", "development_disclosure",
]);
const FORBIDDEN_PHRASES = [/unconditionally safe/i, /100\s*%\s*safe/i, /risk[- ]free/i, /cannot be rugged/i, /guaranteed (returns|profits?)/i, /\bsafe to (ape|buy)\b/i];

const isInt = (v) => Number.isInteger(v);
const lower = (s) => (typeof s === "string" ? s.toLowerCase() : s);

export function validateManifest(manifest, { reportText = null, now = () => Date.now() } = {}) {
  const errors = [];
  const warnings = [];
  const err = (code, message) => errors.push({ code, message });
  const warn = (code, message) => warnings.push({ code, message });
  const m = manifest ?? {};

  if (m.schema !== MANIFEST_SCHEMA) err("schema", `schema must be ${MANIFEST_SCHEMA}, got ${JSON.stringify(m.schema)}`);
  const mode = m.mode ?? "broad";
  if (!["packet", "focused", "broad"].includes(mode)) err("mode", `mode must be packet|focused|broad, got ${JSON.stringify(mode)}`);

  // --- identity: requested vs observed ---
  const requested = m.requested ?? {};
  const observed = m.observed ?? {};
  if (!isInt(requested.chain_id) || requested.chain_id <= 0) err("requested-chain", "requested.chain_id must be a positive integer");
  const target = lower(requested.address);
  if (typeof target !== "string" || !ADDRESS.test(target)) err("address-malformed", `requested.address is not a 20-byte hex address: ${JSON.stringify(requested.address)}`);
  else if (PLACEHOLDER.test(target) || /^0x0{40}$/.test(target)) err("address-placeholder", "requested.address looks like a placeholder");
  if (observed.chain_id_source !== "eth_chainId") err("chain-source", `observed.chain_id_source must be "eth_chainId" (got ${JSON.stringify(observed.chain_id_source)}); a chain id that was not read from the RPC is an assumption`);
  if (observed.chain_id !== requested.chain_id) err("chain-mismatch", `requested chain ${requested.chain_id} but the RPC answered chain ${observed.chain_id}: same-symbol tokens on other chains are different assets`);
  if (lower(observed.address) !== target) err("address-mismatch", `observed.address ${observed.address} is not the requested address ${requested.address}`);

  // --- metadata ---
  const metadata = m.metadata;
  if (!metadata || typeof metadata !== "object") err("metadata-missing", "metadata block is required (name, symbol, decimals, total_supply, each with an explicit status)");
  else {
    for (const field of ["name", "symbol", "decimals", "total_supply"]) {
      const entry = metadata[field];
      if (!entry || !METADATA_STATUS.has(entry.status)) { err("metadata-status", `metadata.${field}.status must be resolved|unresolved|nonstandard`); continue; }
      if (entry.status === "resolved") {
        if (entry.value === null || entry.value === undefined || entry.value === "") err("metadata-value", `metadata.${field} is marked resolved but has no value`);
        if (field === "decimals" && !(isInt(entry.value) && entry.value >= 0 && entry.value <= 255)) err("metadata-value", "metadata.decimals must be an integer 0..255 when resolved");
        if (field === "total_supply" && !/^(\d+|0x[0-9a-fA-F]+)$/.test(String(entry.value))) err("metadata-value", "metadata.total_supply must be a decimal or hex integer string when resolved");
      } else if (entry.value !== null && entry.value !== undefined) {
        err("metadata-unresolved-value", `metadata.${field} is ${entry.status} but carries a value; unresolved fields must stay empty`);
      }
    }
  }

  // --- pins ---
  const pins = Array.isArray(m.pins) ? m.pins : [];
  const pinnedChains = new Set();
  const pinIds = new Set();
  if (!pins.length) err("pin-missing", "at least one block pin is required");
  let primaryOnTarget = 0;
  pins.forEach((pin, i) => {
    const at = `pins[${i}]`;
    if (!isInt(pin.chain_id)) err("pin-chain", `${at}.chain_id must be an integer`);
    if (!isInt(pin.block_number) || pin.block_number <= 0) err("pin-number", `${at}.block_number must be a positive integer`);
    if (typeof pin.block_hash !== "string" || !HASH32.test(pin.block_hash)) err("pin-placeholder", `${at}.block_hash is not a 32-byte hash: ${JSON.stringify(pin.block_hash)}`);
    else if (ZERO32.test(pin.block_hash) || PLACEHOLDER.test(pin.block_hash)) err("pin-placeholder", `${at}.block_hash is a placeholder`);
    if (typeof pin.timestamp_utc !== "string" || !ISO_UTC.test(pin.timestamp_utc)) err("pin-timestamp", `${at}.timestamp_utc must be ISO-8601 UTC (YYYY-MM-DDTHH:MM:SSZ)`);
    else if (Date.parse(pin.timestamp_utc) > now() + 300_000) err("pin-future", `${at}.timestamp_utc is in the future`);
    const header = pin.header;
    if (!header || typeof header !== "object") err("pin-header-missing", `${at}.header (captured eth_getBlockByNumber fields) is required`);
    else {
      const headerNumber = /^0x[0-9a-fA-F]+$/.test(header.number ?? "") ? Number(BigInt(header.number)) : null;
      if (headerNumber !== pin.block_number) err("pin-header-mismatch", `${at}: header.number ${header.number} does not match block_number ${pin.block_number}`);
      if (lower(header.hash) !== lower(pin.block_hash)) err("pin-header-mismatch", `${at}: header.hash ${header.hash} does not match block_hash ${pin.block_hash}`);
      const headerTs = /^0x[0-9a-fA-F]+$/.test(header.timestamp ?? "") ? Number(BigInt(header.timestamp)) : null;
      if (typeof pin.timestamp_utc === "string" && ISO_UTC.test(pin.timestamp_utc) && headerTs !== Math.floor(Date.parse(pin.timestamp_utc) / 1000)) err("pin-header-mismatch", `${at}: header.timestamp ${header.timestamp} does not match timestamp_utc ${pin.timestamp_utc}`);
      if (typeof header.parentHash !== "string" || !HASH32.test(header.parentHash)) err("pin-header-parent", `${at}.header.parentHash must be a 32-byte hash`);
    }
    if (isInt(pin.chain_id)) { pinnedChains.add(pin.chain_id); pinIds.add(`pin:${pin.chain_id}:${pin.block_number}`); }
    if (pin.role === "primary" && pin.chain_id === requested.chain_id) primaryOnTarget += 1;
  });
  if (pins.length && primaryOnTarget !== 1) err("pin-primary", `exactly one pin with role "primary" on chain ${requested.chain_id} is required (found ${primaryOnTarget})`);

  // --- runtime ---
  const runtime = m.runtime ?? {};
  if (!RUNTIME_STATUS.has(runtime.status)) err("runtime-status", "runtime.status must be has-code|eoa|unknown");
  if (runtime.status === "eoa") err("target-no-code", "the target has no code at the pin: it is not a token contract");
  if (runtime.status === "has-code" && !(typeof runtime.code_hash === "string" && HASH32.test(runtime.code_hash))) err("runtime-code-hash", "runtime.code_hash (keccak256 of eth_getCode) is required when the target has code");
  if (runtime.status === "unknown" && mode !== "packet") err("runtime-unknown", "runtime status unknown is only acceptable in a packet; a report must resolve whether the target has code");
  if (runtime.is_proxy === true) {
    const impl = lower(runtime.implementation);
    if (!(typeof impl === "string" && ADDRESS.test(impl)) && runtime.proxy_kind !== "beacon") err("proxy-implementation", "runtime.is_proxy is true but runtime.implementation is not an address");
  }

  // --- scope ---
  const scope = Array.isArray(m.scope) ? m.scope : [];
  const seen = new Map();
  let targetScopeEntries = 0;
  scope.forEach((entry, i) => {
    const at = `scope[${i}]`;
    const address = lower(entry.address);
    if (typeof address !== "string" || !ADDRESS.test(address)) { err("address-malformed", `${at}.address is not a 20-byte hex address: ${JSON.stringify(entry.address)}`); return; }
    if (!isInt(entry.chain_id)) err("scope-chain", `${at}.chain_id must be an integer`);
    else if (!pinnedChains.has(entry.chain_id)) err("scope-chain-unpinned", `${at} is on chain ${entry.chain_id}, which has no block pin; every chain in scope needs its own pin`);
    if (!ROLES.has(entry.role)) err("scope-role", `${at}.role ${JSON.stringify(entry.role)} is not a known role`);
    if (!PROVENANCE.has(entry.provenance)) err("scope-provenance", `${at}.provenance ${JSON.stringify(entry.provenance)} is not a known provenance`);
    if (!RUNTIME_STATUS.has(entry.runtime_status)) err("scope-runtime", `${at}.runtime_status must be has-code|eoa|unknown`);
    if (entry.runtime_status === "has-code" && !(typeof entry.code_hash === "string" && HASH32.test(entry.code_hash))) err("scope-code-hash", `${at} has code but no code_hash`);
    if (address === target && entry.role !== "target") err("conflicting-identity", `${at}: the target address is labelled ${entry.role}`);
    if (address === target && entry.chain_id === requested.chain_id && entry.role === "target") {
      targetScopeEntries += 1;
      if (entry.runtime_status !== runtime.status || lower(entry.code_hash) !== lower(runtime.code_hash)) {
        err("conflicting-identity", `${at}: target scope runtime facts do not match the manifest runtime block`);
      }
    }
    const key = `${entry.chain_id}:${address}`;
    const prior = seen.get(key);
    if (prior && (prior.runtime_status !== entry.runtime_status || lower(prior.code_hash) !== lower(entry.code_hash))) err("conflicting-identity", `${at}: ${key} appears twice with different runtime facts`);
    seen.set(key, entry);
    if (runtime.is_proxy && lower(runtime.implementation) === address && entry.role !== "implementation") err("conflicting-identity", `${at}: runtime.implementation is labelled ${entry.role}`);
  });
  if (typeof target === "string" && ADDRESS.test(target) && isInt(requested.chain_id) && targetScopeEntries !== 1) {
    err("scope-target", `scope must contain exactly one target entry for chain ${requested.chain_id} and ${target} (found ${targetScopeEntries})`);
  }
  if (runtime.is_proxy && typeof runtime.implementation === "string" && ADDRESS.test(runtime.implementation) && !scope.some((e) => lower(e.address) === lower(runtime.implementation))) err("proxy-scope", "runtime.implementation must appear in scope with role implementation");

  // --- findings ---
  const findings = Array.isArray(m.findings) ? m.findings : [];
  const findingById = new Map();
  findings.forEach((f, i) => {
    const at = `findings[${i}]`;
    if (typeof f.id !== "string" || !f.id) { err("finding-id", `${at}.id is required`); return; }
    if (findingById.has(f.id)) err("finding-id", `${at}: duplicate finding id ${f.id}`);
    findingById.set(f.id, f);
    for (const field of ["proposition", "artifact", "decoding_basis", "alternatives", "coverage", "stale_when"]) if (typeof f[field] !== "string" || !f[field].trim()) err("finding-field", `${at}.${field} is required`);
    if (!isInt(f.chain_id) || !pinnedChains.has(f.chain_id)) err("finding-chain", `${at}.chain_id must be a pinned chain`);
    if (typeof f.address !== "string" || !ADDRESS.test(f.address)) err("address-malformed", `${at}.address is not a 20-byte hex address`);
    else if (isInt(f.chain_id) && !seen.has(`${f.chain_id}:${lower(f.address)}`)) err("finding-scope", `${at} refers to an address absent from scope`);
    if (!EVIDENCE_TYPE.has(f.evidence_type)) err("finding-evidence-type", `${at}.evidence_type must be proven|strongly-supported|inference|unknown`);
    if (!CONFIDENCE.has(f.confidence)) err("finding-confidence", `${at}.confidence must be high|medium|low`);
    const ref = f.pin_or_tx;
    if (!(typeof ref === "string" && (HASH32.test(ref) || pinIds.has(ref)))) err("finding-pin", `${at}.pin_or_tx must be a transaction hash or an existing "pin:<chain>:<block>" reference`);
    if (f.evidence_type === "proven" && f.confidence !== "high") warn("finding-confidence", `${at}: proven evidence with ${f.confidence} confidence; check the label`);
  });

  // --- checks ---
  const checks = Array.isArray(m.checks) ? m.checks : [];
  const checkById = new Map();
  checks.forEach((c, i) => {
    const at = `checks[${i}]`;
    if (typeof c.id !== "string" || !c.id) { err("check-id", `${at}.id is required`); return; }
    if (checkById.has(c.id)) err("check-id", `${at}: duplicate check id ${c.id}`);
    checkById.set(c.id, c);
    if (!CHECK_STATUS.has(c.status)) { err("check-status", `${at}.status ${JSON.stringify(c.status)} is not pass|finding|fail|unknown|skipped|not-applicable`); return; }
    const evidence = Array.isArray(c.evidence) ? c.evidence : [];
    if (["pass", "finding", "fail"].includes(c.status)) {
      if (!evidence.length) err("pass-without-evidence", `${at} (${c.id}) is "${c.status}" with no evidence rows`);
      for (const id of evidence) if (!findingById.has(id)) err("check-evidence-missing", `${at} cites finding ${id}, which does not exist`);
      if (c.status === "pass" && !evidence.some((id) => ["proven", "strongly-supported"].includes(findingById.get(id)?.evidence_type))) err("pass-without-proof", `${at} (${c.id}) is a pass but none of its evidence is proven or strongly-supported`);
    }
    if (["unknown", "skipped"].includes(c.status) && !(typeof c.note === "string" && c.note.trim())) err("unknown-without-reason", `${at} (${c.id}) is ${c.status} without a note saying why and what remains unknown`);
  });
  const passed = Array.isArray(m.summary?.passed) ? m.summary.passed : [];
  for (const id of passed) {
    const check = checkById.get(id);
    if (!check) err("summary-unknown-check", `summary.passed lists ${id}, which is not a check`);
    else if (check.status !== "pass") err("unknown-as-pass", `summary.passed lists ${id} whose status is "${check.status}": an unknown or skipped check is never a pass`);
  }

  // --- ratings (broad reports) ---
  if (mode === "broad") {
    const ratings = m.ratings ?? {};
    for (const surface of SURFACES) {
      const r = ratings[surface];
      if (!r) { err("rating-missing", `ratings.${surface} is required in a broad report`); continue; }
      if (!RATING.has(r.rating)) err("rating-value", `ratings.${surface}.rating must be critical|high|medium|low|none-found|unknown`);
      if (typeof r.coverage !== "string" || !r.coverage.trim()) err("rating-coverage", `ratings.${surface}.coverage must say what was and was not examined`);
      if (!pinIds.has(r.time_basis)) err("rating-time-basis", `ratings.${surface}.time_basis must reference an existing pin (pin:<chain>:<block>)`);
      if (r.rating !== "unknown" && !(Array.isArray(r.evidence) && r.evidence.length)) err("rating-evidence", `ratings.${surface} is ${r.rating} without evidence rows`);
      for (const id of Array.isArray(r.evidence) ? r.evidence : []) if (!findingById.has(id)) err("rating-evidence-missing", `ratings.${surface} cites finding ${id}, which does not exist`);
    }
    if (m.summary?.overall && /^(safe|pass|ok|green)$/i.test(String(m.summary.overall))) err("unbounded-verdict", "summary.overall must be a bounded, conditional verdict, not a bare safe/pass");
  }

  // --- declarations ---
  const decl = m.declarations ?? {};
  if (decl.no_real_signing !== true) err("declaration-signing", "declarations.no_real_signing must be true");
  if (decl.no_broadcast !== true) err("declaration-broadcast", "declarations.no_broadcast must be true");
  const fork = decl.fork ?? {};
  if (fork.used === true) {
    if (fork.verified_disposable !== true) err("fork-unverified", "fork writes require declarations.fork.verified_disposable === true");
    if (fork.accounts !== "synthetic") err("fork-accounts", "fork writes require declarations.fork.accounts === \"synthetic\"");
    if (fork.results_labelled_counterfactual !== true) err("fork-labelling", "fork results must be labelled counterfactual");
  }

  // --- report identity ---
  if (mode !== "packet") {
    const report = m.report ?? {};
    if (typeof report.path !== "string" || !report.path) err("report-path", "report.path is required for focused and broad manifests");
    if (!report.target || report.target.chain_id !== requested.chain_id || lower(report.target.address) !== target) err("report-target-mismatch", "report.target must exactly match requested");
    if (reportText !== null) {
      const head = reportText.split("\n").slice(0, 40).join("\n");
      const chainOk = new RegExp(`chain(\\s*id)?\\s*[:#·-]?\\s*${requested.chain_id}\\b`, "i").test(head);
      const addressOk = typeof target === "string" && head.toLowerCase().includes(target);
      if (!chainOk || !addressOk) err("report-target-mismatch", `report header (first 40 lines) must name chain ${requested.chain_id} and ${target}`);
      const targetLines = head.split("\n").filter((line) => /^\s*(#+\s*)?(\*\*)?\s*(target|token|contract)\b/i.test(line));
      for (const line of targetLines) for (const found of line.match(/0x[0-9a-fA-F]{40}(?![0-9a-fA-F])/g) ?? []) if (found.toLowerCase() !== target) err("report-target-mismatch", `report target line names ${found}, not the requested ${target}`);
      for (const phrase of FORBIDDEN_PHRASES) if (phrase.test(reportText)) err("unbounded-language", `report contains unbounded language matching ${phrase}`);
    } else if (typeof report.path === "string" && report.path) err("report-unread", "report text was not supplied; report/target identity could not be checked");
  }

  return { ok: errors.length === 0, errors, warnings, disclaimer: DISCLAIMER };
}

function parseArgs(argv) {
  const args = { _: [] };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i].startsWith("--")) args[argv[i].slice(2)] = argv[i + 1] && !argv[i + 1].startsWith("--") ? argv[++i] : true;
    else args._.push(argv[i]);
  }
  return args;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = parseArgs(process.argv.slice(2));
  const manifestPath = args._[0];
  if (!manifestPath) { console.error("usage: node scripts/validate-manifest.mjs <manifest.json> [--report <report.md>]"); process.exit(2); }
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  const reportPath = args.report ?? (manifest.report?.path ? resolve(dirname(resolve(manifestPath)), manifest.report.path) : null);
  const reportText = reportPath && existsSync(reportPath) ? readFileSync(reportPath, "utf8") : null;
  if (reportPath && reportText === null) console.error(`warning: report ${reportPath} not found`);
  const result = validateManifest(manifest, { reportText });
  for (const w of result.warnings) console.error(`warning [${w.code}] ${w.message}`);
  if (!result.ok) {
    for (const e of result.errors) console.error(`error [${e.code}] ${e.message}`);
    console.error(`FAIL: ${result.errors.length} error(s)`);
    process.exit(1);
  }
  console.log(`PASS — ${result.disclaimer}`);
}
