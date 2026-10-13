// Token symbols on chain 4663 are self-declared and not unique: one live sample
// carried four contracts calling themselves BLOB and two calling themselves IBM.
// Folding a symbol to a comparison key collapses impersonation by case,
// homoglyph or invisible character onto the symbol being imitated.

// Cyrillic, Greek and Latin-extended characters that render as ASCII letters.
export const HOMOGLYPHS = {
  "а": "a", "е": "e", "о": "o", "р": "p", "с": "c", "х": "x",
  "ѕ": "s", "і": "i", "ј": "j", "ԁ": "d", "ν": "v", "ο": "o",
  "ρ": "p", "τ": "t", "υ": "u", "ɡ": "g", "һ": "h",
};

export function symbolKey(symbol) {
  if (typeof symbol !== "string") return null;
  const folded = symbol
    .normalize("NFKC")
    .replace(/\p{C}|​|‌|‍|﻿/gu, "")
    .toLowerCase()
    .split("")
    .map((character) => HOMOGLYPHS[character] ?? character)
    .join("")
    .replace(/[^a-z0-9]/g, "");
  return folded || null;
}

// Addresses on this chain are vanity-mined: 13 of 164 colliding contracts in one
// sample ended in "1e18" (10^18, the ERC-20 decimals multiplier), so a fixed
// four-character tag is not always unique. Grow the tag until it separates every
// member of the group -- an ambiguous disambiguator is worse than none.
export function shortTags(addresses) {
  for (let length = 4; length <= 40; length += 1) {
    const tags = addresses.map((address) => address.slice(-length));
    if (new Set(tags).size === addresses.length) {
      return new Map(addresses.map((address, index) => [address, tags[index]]));
    }
  }
  return new Map(addresses.map((address) => [address, address]));
}

// Symbols and names are attacker-controlled: anyone can deploy a token calling
// itself whatever they like. Rendering goes through textContent so markup can
// never execute, but two hazards survive escaping and are handled here, at the
// boundary where chain data enters rather than at each render site:
//
//   - Unicode format characters. A right-to-left override (U+202E) visually
//     reverses the text after it, so a symbol can render as something other
//     than what it is; zero-width characters pad a name invisibly.
//   - Length. A 5,000-character symbol rendered in full and pushed the tape's
//     scroll width to 69,387px against a 620px viewport -- the table is
//     unreadable for everyone, without any script involved.
export const MAX_DISPLAY_LENGTH = 24;

export function displayText(raw, maxLength = MAX_DISPLAY_LENGTH) {
  if (typeof raw !== "string") return null;
  const cleaned = raw
    .normalize("NFKC")
    // Line breaks and tabs become a space so "AAA\nBBB" reads as two words
    // rather than being welded into one, and \p{Zs} covers the exotic space
    // separators. U+FEFF is deliberately NOT in this set: JavaScript's \s
    // matches it, but it is a zero-width character and turning it into a
    // visible space would be the sanitiser inventing content. It falls to the
    // \p{C} pass below along with the bidi overrides and zero-width padding.
    .replace(/[\t\n\r\f\v\p{Zs}]/gu, " ")
    .replace(/\p{C}/gu, "")
    .replace(/ +/gu, " ")
    .trim();
  if (!cleaned) return null;
  return cleaned.length > maxLength ? `${cleaned.slice(0, maxLength - 1)}…` : cleaned;
}
