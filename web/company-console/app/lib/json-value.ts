export type JsonPrimitive = string | number | boolean | null;

export type JsonValue = JsonPrimitive | JsonObject | JsonValue[];

/** JSON object after an I/O boundary has decoded its serialized payload. */
export type JsonObject = { [key: string]: JsonValue };

export function isJsonObject(value: JsonValue): value is JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isJsonString(value: JsonValue): value is string {
  return typeof value === "string";
}

export function isJsonNumber(value: JsonValue): value is number {
  return typeof value === "number";
}

/** Generic runtime predicates for values that have crossed an untyped boundary. */
export function isStringValue<T>(value: T): value is T & string {
  return typeof value === "string";
}

export function isNumberValue<T>(value: T): value is T & number {
  return typeof value === "number";
}

export function isBooleanValue<T>(value: T): value is T & boolean {
  return typeof value === "boolean";
}

export function isRecordValue<T>(value: T): value is T & JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Validate an unknown decoded value before handing it to a JSON-domain parser. */
export function isJsonValue<T>(value: T): value is T & JsonValue {
  if (value === null || isStringValue(value) || isNumberValue(value) || isBooleanValue(value)) {
    return true;
  }
  if (Array.isArray(value)) return value.every((item) => isJsonValue(item));
  if (!isRecordValue(value)) return false;
  return Object.values(value).every((item) => isJsonValue(item));
}
