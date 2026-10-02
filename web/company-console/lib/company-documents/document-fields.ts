/**
 * Field readers shared by the company document models. Inputs arrive as
 * decoded JSON; every reader returns a typed value or `null`, never a guess.
 */
import { isJsonNumber, isJsonObject, isJsonString } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export interface BilingualText {
  fr: string;
  en: string;
}

/** A document request or profile that cannot be rendered as supplied. */
export class CompanyDocumentError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "CompanyDocumentError";
  }
}

export const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;

export type Field = JsonValue | undefined;

export const isObject = (value: Field): value is JsonObject => value !== undefined && isJsonObject(value);

export const record = (value: Field): JsonObject => (isObject(value) ? value : {});

export const list = (value: Field): JsonValue[] => (Array.isArray(value) ? value : []);

export const text = (value: Field): string | null => {
  if (value === undefined || !isJsonString(value)) return null;
  const trimmed = value.trim();
  return trimmed === "" ? null : trimmed;
};

export const num = (value: Field): number | null =>
  value !== undefined && isJsonNumber(value) && Number.isFinite(value) ? value : null;

export const bilingual = (source: JsonObject, key: string): BilingualText | null => {
  const fr = text(source[`${key}_fr`]);
  const en = text(source[`${key}_en`]);
  if (fr && en) return { en, fr };
  if (fr) return { en: fr, fr };
  if (en) return { en, fr: en };
  return null;
};

export const bilingualOr = (source: JsonObject, key: string, fallback: BilingualText): BilingualText =>
  bilingual(source, key) ?? fallback;
