// One detector for every visualization an agent can put in a reply.
//
// Agents answer "visualize this" with a fenced block in ordinary markdown:
//
//   ```viz        -> a JSON spec checked against a fixed component catalog
//                    and drawn by console components (no agent code runs)
//   ```viz-html   -> a self-contained HTML page shown in a sandboxed frame,
//                    only when the operator has allowed it
//
// The fence language is the only switch. Everything else stays a normal code
// block, so a provider that has never heard of visualizations still renders.
//
// This file stays `.ts` with no JSX so `node --test` can load it through
// `--experimental-strip-types`.

import { isStringValue } from "@/app/lib/json-value";

export const VISUAL_SPEC_LANGUAGE = "viz";
export const VISUAL_HTML_LANGUAGE = "viz-html";

export type VisualFence =
  | { kind: "spec"; source: string }
  | { kind: "html"; source: string };

/** A hast property value, as `properties.className` carries it. */
type HastPropertyValue = string | number | boolean | readonly (string | number)[] | null | undefined;

/** The parts of a hast node the detector reads. */
type HastNodeLike = {
  type?: string;
  tagName?: string;
  value?: string;
  properties?: { className?: HastPropertyValue };
  children?: readonly HastNodeLike[];
};

/** `language-viz` (string or hast className list) -> `viz`; anything else -> null. */
export function fenceLanguageFromClassName(className: HastPropertyValue): string | null {
  const classes =
    isStringValue(className)
      ? className.split(/\s+/)
      : Array.isArray(className)
        ? className.filter((value) => isStringValue(value))
        : [];
  for (const entry of classes) {
    if (entry.startsWith("language-") && entry.length > "language-".length) {
      return entry.slice("language-".length).toLowerCase();
    }
  }
  return null;
}

export function detectVisualFence(language: string | null | undefined, source: string): VisualFence | null {
  if (language === VISUAL_SPEC_LANGUAGE) return { kind: "spec", source };
  if (language === VISUAL_HTML_LANGUAGE) return { kind: "html", source };
  return null;
}

function hastText(node: HastNodeLike): string {
  if (node.type === "text" && node.value !== undefined) return node.value;
  return (node.children ?? []).map(hastText).join("");
}

/**
 * Reads a `<pre><code class="language-…">` hast element, the shape
 * react-markdown hands its `pre` component for a fenced block.
 */
export function detectVisualFenceInPre(pre: HastNodeLike | undefined): VisualFence | null {
  if (!pre || pre.tagName !== "pre") return null;
  const elements = (pre.children ?? []).filter((child) => child.type === "element");
  const code = elements.length === 1 ? elements[0] : undefined;
  if (!code || code.tagName !== "code") return null;
  return detectVisualFence(fenceLanguageFromClassName(code.properties?.className), hastText(code));
}
