#!/usr/bin/env node
// Read-only Solana evidence for the Company OS MCP registry. No wallet keys.
import readline from "node:readline";

const SCOPED_RPC_URLS = Object.entries(process.env).filter(([name, value]) =>
  /^COMPANY_[0-9A-F]{32}_MCP_SOLANA_RPC_URL$/.test(name) && value);
if (SCOPED_RPC_URLS.length > 1) {
  throw new Error("Solana MCP received more than one company RPC setting");
}
const RPC_URL = SCOPED_RPC_URLS[0]?.[1] || process.env.SOLANA_RPC_URL || "https://api.mainnet-beta.solana.com";
const TOKEN_PROGRAMS = [
  "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
  "TokenzQdBNbLqP5VEhdkAS6EPFqoULaLBKxJqF5tH3t",
];
const TRACKED_MINTS = {
  EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v: "USDC",
  Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB: "USDT",
};
const ADDRESS = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const SIGNATURE = /^[1-9A-HJ-NP-Za-km-z]{64,88}$/;
const MAX_LINES = 100;

const tools = [
  {
    name: "solana_wallet_balances",
    description: "Read public SOL, USDC, and USDT balances for one Solana address. On-chain snapshot only; no ownership or fiat settlement claim.",
    inputSchema: {
      type: "object", properties: { address: { type: "string" } },
      required: ["address"], additionalProperties: false,
    },
  },
  {
    name: "solana_recent_signatures",
    description: "Read recent public transaction signatures and confirmation status for one Solana address (up to 25).",
    inputSchema: {
      type: "object", properties: {
        address: { type: "string" }, limit: { type: "integer", minimum: 1, maximum: 25 },
      }, required: ["address"], additionalProperties: false,
    },
  },
  {
    name: "solana_transaction",
    description: "Read public status, slot, time, fee, and SOL balance changes for one Solana transaction signature.",
    inputSchema: {
      type: "object", properties: { signature: { type: "string" } },
      required: ["signature"], additionalProperties: false,
    },
  },
];

function respond(id, payload) {
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, ...payload })}\n`);
}

function requireString(value, pattern, label) {
  if (typeof value !== "string" || !pattern.test(value)) {
    throw new Error(`${label} must be a valid base58 ${label === "address" ? "Solana address" : "transaction signature"}`);
  }
  return value;
}

function safeLamports(value) {
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error("Solana RPC returned an unsafe lamport amount");
  }
  return value;
}

function solAmount(lamports) {
  const whole = Math.floor(lamports / 1_000_000_000);
  const fraction = String(lamports % 1_000_000_000).padStart(9, "0").replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : String(whole);
}

async function rpc(method, params) {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 15_000);
  try {
    const response = await fetch(RPC_URL, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
      signal: controller.signal,
    });
    if (!response.ok) throw new Error(`Solana RPC returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.error) throw new Error(`Solana RPC error ${body.error.code}: ${body.error.message}`);
    return body.result;
  } finally {
    clearTimeout(timeout);
  }
}

async function walletBalances(address) {
  const [balance, ...accounts] = await Promise.all([
    rpc("getBalance", [address, { commitment: "confirmed" }]),
    ...TOKEN_PROGRAMS.map((programId) => rpc("getTokenAccountsByOwner", [
      address, { programId }, { encoding: "jsonParsed", commitment: "confirmed" },
    ])),
  ]);
  const tokens = [];
  const lamports = safeLamports(balance.value);
  for (const result of accounts) {
    for (const account of result.value || []) {
      const info = account.account?.data?.parsed?.info;
      const symbol = TRACKED_MINTS[info?.mint];
      if (!symbol) continue;
      tokens.push({
        symbol, mint: info.mint, account: account.pubkey,
        slot: result.context?.slot ?? null,
        amount: info.tokenAmount?.uiAmountString ?? null,
        rawAmount: info.tokenAmount?.amount ?? null,
        decimals: info.tokenAmount?.decimals ?? null,
      });
    }
  }
  return {
    address, commitment: "confirmed",
    sol: { slot: balance.context?.slot ?? null, lamports, amount: solAmount(lamports) },
    tokens,
  };
}

async function transaction(signature) {
  const result = await rpc("getTransaction", [signature, {
    encoding: "jsonParsed", commitment: "confirmed", maxSupportedTransactionVersion: 0,
  }]);
  if (!result) return { signature, found: false };
  const keys = result.transaction?.message?.accountKeys || [];
  const changes = !result.meta ? [] : keys.slice(0, MAX_LINES).map((key, index) => {
    const before = safeLamports(result.meta?.preBalances?.[index]);
    const after = safeLamports(result.meta?.postBalances?.[index]);
    return { address: typeof key === "string" ? key : key.pubkey, lamports: after - before };
  }).filter((change) => change.lamports !== 0);
  return {
    signature, found: true, slot: result.slot, blockTime: result.blockTime,
    status: !result.meta ? "unknown" : result.meta.err === null ? "confirmed" : "failed",
    error: result.meta?.err ?? null, feeLamports: result.meta?.fee ?? null,
    solBalanceChanges: changes,
    balanceChangesTruncated: keys.length > MAX_LINES,
  };
}

async function callTool(name, args) {
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    throw new Error("arguments must be an object");
  }
  if (name === "solana_wallet_balances") {
    return walletBalances(requireString(args.address, ADDRESS, "address"));
  }
  if (name === "solana_recent_signatures") {
    const address = requireString(args.address, ADDRESS, "address");
    const limit = args.limit ?? 10;
    if (!Number.isInteger(limit) || limit < 1 || limit > 25) {
      throw new Error("limit must be an integer from 1 to 25");
    }
    return { address, signatures: await rpc("getSignaturesForAddress", [
      address, { limit, commitment: "confirmed" },
    ]) };
  }
  if (name === "solana_transaction") {
    return transaction(requireString(args.signature, SIGNATURE, "signature"));
  }
  throw new Error(`unknown tool: ${name}`);
}

const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
lines.on("line", async (line) => {
  let request;
  try { request = JSON.parse(line); } catch { return; }
  if (request.id === undefined) return;
  if (request.method === "initialize") {
    respond(request.id, { result: {
      protocolVersion: request.params?.protocolVersion || "2025-06-18",
      capabilities: { tools: {} },
      serverInfo: { name: "company-os-solana-readonly", version: "0.1.0" },
    } });
  } else if (request.method === "tools/list") {
    respond(request.id, { result: { tools } });
  } else if (request.method === "tools/call") {
    try {
      const result = await callTool(request.params?.name, request.params?.arguments);
      respond(request.id, { result: {
        content: [{ type: "text", text: JSON.stringify(result) }], isError: false,
      } });
    } catch (error) {
      respond(request.id, { result: {
        content: [{ type: "text", text: String(error.message || error) }], isError: true,
      } });
    }
  } else {
    respond(request.id, { error: { code: -32601, message: "Method not found" } });
  }
});
