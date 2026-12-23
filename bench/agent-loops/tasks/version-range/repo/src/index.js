import { parse } from "./parse.js";

export function compare(a, b) {
  const x = parse(a);
  const y = parse(b);
  for (const key of ["major", "minor", "patch"]) {
    if (x[key] !== y[key]) return x[key] < y[key] ? -1 : 1;
  }
  if (x.pre === y.pre) return 0;
  if (!x.pre) return 1;
  if (!y.pre) return -1;
  return x.pre < y.pre ? -1 : 1;
}

export function satisfies(version, range) {
  const operator = /^[\^~]/.test(range) ? range[0] : "";
  const base = operator ? range.slice(1) : range;
  if (!operator) return compare(version, base) === 0;
  if (compare(version, base) < 0) return false;
  const v = parse(version);
  const b = parse(base);
  if (operator === "~") return v.major === b.major && v.minor === b.minor;
  return v.major === b.major;
}

export function best(versions, range) {
  return (
    versions
      .filter((v) => satisfies(v, range))
      .sort(compare)
      .at(-1) ?? null
  );
}
