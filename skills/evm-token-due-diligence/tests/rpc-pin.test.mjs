import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { buildTargetPacket, createRpc } from "../scripts/rpc-pin.mjs";
import { validateManifest } from "../scripts/validate-manifest.mjs";
import { SELECTORS, EIP1967, PROXY_SLOTS } from "../scripts/lib/evm.mjs";
import { keccak256Hex } from "../scripts/lib/keccak.mjs";

const TARGET = "0x1000000000000000000000000000000000000001";
const IMPL = "0x1000000000000000000000000000000000000002";
const CODE = "0x6080604052600080fd";
const IMPL_CODE = "0x60806040526001600055";
const word = (hex) => "0x" + hex.replace(/^0x/, "").padStart(64, "0");
const abiString = (s) => { const h = Buffer.from(s, "utf8").toString("hex"); return "0x" + "20".padStart(64, "0") + s.length.toString(16).padStart(64, "0") + h.padEnd(Math.ceil(h.length / 64) * 64, "0"); };

const BEACON = "0x1000000000000000000000000000000000000003";
const ADMIN = "0x1000000000000000000000000000000000000004";
const BEACON_CODE = "0x6080604052348015600f57600080fd";
// An EIP-1167 minimal clone pointing at IMPL: the implementation lives in the bytecode, not storage.
const CLONE_CODE = "0x363d3d373d3d3d363d73" + IMPL.slice(2) + "5af43d82803e903d91602b57fd5bf3";
// A hand-rolled proxy that SLOADs its implementation from slot 0 and DELEGATECALLs it.
const SLOT0_PROXY_CODE = "0x366000600037600060003660006000545af400";

// A tiny JSON-RPC server that answers like a chain-4663 node for one synthetic
// proxy token. `hang` makes a method never answer, to exercise timeouts.
// `storage` (slot -> address) replaces the default EIP-1967 implementation slot.
function mockNode({ chainId = 4663, hang = new Set(), proxy = true, targetCode = CODE, storage = null } = {}) {
  const header = { number: "0xbc614e", hash: "0x" + "ab".repeat(32), parentHash: "0x" + "cd".repeat(32), timestamp: "0x695735a5" };
  const slots = storage ?? (proxy ? { [EIP1967.implementation]: IMPL } : {});
  const answer = (req) => {
    const { method, params } = req;
    if (hang.has(method)) return null;
    switch (method) {
      case "eth_chainId": return "0x" + chainId.toString(16);
      case "eth_getBlockByNumber": return header;
      case "eth_getCode": return params[0] === TARGET ? targetCode : params[0] === IMPL ? IMPL_CODE : params[0] === BEACON ? BEACON_CODE : "0x";
      case "eth_getStorageAt":
        if (params[0] === TARGET && slots[params[1]]) return word(slots[params[1]]);
        return word("0");
      case "eth_call": {
        const data = params[0].data;
        if (params[0].to === BEACON) return data === SELECTORS.implementation ? word(IMPL) : "0x";
        if (data === SELECTORS.name) return abiString("Synthetic Proxy Token");
        if (data === SELECTORS.symbol) return abiString("SYP");
        if (data === SELECTORS.decimals) return word("12");
        if (data === SELECTORS.totalSupply) return word("d3c21bcecceda1000000");
        return "0x";
      }
      default: return { __error: { code: -32601, message: "method not found" } };
    }
  };
  const server = createServer((req, res) => {
    let body = ""; req.on("data", (c) => { body += c; }); req.on("end", () => {
      const payload = JSON.parse(body);
      const items = Array.isArray(payload) ? payload : [payload];
      const replies = [];
      for (const item of items) {
        const result = answer(item);
        if (result === null) return; // hang: never respond
        replies.push(result?.__error ? { jsonrpc: "2.0", id: item.id, error: result.__error } : { jsonrpc: "2.0", id: item.id, result });
      }
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify(Array.isArray(payload) ? replies : replies[0]));
    });
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve({ url: `http://127.0.0.1:${server.address().port}/v3/thisisafakekeythatmustberedacted00`, close: () => server.close() })));
}

test("packet: chain id from RPC, pin from header, proxy resolved, metadata typed, validator passes", async () => {
  const node = await mockNode();
  try {
    const packet = await buildTargetPacket({ rpcUrl: node.url, address: TARGET.toUpperCase().replace("0X", "0x"), chainId: 4663, now: () => new Date("2026-01-03T00:00:00Z") });
    assert.equal(packet.observed.chain_id, 4663);
    assert.equal(packet.observed.chain_id_source, "eth_chainId");
    assert.equal(packet.requested.address, TARGET, "address is normalised to lowercase");
    assert.equal(packet.pins[0].block_number, 12345678);
    assert.equal(packet.pins[0].timestamp_utc, "2026-01-02T03:04:05Z");
    assert.equal(packet.pins[0].rpc.url_redacted, node.url.replace(/\/v3\/.*$/, "/v3/REDACTED"), "api key never lands in the artifact");
    assert.equal(packet.runtime.status, "has-code");
    assert.equal(packet.runtime.code_hash, keccak256Hex(CODE));
    assert.equal(packet.runtime.is_proxy, true);
    assert.equal(packet.runtime.implementation, IMPL);
    assert.equal(packet.scope[0].role, "target");
    assert.equal(packet.scope[0].code_hash, keccak256Hex(CODE));
    assert.equal(packet.scope[1].role, "implementation");
    assert.equal(packet.scope[1].code_hash, keccak256Hex(IMPL_CODE));
    assert.deepEqual(packet.metadata.symbol, { value: "SYP", status: "resolved" });
    assert.deepEqual(packet.metadata.decimals, { value: 18, status: "resolved" });
    assert.equal(packet.metadata.total_supply.value, "1000000000000000000000000");
    assert.deepEqual(packet.coverage_limitations, []);
    const result = validateManifest(packet, { now: () => Date.parse("2026-02-01T00:00:00Z") });
    assert.deepEqual(result.errors, []);
  } finally { node.close(); }
});

async function packetFor(options) {
  const node = await mockNode(options);
  try {
    const packet = await buildTargetPacket({ rpcUrl: node.url, address: TARGET, chainId: 4663 });
    assert.deepEqual(validateManifest(packet).errors, [], "packet stays internally consistent");
    return packet;
  } finally { node.close(); }
}

test("packet: an EIP-1822 (UUPS PROXIABLE slot) proxy is a proxy, not 'none'", async () => {
  const packet = await packetFor({ storage: { [PROXY_SLOTS.eip1822]: IMPL } });
  assert.equal(packet.runtime.is_proxy, true);
  assert.equal(packet.runtime.proxy_kind, "eip1822");
  assert.equal(packet.runtime.implementation, IMPL);
  assert.equal(packet.scope.find((e) => e.role === "implementation")?.code_hash, keccak256Hex(IMPL_CODE));
});

test("packet: a legacy OpenZeppelin (zeppelinos slot) proxy is a proxy, not 'none'", async () => {
  const packet = await packetFor({ storage: { [PROXY_SLOTS.zeppelinos]: IMPL } });
  assert.equal(packet.runtime.proxy_kind, "zeppelinos");
  assert.equal(packet.runtime.implementation, IMPL);
});

test("packet: an EIP-1167 minimal clone resolves its implementation from bytecode", async () => {
  const packet = await packetFor({ proxy: false, targetCode: CLONE_CODE });
  assert.equal(packet.runtime.is_proxy, true);
  assert.equal(packet.runtime.proxy_kind, "eip1167");
  assert.equal(packet.runtime.implementation, IMPL);
  assert.equal(packet.scope.find((e) => e.role === "implementation")?.runtime_status, "has-code");
});

test("packet: a delegating contract with no known proxy slot is 'unknown', never 'none'", async () => {
  const packet = await packetFor({ storage: { [word("0")]: IMPL }, targetCode: SLOT0_PROXY_CODE });
  assert.equal(packet.runtime.is_proxy, null, "upgradeability is unresolved, not denied");
  assert.equal(packet.runtime.proxy_kind, "unknown");
  assert.ok(packet.coverage_limitations.some((l) => /DELEGATECALL/.test(l.what)), JSON.stringify(packet.coverage_limitations));
});

test("packet: a contract that never delegates stays 'none'", async () => {
  const packet = await packetFor({ proxy: false, targetCode: "0x63f4f4f4f400" });
  assert.equal(packet.runtime.is_proxy, false, "0xf4 inside PUSH data is not a DELEGATECALL");
  assert.equal(packet.runtime.proxy_kind, "none");
});

test("packet: a beacon proxy follows the beacon to the implementation that runs", async () => {
  const packet = await packetFor({ storage: { [EIP1967.beacon]: BEACON } });
  assert.equal(packet.runtime.proxy_kind, "beacon");
  assert.equal(packet.runtime.beacon, BEACON);
  assert.equal(packet.runtime.implementation, IMPL);
  const beacon = packet.scope.find((e) => e.role === "beacon");
  assert.equal(beacon.runtime_status, "has-code");
  assert.equal(beacon.code_hash, keccak256Hex(BEACON_CODE));
  const impl = packet.scope.find((e) => e.role === "implementation");
  assert.equal(impl.address, IMPL);
  assert.equal(impl.provenance, "rpc-call");
});

test("packet: the proxy admin's account type is resolved, so a single-key upgrader is visible", async () => {
  const packet = await packetFor({ storage: { [EIP1967.implementation]: IMPL, [EIP1967.admin]: ADMIN } });
  assert.equal(packet.runtime.admin, ADMIN);
  assert.equal(packet.scope.find((e) => e.role === "admin")?.runtime_status, "eoa");
});

test("packet: a wrong-chain RPC is recorded, and the validator rejects the mismatch", async () => {
  const node = await mockNode({ chainId: 1 });
  try {
    const packet = await buildTargetPacket({ rpcUrl: node.url, address: TARGET, chainId: 4663 });
    assert.equal(packet.observed.chain_id, 1);
    assert.equal(packet.requested.chain_id, 4663);
    assert.ok(validateManifest(packet).errors.some((e) => e.code === "chain-mismatch"));
  } finally { node.close(); }
});

test("packet: a hanging batch is a coverage limitation, metadata stays unresolved, nothing is invented", async () => {
  const node = await mockNode({ hang: new Set(["eth_getCode"]) });
  try {
    const rpc = createRpc(node.url, { timeoutMs: 200 });
    const packet = await buildTargetPacket({ rpcUrl: node.url, address: TARGET, chainId: 4663, rpc });
    assert.ok(packet.coverage_limitations.length >= 1);
    assert.ok(packet.coverage_limitations.every((l) => /timeout/.test(l.error)), JSON.stringify(packet.coverage_limitations));
    assert.equal(packet.runtime.status, "unknown");
    assert.equal(packet.metadata.symbol.status, "unresolved");
    assert.equal(packet.metadata.symbol.value, null);
    assert.equal(packet.findings.length, 0, "a coverage limitation is not a finding");
    assert.equal(validateManifest(packet).ok, true, "a packet with declared limitations is still internally consistent");
  } finally { node.close(); }
});

test("rpc client refuses anything that is not a read", async () => {
  const rpc = createRpc("http://127.0.0.1:1/");
  await assert.rejects(() => rpc.call("eth_sendRawTransaction", ["0x"]), /refusing non-read method/);
  await assert.rejects(() => rpc.batch([{ method: "eth_sendTransaction", params: [] }]), /refusing non-read method/);
});
