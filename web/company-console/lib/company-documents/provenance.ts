/**
 * Source and profile digests printed on every generated company document
 * (pack policy `document-governance`: "record source and profile digests with
 * every generated document"). Digests cover canonical JSON — object keys
 * sorted — so re-serializing the same record yields the same digest.
 */
import { isJsonObject } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

export interface DocumentProvenance {
  profileDigest: string;
  sourceDigest: string;
}

export const canonicalJson = (value: JsonValue): string => {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value !== null && isJsonObject(value)) {
    const entries = Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`);
    return `{${entries.join(",")}}`;
  }
  return JSON.stringify(value);
};

export const sha256Digest = async (value: JsonValue): Promise<string> => {
  const bytes = new TextEncoder().encode(canonicalJson(value));
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return `sha256:${Array.from(hash, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
};

export const documentProvenance = async (profile: JsonValue, source: JsonValue): Promise<DocumentProvenance> => ({
  profileDigest: await sha256Digest(profile),
  sourceDigest: await sha256Digest(source),
});

/** First 12 hex characters — enough to match a record, short enough to print. */
export const shortDigest = (digest: string): string => digest.slice(0, "sha256:".length + 12);
