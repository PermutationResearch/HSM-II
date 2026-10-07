// Console colors handed to agent HTML pages as `var(--viz-<name>)`, read from
// the console's own computed styles. Both the scripted frame and the streamed
// (scriptless) frame use this.
//
// This file stays `.ts` with no JSX so `node --test` can load it through
// `--experimental-strip-types`.

import type { VisualHtmlTheme } from "./visual-html-document";

// Console tokens the page may use as `var(--viz-<name>)`.
const THEME_TOKENS = {
  background: "--card",
  foreground: "--foreground",
  muted: "--muted-foreground",
  surface: "--muted",
  border: "--border",
  accent: "--primary",
  grid: "--viz-grid",
  good: "--viz-good",
  bad: "--viz-bad",
  "series-1": "--viz-series-1",
  "series-2": "--viz-series-2",
  "series-3": "--viz-series-3",
  "series-4": "--viz-series-4",
  "series-5": "--viz-series-5",
  "series-6": "--viz-series-6",
  "series-7": "--viz-series-7",
  "series-8": "--viz-series-8",
} as const;

export const DARK_QUERY = "(prefers-color-scheme: dark)";

export function readVisualHtmlTheme(element: HTMLElement): VisualHtmlTheme {
  const style = getComputedStyle(element);
  const tokens: Record<string, string> = {};
  for (const [name, variable] of Object.entries(THEME_TOKENS)) {
    const value = style.getPropertyValue(variable).trim();
    if (value) tokens[name] = value;
  }
  return { scheme: window.matchMedia(DARK_QUERY).matches ? "dark" : "light", tokens };
}
