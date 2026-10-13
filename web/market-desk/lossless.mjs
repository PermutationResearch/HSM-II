// Exact uint256 handling. ERC-20 values are uint256; JavaScript Number is exact
// only through 2^53-1, so an 18-decimal token with more than ~9e15 base units
// rounds silently. Verified on this codebase: 123456789012345678 whole tokens
// came back as ...680. Storage and identity use decimal TEXT; Number is offered
// only as an explicitly labelled approximation for display and float math.

const HEX = /^0x[0-9a-f]*$/i;
const DEC = /^[0-9]+$/;

export function toBigInt(value, label = "value") {
  if (typeof value === "bigint") { if (value < 0n) throw new RangeError(`${label} must be non-negative`); return value; }
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || value < 0) throw new RangeError(`${label} must be a non-negative safe integer when given as a Number`);
    return BigInt(value);
  }
  if (typeof value === "string") {
    const text = value.trim();
    if (HEX.test(text)) return text.length > 2 ? BigInt(text) : 0n;
    if (DEC.test(text)) return BigInt(text);
  }
  throw new TypeError(`${label} must be a hex string, decimal string, bigint, or safe integer`);
}

// Exact decimal text: integer part, then the fractional part with trailing
// zeros trimmed. "0" when the value is zero; never scientific notation.
export function toDecimalText(units, decimals) {
  const raw = toBigInt(units, "units");
  const places = Number(decimals);
  if (!Number.isInteger(places) || places < 0 || places > 77) throw new RangeError("decimals must be an integer in 0..77");
  if (places === 0) return raw.toString();
  const divisor = 10n ** BigInt(places);
  const whole = raw / divisor;
  const fraction = (raw % divisor).toString().padStart(places, "0").replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : whole.toString();
}

// The full record a row should carry: exact raw units, exact scaled text, and
// a labelled lossy approximation. `exact` is false only when `approx` cannot
// represent the value, so callers can surface it.
export function scaleUnits(units, decimals) {
  const raw = toBigInt(units, "units");
  const text = toDecimalText(raw, decimals);
  const approx = Number(text);
  const exact = raw <= BigInt(Number.MAX_SAFE_INTEGER) && Number.isFinite(approx);
  return { raw: raw.toString(), decimals: Number(decimals), text, approx, exact };
}

// Compare two exact decimal texts without going through Number.
export function compareDecimalText(a, b) {
  const [ai, af = ""] = String(a).split("."), [bi, bf = ""] = String(b).split(".");
  const width = Math.max(af.length, bf.length);
  const A = BigInt(ai + af.padEnd(width, "0")), B = BigInt(bi + bf.padEnd(width, "0"));
  return A < B ? -1 : A > B ? 1 : 0;
}
