// Replay scoring (2026-11-12): a hit is a claim-check-accepted reference to the case's own path, not any number that
// happens to appear in the answer. The citation is emitted by grounded-numbers.resolve as "value (tool: path)".
const escapeRe = value => String(value).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Dry-run check: the frozen payload holds the expected value at the case path. */
export function matches(value, expected) {
  if (typeof expected === 'number') {
    const nums = [...String(value).replaceAll(',', '').matchAll(/-?\d+(?:\.\d+)?/g)].map(m => Number(m[0]));
    return nums.some(n => Math.abs(n - expected) <= Math.max(0.005, Math.abs(expected) * 1e-4));
  }
  return String(value).includes(String(expected));
}

// A case writes an array index as ".0"; the resolver's citation writes it "[0]" (2026-11-18: three replayed answers
// that cited the pinned value were scored 1 of 3 because the two spellings never matched).
const citedPath = path => String(path).replace(/\.(\d+)(?=\.|$)/g, '[$1]');

/** Live check: the answer cites exactly this tool and path, with the expected value in front of the citation. */
export function cited(answer, c) {
  return new RegExp(`(?:^|[^\\d.])${escapeRe(c.value)}[^\\d]{0,25}\\(${escapeRe(c.tool)}: ${escapeRe(citedPath(c.path))}\\)`).test(String(answer));
}
