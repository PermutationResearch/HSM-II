import { isJsonObject, isJsonString, type JsonValue } from "@/app/lib/json-value";

export const CODE_FONT_STORAGE_KEY = "hsm.code-font-preferences.v1";

export type CodeFontSurface = "terminal" | "source" | "diff";

export type CodeFontPreferences = {
  terminal: string;
  source: string;
  diff: string;
};

export const DEFAULT_CODE_FONT_PREFERENCES = {
  terminal: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
  source: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
  diff: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
} satisfies CodeFontPreferences;

const MAX_FONT_VALUE_LENGTH = 256;

function safeFontValue(value: JsonValue, fallback: string): string {
  if (!isJsonString(value)) return fallback;
  const trimmed = value.trim();
  return trimmed.length > 0 && trimmed.length <= MAX_FONT_VALUE_LENGTH && !/[{};]/.test(trimmed)
    ? trimmed
    : fallback;
}

export function parseCodeFontPreferences(value: JsonValue): CodeFontPreferences {
  if (!isJsonObject(value)) return DEFAULT_CODE_FONT_PREFERENCES;
  return {
    terminal: safeFontValue(value.terminal ?? null, DEFAULT_CODE_FONT_PREFERENCES.terminal),
    source: safeFontValue(value.source ?? null, DEFAULT_CODE_FONT_PREFERENCES.source),
    diff: safeFontValue(value.diff ?? null, DEFAULT_CODE_FONT_PREFERENCES.diff),
  };
}

export function readCodeFontPreferences(): CodeFontPreferences {
  const storage = globalThis.window?.localStorage;
  if (!storage) return DEFAULT_CODE_FONT_PREFERENCES;
  try {
    return parseCodeFontPreferences(JSON.parse(storage.getItem(CODE_FONT_STORAGE_KEY) ?? "{}"));
  } catch {
    return DEFAULT_CODE_FONT_PREFERENCES;
  }
}

export function applyCodeFontPreferences(preferences: CodeFontPreferences): void {
  const documentElement = globalThis.document?.documentElement;
  if (!documentElement) return;
  for (const surface of ["terminal", "source", "diff"] as const) {
    documentElement.style.setProperty(`--hsm-font-${surface}`, preferences[surface]);
  }
}

export function saveCodeFontPreferences(preferences: CodeFontPreferences): void {
  globalThis.window?.localStorage.setItem(CODE_FONT_STORAGE_KEY, JSON.stringify(preferences));
  applyCodeFontPreferences(preferences);
}
