// Rust block comments nest, and quoted/raw literals may contain comment
// delimiters. Mask those lexical regions before counting code references;
// documentation and diagnostic labels must not consume a runtime-edge budget.
export function rustSourceCode(source) {
  const parts = [];
  let index = 0;
  let copiedUntil = 0;
  const maskThrough = (end) => {
    parts.push(source.slice(copiedUntil, index), " ");
    index = end;
    copiedUntil = end;
  };

  while (index < source.length) {
    if (source.startsWith("//", index)) {
      const newline = source.indexOf("\n", index + 2);
      maskThrough(newline === -1 ? source.length : newline);
      continue;
    }
    if (source.startsWith("/*", index)) {
      let end = index + 2;
      let depth = 1;
      while (end < source.length && depth > 0) {
        if (source.startsWith("/*", end)) {
          depth += 1;
          end += 2;
        } else if (source.startsWith("*/", end)) {
          depth -= 1;
          end += 2;
        } else {
          end += 1;
        }
      }
      maskThrough(end);
      continue;
    }
    if (source[index] === "r" || ((source[index] === "b" || source[index] === "c") && source[index + 1] === "r")) {
      const raw = /^(?:b|c)?r(#{0,255})"/.exec(source.slice(index));
      if (raw) {
        const closing = `"${raw[1]}`;
        const end = source.indexOf(closing, index + raw[0].length);
        maskThrough(end === -1 ? source.length : end + closing.length);
        continue;
      }
    }
    if (source[index] === '"') {
      let end = index + 1;
      while (end < source.length) {
        if (source[end] === "\\") end += 2;
        else if (source[end++] === '"') break;
      }
      maskThrough(Math.min(end, source.length));
      continue;
    }
    if (source[index] === "'") {
      // A lifetime such as 'a has no closing quote and must remain code.
      const character = /^'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|[^\r\n])|[^'\\\r\n])'/u.exec(source.slice(index));
      if (character) {
        maskThrough(index + character[0].length);
        continue;
      }
    }
    index += 1;
  }
  parts.push(source.slice(copiedUntil));
  return parts.join("");
}

/** Count source references covered by the canonical legacy-edge ratchet. */
export function countLegacyPersonalAgentEdges(source) {
  return (rustSourceCode(source).match(/\b(?:crate::personal|hyper_stigmergy::personal|EnhancedPersonalAgent)\b/g) ?? []).length;
}
