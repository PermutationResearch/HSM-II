import { parse } from "./parse.js";

function comparePre(a, b) {
  if (a === b) return 0;
  if (!a) return 1;
  if (!b) return -1;
  const x = a.split(".");
  const y = b.split(".");
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    if (x[i] === y[i]) continue;
    const xn = /^\d+$/.test(x[i]);
    const yn = /^\d+$/.test(y[i]);
    if (xn && yn) return Number(x[i]) < Number(y[i]) ? -1 : 1;
    if (xn !== yn) return xn ? -1 : 1;
    return x[i] < y[i] ? -1 : 1;
  }
  return Math.sign(x.length - y.length);
}

export function compare(a, b) {
  const x = parse(a);
  const y = parse(b);
  for (const key of ["major", "minor", "patch"]) {
    if (x[key] !== y[key]) return x[key] < y[key] ? -1 : 1;
  }
  return comparePre(x.pre, y.pre);
}

export function satisfies(version, range) {
  const operator = /^[\^~]/.test(range) ? range[0] : "";
  const base = operator ? range.slice(1) : range;
  if (!operator) return compare(version, base) === 0;
  if (compare(version, base) < 0) return false;
  const v = parse(version);
  const b = parse(base);
  const same = (...keys) => keys.every((key) => v[key] === b[key]);
  if (v.pre && !(b.pre && same("major", "minor", "patch"))) return false;
  if (operator === "~") return same("major", "minor");
  if (b.major) return same("major");
  return b.minor ? same("major", "minor") : same("major", "minor", "patch");
}

export function best(versions, range) {
  return (
    versions
      .filter((v) => satisfies(v, range))
      .sort(compare)
      .at(-1) ?? null
  );
}
