// Exact decimal arithmetic over strings, backed by BigInt.
// JavaScript numbers are refused outright: a float that reaches this module
// has already lost the provider's exact value, so it must not look trusted.
const PATTERN = /^-?\d{1,40}(?:\.\d{1,40})?$/;

function parse(value) {
  if (typeof value !== 'string') throw new TypeError(`Decimal input must be a string, got ${typeof value}`);
  if (!PATTERN.test(value)) throw new RangeError(`Not a plain decimal: ${value.slice(0, 60)}`);
  const negative = value.startsWith('-');
  const [whole, fraction = ''] = (negative ? value.slice(1) : value).split('.');
  const units = BigInt(whole + fraction);
  return { units: negative ? -units : units, scale: fraction.length };
}

function format(units, scale) {
  const negative = units < 0n;
  const digits = (negative ? -units : units).toString().padStart(scale + 1, '0');
  const whole = digits.slice(0, digits.length - scale);
  const fraction = scale ? `.${digits.slice(-scale)}` : '';
  return `${negative && units !== 0n ? '-' : ''}${whole}${fraction}`;
}

const align = (a, b) => {
  const scale = Math.max(a.scale, b.scale);
  return [a.units * 10n ** BigInt(scale - a.scale), b.units * 10n ** BigInt(scale - b.scale), scale];
};

// Round numerator/denominator to an integer, with exact ties going to the even neighbour.
function divideHalfEven(numerator, denominator) {
  const negative = (numerator < 0n) !== (denominator < 0n);
  const n = numerator < 0n ? -numerator : numerator;
  const d = denominator < 0n ? -denominator : denominator;
  let quotient = n / d;
  const twice = (n % d) * 2n;
  if (twice > d || (twice === d && quotient % 2n === 1n)) quotient += 1n;
  return negative ? -quotient : quotient;
}

function checkScale(scale) {
  if (!Number.isInteger(scale) || scale < 0 || scale > 40) throw new RangeError('Scale must be an integer from 0 to 40');
  return scale;
}

export function add(left, right) {
  const [a, b, scale] = align(parse(left), parse(right));
  return format(a + b, scale);
}

export function sub(left, right) {
  const [a, b, scale] = align(parse(left), parse(right));
  return format(a - b, scale);
}

export function mul(left, right) {
  const a = parse(left), b = parse(right);
  return format(a.units * b.units, a.scale + b.scale);
}

export function div(left, right, scale) {
  checkScale(scale);
  const a = parse(left), b = parse(right);
  if (b.units === 0n) throw new RangeError('Division by zero');
  const numerator = a.units * 10n ** BigInt(scale + b.scale);
  const denominator = b.units * 10n ** BigInt(a.scale);
  return format(divideHalfEven(numerator, denominator), scale);
}

export function round(value, scale) {
  checkScale(scale);
  const a = parse(value);
  if (a.scale <= scale) return format(a.units * 10n ** BigInt(scale - a.scale), scale);
  return format(divideHalfEven(a.units, 10n ** BigInt(a.scale - scale)), scale);
}

export function compare(left, right) {
  const [a, b] = align(parse(left), parse(right));
  return a < b ? -1 : a > b ? 1 : 0;
}

export function isDecimal(value) {
  return typeof value === 'string' && PATTERN.test(value);
}
