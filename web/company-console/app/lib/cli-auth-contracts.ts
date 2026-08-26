import {
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

type JsonBodySource = {
  json(): Promise<JsonValue>;
};

export type CliCompanyOption = {
  id: string;
  slug: string;
  display_name: string;
};

export async function readJsonObjectBody(source: JsonBodySource): Promise<JsonObject | null> {
  const value = await source.json().catch(() => null);
  return isRecordValue(value) ? value : null;
}

export function jsonString(value: JsonValue | undefined): string | undefined {
  return isStringValue(value) ? value : undefined;
}

export function jsonStringList(value: JsonValue | undefined): string[] {
  return Array.isArray(value) ? value.filter(isStringValue) : [];
}

export function cliCompanyOptions(body: JsonObject | null): CliCompanyOption[] {
  if (!Array.isArray(body?.companies)) return [];
  return body.companies.flatMap((candidate) => {
    if (!isRecordValue(candidate)) return [];
    const id = jsonString(candidate.id);
    const slug = jsonString(candidate.slug);
    const displayName = jsonString(candidate.display_name);
    return id && slug && displayName
      ? [{ id, slug, display_name: displayName }]
      : [];
  });
}
