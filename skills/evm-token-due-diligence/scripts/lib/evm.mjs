// Small, dependency-free EVM helpers: ABI encode/decode for the handful of
// shapes diligence needs, selectors, EIP-1967 slots, address hygiene, and URL
// credential redaction. Everything here is pure; RPC lives in rpc-pin.mjs.
import { keccak256Hex, hexToBytes, bytesToHex } from "./keccak.mjs";

export const ADDRESS_RE = /^0x[0-9a-fA-F]{40}$/;
export const HASH32_RE = /^0x[0-9a-fA-F]{64}$/;

export const EIP1967 = Object.freeze({
  implementation: "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc",
  admin: "0xb53127684a568b3173ae13b9f8a6016e243e63b6e8ee1178d6a717850b5d6103",
  beacon: "0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50",
});

// Implementation slots that predate EIP-1967 and are still deployed. Without
// them a UUPS-1822 or legacy OpenZeppelin proxy reads as "not a proxy".
export const PROXY_SLOTS = Object.freeze({
  eip1822: keccak256Hex("PROXIABLE"),
  zeppelinos: keccak256Hex("org.zeppelinos.proxy.implementation"),
});

// EIP-1167 minimal clone: the implementation is a PUSH20 inside fixed runtime
// bytecode, so no storage slot reveals it.
const EIP1167_RE = /^0x363d3d373d3d3d363d73([0-9a-f]{40})5af43d82803e903d91602b57fd5bf3$/;
export function eip1167Implementation(code) {
  if (typeof code !== "string") return null;
  const match = EIP1167_RE.exec(code.toLowerCase());
  return match ? `0x${match[1]}` : null;
}

// True when runtime code contains a DELEGATECALL (0xf4) opcode, skipping
// PUSH1..PUSH32 immediates. Appended metadata can still yield a false
// positive, so callers treat a hit as "unresolved", never as "proxy".
export function hasDelegatecall(code) {
  if (typeof code !== "string" || code.length <= 2) return false;
  const bytes = hexToBytes(code);
  for (let i = 0; i < bytes.length; i += 1) {
    const op = bytes[i];
    if (op === 0xf4) return true;
    if (op >= 0x60 && op <= 0x7f) i += op - 0x5f;
  }
  return false;
}

export const selector = (signature) => keccak256Hex(signature).slice(0, 10);

export const SELECTORS = Object.freeze({
  name: selector("name()"),
  symbol: selector("symbol()"),
  decimals: selector("decimals()"),
  totalSupply: selector("totalSupply()"),
  owner: selector("owner()"),
  implementation: selector("implementation()"),
});

export function normalizeAddress(value) {
  if (typeof value !== "string" || !ADDRESS_RE.test(value)) return null;
  return value.toLowerCase();
}

export const hexToBigInt = (hex) => (hex && hex !== "0x" ? BigInt(hex) : 0n);
export const hexToNumber = (hex) => Number(hexToBigInt(hex));
export const toHex = (n) => `0x${BigInt(n).toString(16)}`;

export function padWord(hex) { return hex.replace(/^0x/, "").padStart(64, "0"); }
export function encodeAddressWord(address) { return padWord(address.toLowerCase()); }
export function encodeUintWord(n) { return padWord(BigInt(n).toString(16)); }
export function encodeIntWord(n) {
  const v = BigInt(n);
  return padWord((v < 0n ? (1n << 256n) + v : v).toString(16));
}

// Tolerant string decode: proper ABI dynamic string, or a bytes32 that some
// old tokens return, or nothing usable. Never throws; returns null when the
// word cannot be read as text so the caller records "unresolved".
export function decodeAbiString(hex) {
  if (typeof hex !== "string" || !hex.startsWith("0x") || hex.length < 66) return null;
  const words = hex.slice(2);
  try {
    if (words.length === 64) {
      // bytes32 style: strip trailing zero bytes
      const bytes = hexToBytes(`0x${words}`);
      let end = bytes.length; while (end > 0 && bytes[end - 1] === 0) end -= 1;
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, end));
    }
    const offset = Number(BigInt(`0x${words.slice(0, 64)}`)) * 2;
    const length = Number(BigInt(`0x${words.slice(offset, offset + 64)}`));
    const data = words.slice(offset + 64, offset + 64 + length * 2);
    if (data.length !== length * 2) return null;
    return new TextDecoder("utf-8", { fatal: true }).decode(hexToBytes(`0x${data}`));
  } catch {
    return null;
  }
}

export function decodeUint(hex) {
  if (typeof hex !== "string" || !/^0x[0-9a-fA-F]{64}$/.test(hex)) return null;
  return BigInt(hex);
}

export function wordToAddress(hex) {
  if (typeof hex !== "string" || !/^0x[0-9a-fA-F]{64}$/.test(hex)) return null;
  const address = `0x${hex.slice(-40)}`.toLowerCase();
  return /^0x0{40}$/.test(address) ? null : address;
}

// Uniswap v4: PoolId = keccak256(abi.encode(PoolKey)). currency0 < currency1
// is a protocol invariant; refuse to hash an unordered key rather than
// silently producing an id for a pool that cannot exist.
export function v4PoolId({ currency0, currency1, fee, tickSpacing, hooks }) {
  const c0 = normalizeAddress(currency0), c1 = normalizeAddress(currency1), h = normalizeAddress(hooks);
  if (!c0 || !c1 || !h) throw new TypeError("PoolKey currencies and hooks must be 20-byte addresses (native currency is the zero address)");
  if (BigInt(c0) >= BigInt(c1)) throw new RangeError("PoolKey requires currency0 < currency1");
  if (!Number.isInteger(fee) || fee < 0 || fee > 0xffffff) throw new RangeError("fee must fit uint24");
  if (!Number.isInteger(tickSpacing) || tickSpacing <= 0 || tickSpacing > 32767) throw new RangeError("tickSpacing must be a positive int24");
  const encoded = `0x${encodeAddressWord(c0)}${encodeAddressWord(c1)}${encodeUintWord(fee)}${encodeIntWord(tickSpacing)}${encodeAddressWord(h)}`;
  return { poolId: keccak256Hex(encoded), key: { currency0: c0, currency1: c1, fee, tickSpacing, hooks: h }, encoded };
}

// Strip userinfo and API-key-looking query parameters from an RPC URL before
// it is written into any artifact.
export function redactUrl(url) {
  try {
    const u = new URL(url);
    if (u.username || u.password) { u.username = "REDACTED"; u.password = ""; }
    for (const key of [...u.searchParams.keys()]) if (/key|token|secret|api|auth/i.test(key)) u.searchParams.set(key, "REDACTED");
    // Path-embedded keys (https://host/v3/<key>): keep the host and first path segment.
    const parts = u.pathname.split("/").filter(Boolean);
    if (parts.length >= 2 && /^[A-Za-z0-9_-]{20,}$/.test(parts[parts.length - 1])) parts[parts.length - 1] = "REDACTED";
    u.pathname = `/${parts.join("/")}`;
    return u.toString();
  } catch {
    return "REDACTED-INVALID-URL";
  }
}

export const codeHash = (code) => (typeof code === "string" && code !== "0x" ? keccak256Hex(code) : null);
export { bytesToHex, hexToBytes };
