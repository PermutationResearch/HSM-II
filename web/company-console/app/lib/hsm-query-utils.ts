import { asObject } from "./runtime-contract";
import { isStringValue, type JsonObject } from "./json-value";

export async function readJsonObject(response: Response): Promise<JsonObject> {
  const raw = await response.json().catch(() => ({}));
  return asObject(raw) ?? {};
}

export function getErrorMessage(object: JsonObject, fallback: string): string {
  return isStringValue(object.error) && object.error.trim() ? object.error : fallback;
}
