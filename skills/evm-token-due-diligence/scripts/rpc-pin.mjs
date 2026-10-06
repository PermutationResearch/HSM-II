#!/usr/bin/env node
// Build a target packet for one exact (chain, address) at one pinned block
// using raw JSON-RPC reads only. Produces a manifest skeleton the validator
// accepts (mode "packet"), with every failure recorded as a coverage
// limitation rather than a token finding. Read methods only; there is no code
// path that signs or broadcasts.
//
//   node scripts/rpc-pin.mjs --rpc <url> --address 0x... [--chain-id N] [--block latest|N] [--out packet.json]
//
import { writeFileSync } from "node:fs";
import {
  SELECTORS, EIP1967, PROXY_SLOTS, eip1167Implementation, hasDelegatecall, normalizeAddress, decodeAbiString, decodeUint, wordToAddress,
  hexToNumber, toHex, redactUrl, codeHash,
} from "./lib/evm.mjs";

const READ_METHODS = new Set(["eth_chainId", "eth_blockNumber", "eth_getBlockByNumber", "eth_getBlockByHash", "eth_getCode", "eth_call", "eth_getStorageAt", "eth_getBalance", "eth_getLogs", "eth_getTransactionByHash", "eth_getTransactionReceipt"]);

export function createRpc(url, { timeoutMs = 15_000, fetchImpl = globalThis.fetch } = {}) {
  let nextId = 1;
  async function send(payload) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      const response = await fetchImpl(url, { method: "POST", headers: { "content-type": "application/json", "user-agent": "evm-token-due-diligence/1.0 (+read-only json-rpc)" }, body: JSON.stringify(payload), signal: controller.signal });
      if (!response.ok) throw new Error(`http ${response.status}`);
      return await response.json();
    } finally {
      clearTimeout(timer);
    }
  }
  return {
    async call(method, params) {
      if (!READ_METHODS.has(method)) throw new Error(`refusing non-read method ${method}`);
      const body = await send({ jsonrpc: "2.0", id: nextId++, method, params });
      if (body.error) throw new Error(`rpc ${method}: ${body.error.code} ${body.error.message}`);
      return body.result;
    },
    // Batch of independent reads; per-item errors come back as {error}, never throw the whole batch.
    async batch(calls) {
      for (const { method } of calls) if (!READ_METHODS.has(method)) throw new Error(`refusing non-read method ${method}`);
      const payload = calls.map(({ method, params }) => ({ jsonrpc: "2.0", id: nextId++, method, params }));
      let body;
      try { body = await send(payload); } catch (error) { return calls.map(() => ({ error: error.name === "AbortError" ? "timeout" : error.message })); }
      const byId = new Map((Array.isArray(body) ? body : [body]).map((item) => [item.id, item]));
      return payload.map((item) => {
        const reply = byId.get(item.id);
        if (!reply) return { error: "missing reply" };
        if (reply.error) return { error: `${reply.error.code} ${reply.error.message}` };
        return { result: reply.result };
      });
    },
  };
}

const meta = (value, status, note = null) => (note ? { value, status, note } : { value, status });

export async function buildTargetPacket({ rpcUrl, address, chainId = null, block = "latest", rpc = createRpc(rpcUrl), now = () => new Date() }) {
  const target = normalizeAddress(address);
  if (!target) throw new Error(`malformed address: ${address}`);
  const limitations = [];
  const limit = (what, error) => limitations.push({ what, error: String(error?.message ?? error) });

  let observedChainId = null;
  try { observedChainId = hexToNumber(await rpc.call("eth_chainId", [])); } catch (error) { limit("eth_chainId", error); }
  const requestedChainId = chainId ?? observedChainId;

  let header = null;
  try {
    header = await rpc.call("eth_getBlockByNumber", [block === "latest" ? "latest" : toHex(block), false]);
  } catch (error) { limit("eth_getBlockByNumber", error); }
  const blockTag = header ? header.number : "latest";

  const reads = [
    { key: "code", method: "eth_getCode", params: [target, blockTag] },
    { key: "name", method: "eth_call", params: [{ to: target, data: SELECTORS.name }, blockTag] },
    { key: "symbol", method: "eth_call", params: [{ to: target, data: SELECTORS.symbol }, blockTag] },
    { key: "decimals", method: "eth_call", params: [{ to: target, data: SELECTORS.decimals }, blockTag] },
    { key: "totalSupply", method: "eth_call", params: [{ to: target, data: SELECTORS.totalSupply }, blockTag] },
    { key: "slot_implementation", method: "eth_getStorageAt", params: [target, EIP1967.implementation, blockTag] },
    { key: "slot_admin", method: "eth_getStorageAt", params: [target, EIP1967.admin, blockTag] },
    { key: "slot_beacon", method: "eth_getStorageAt", params: [target, EIP1967.beacon, blockTag] },
    { key: "slot_eip1822", method: "eth_getStorageAt", params: [target, PROXY_SLOTS.eip1822, blockTag] },
    { key: "slot_zeppelinos", method: "eth_getStorageAt", params: [target, PROXY_SLOTS.zeppelinos, blockTag] },
  ];
  const replies = await rpc.batch(reads);
  const got = {};
  reads.forEach((read, i) => { if (replies[i].error) limit(`${read.method}:${read.key}`, replies[i].error); else got[read.key] = replies[i].result; });

  const code = got.code ?? null;
  const runtime = {
    status: code === null ? "unknown" : code === "0x" ? "eoa" : "has-code",
    code_hash: codeHash(code),
    code_size_bytes: code && code !== "0x" ? (code.length - 2) / 2 : 0,
    is_proxy: false,
    proxy_kind: "none",
    implementation: null,
    admin: null,
    beacon: null,
  };
  const runtimeOf = async (address, what) => {
    let addressCode = null;
    try { addressCode = await rpc.call("eth_getCode", [address, blockTag]); } catch (error) { limit(`eth_getCode:${what}`, error); }
    return { runtime_status: addressCode === null ? "unknown" : addressCode === "0x" ? "eoa" : "has-code", code_hash: codeHash(addressCode) };
  };

  // Most specific evidence first. A slot or clone pattern names the
  // implementation; a bare DELEGATECALL only says the code can run elsewhere.
  const beacon = wordToAddress(got.slot_beacon ?? "");
  const admin = wordToAddress(got.slot_admin ?? "");
  const slotHits = [
    ["eip1967", wordToAddress(got.slot_implementation ?? ""), "eip1967-slot"],
    ["eip1822", wordToAddress(got.slot_eip1822 ?? ""), "rpc-storage"],
    ["zeppelinos", wordToAddress(got.slot_zeppelinos ?? ""), "rpc-storage"],
  ];
  let impl = null;
  let implProvenance = null;
  const slotHit = slotHits.find(([, address]) => address);
  if (slotHit) {
    [runtime.proxy_kind, impl, implProvenance] = slotHit;
    runtime.is_proxy = true;
  } else if (beacon) {
    runtime.is_proxy = true;
    runtime.proxy_kind = "beacon";
    try {
      impl = wordToAddress(await rpc.call("eth_call", [{ to: beacon, data: SELECTORS.implementation }, blockTag]));
      if (impl) implProvenance = "rpc-call";
      else limit("eth_call:beacon.implementation", "beacon returned no address");
    } catch (error) { limit("eth_call:beacon.implementation", error); }
  } else if (eip1167Implementation(code)) {
    runtime.is_proxy = true;
    runtime.proxy_kind = "eip1167";
    impl = eip1167Implementation(code);
    implProvenance = "derived";
  } else if (hasDelegatecall(code)) {
    runtime.is_proxy = null;
    runtime.proxy_kind = "unknown";
    limit("runtime:DELEGATECALL", "target code contains DELEGATECALL but no known proxy slot or clone pattern; implementation and upgrade authority unresolved");
  }
  // "none" is a claim that every detection read succeeded and found nothing.
  const proxyReadFailed = code === null || ["slot_implementation", "slot_beacon", "slot_eip1822", "slot_zeppelinos"].some((key) => !(key in got));
  if (runtime.proxy_kind === "none" && proxyReadFailed) {
    runtime.is_proxy = null;
    runtime.proxy_kind = "unknown";
  }
  runtime.implementation = impl;
  runtime.beacon = beacon;
  runtime.admin = admin;

  const scope = [{
    address: target,
    chain_id: requestedChainId,
    role: "target",
    provenance: "user-supplied",
    runtime_status: runtime.status,
    code_hash: runtime.code_hash,
  }];
  if (impl) scope.push({ address: impl, chain_id: requestedChainId, role: "implementation", provenance: implProvenance, ...(await runtimeOf(impl, "implementation")) });
  // Whether the upgrade key is an EOA, a multisig, or a timelock is the material fact.
  if (admin) scope.push({ address: admin, chain_id: requestedChainId, role: "admin", provenance: "eip1967-slot", ...(await runtimeOf(admin, "admin")) });
  if (beacon) scope.push({ address: beacon, chain_id: requestedChainId, role: "beacon", provenance: "eip1967-slot", ...(await runtimeOf(beacon, "beacon")) });

  const text = (key) => {
    if (!(key in got)) return meta(null, "unresolved", "call failed; see coverage_limitations");
    const value = decodeAbiString(got[key]);
    return value === null || value === "" ? meta(null, "nonstandard", `raw return ${got[key].slice(0, 20)}…`) : meta(value, "resolved");
  };
  const decimalsRaw = "decimals" in got ? decodeUint(got.decimals) : null;
  const supplyRaw = "totalSupply" in got ? decodeUint(got.totalSupply) : null;
  const metadata = {
    name: text("name"),
    symbol: text("symbol"),
    decimals: !("decimals" in got) ? meta(null, "unresolved", "call failed") : decimalsRaw === null || decimalsRaw > 255n ? meta(null, "nonstandard", `raw return ${got.decimals}`) : meta(Number(decimalsRaw), "resolved"),
    total_supply: !("totalSupply" in got) ? meta(null, "unresolved", "call failed") : supplyRaw === null ? meta(null, "nonstandard", `raw return ${got.totalSupply}`) : meta(supplyRaw.toString(), "resolved"),
  };

  const pins = header ? [{
    chain_id: requestedChainId,
    role: "primary",
    block_number: hexToNumber(header.number),
    block_hash: header.hash,
    timestamp_utc: new Date(hexToNumber(header.timestamp) * 1000).toISOString().replace(/\.\d{3}Z$/, "Z"),
    header: { number: header.number, hash: header.hash, parentHash: header.parentHash, timestamp: header.timestamp },
    rpc: { url_redacted: redactUrl(rpcUrl), method: "eth_getBlockByNumber", params: [block === "latest" ? "latest" : toHex(block), false] },
  }] : [];

  return {
    schema: "evm-token-dd/manifest/v1",
    mode: "packet",
    generated_at_utc: now().toISOString().replace(/\.\d{3}Z$/, "Z"),
    requested: { chain_id: requestedChainId, address: target },
    observed: { chain_id: observedChainId, chain_id_source: observedChainId === null ? "unavailable" : "eth_chainId", address: target },
    metadata,
    pins,
    runtime,
    scope,
    checks: [],
    findings: [],
    summary: { passed: [] },
    declarations: { no_real_signing: true, no_broadcast: true, fork: { used: false } },
    coverage_limitations: limitations,
    report: null,
  };
}

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i];
    if (key.startsWith("--")) { args[key.slice(2)] = argv[i + 1] && !argv[i + 1].startsWith("--") ? argv[++i] : true; }
  }
  return args;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = parseArgs(process.argv.slice(2));
  if (!args.rpc || !args.address) {
    console.error("usage: node scripts/rpc-pin.mjs --rpc <url> --address 0x... [--chain-id N] [--block latest|N] [--out packet.json]");
    process.exit(2);
  }
  const packet = await buildTargetPacket({
    rpcUrl: args.rpc,
    address: args.address,
    chainId: args["chain-id"] ? Number(args["chain-id"]) : null,
    block: args.block && args.block !== "latest" ? Number(args.block) : "latest",
  });
  const text = JSON.stringify(packet, null, 2);
  if (args.out) { writeFileSync(args.out, text); console.error(`wrote ${args.out}`); } else console.log(text);
  if (packet.requested.chain_id !== null && packet.observed.chain_id !== null && packet.requested.chain_id !== packet.observed.chain_id) {
    console.error(`CHAIN MISMATCH: requested ${packet.requested.chain_id}, RPC answered ${packet.observed.chain_id}`);
    process.exit(3);
  }
  if (packet.coverage_limitations.length) console.error(`${packet.coverage_limitations.length} coverage limitation(s) recorded; they are not token findings`);
}
