export const CODE_FONT_STORAGE_KEY = "hsm.code-font-preferences.v1";

export type CodeFontSurface = "terminal" | "source" | "diff";

export type CodeFontPreferences = Record<CodeFontSurface, string>;

export const DEFAULT_CODE_FONT_PREFERENCES: CodeFontPreferences = {
  terminal: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
  source: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
  diff: "var(--font-geist-mono, 'Geist Mono'), ui-monospace, monospace",
};

const MAX_FONT_VALUE_LENGTH = 256;

function safeFontValue(value: unknown, fallback: string): string {
  if (typeof value !== "string") return fallback;
  const trimmed = value.trim();
  return trimmed.length > 0 && trimmed.length <= MAX_FONT_VALUE_LENGTH && !/[{};]/.test(trimmed)
    ? trimmed
    : fallback;
}

export function parseCodeFontPreferences(value: unknown): CodeFontPreferences {
  const record = value && typeof value === "object" ? value as Record<string, unknown> : {};
  return {
    terminal: safeFontValue(record.terminal, DEFAULT_CODE_FONT_PREFERENCES.terminal),
    source: safeFontValue(record.source, DEFAULT_CODE_FONT_PREFERENCES.source),
    diff: safeFontValue(record.diff, DEFAULT_CODE_FONT_PREFERENCES.diff),
  };
}

export function readCodeFontPreferences(): CodeFontPreferences {
  if (typeof window === "undefined") return DEFAULT_CODE_FONT_PREFERENCES;
  try {
    return parseCodeFontPreferences(JSON.parse(window.localStorage.getItem(CODE_FONT_STORAGE_KEY) ?? "{}"));
  } catch {
    return DEFAULT_CODE_FONT_PREFERENCES;
  }
}

export function applyCodeFontPreferences(preferences: CodeFontPreferences): void {
  if (typeof document === "undefined") return;
  for (const surface of ["terminal", "source", "diff"] as const) {
    document.documentElement.style.setProperty(`--hsm-font-${surface}`, preferences[surface]);
  }
}

export function saveCodeFontPreferences(preferences: CodeFontPreferences): void {
  if (typeof window !== "undefined") window.localStorage.setItem(CODE_FONT_STORAGE_KEY, JSON.stringify(preferences));
  applyCodeFontPreferences(preferences);
}
