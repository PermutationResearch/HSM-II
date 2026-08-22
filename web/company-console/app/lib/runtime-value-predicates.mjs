/**
 * Runtime predicates for the plain-JavaScript seams that receive decoded
 * provider or HTTP payloads. Keeping the boundary checks in one module makes
 * callers state the accepted value contract without repeating ad-hoc probes.
 */

const objectTag = Object.prototype.toString;

export function isStringValue(value) {
  return objectTag.call(value) === "[object String]";
}

export function isNumberValue(value) {
  return Number.isFinite(value);
}

export function isBooleanValue(value) {
  return value === true || value === false;
}

export function isRecordValue(value) {
  return objectTag.call(value) === "[object Object]";
}
