// Small, dependency-free source units for the agent research CLI. This is a
// structural heuristic, not a language parser; all locations are 1-based.
import { extname } from 'node:path';

const PREVIEW_CHARS = 500;
const FALLBACK_LINES = 40;

function maskedLines(lines, python) {
  let mode = 'code';
  return lines.map((line) => {
    let masked = '';
    for (let i = 0; i < line.length; i += 1) {
      const char = line[i];
      const next = line[i + 1];
      const triple = line.slice(i, i + 3);
      if (mode === 'block') {
        if (char === '*' && next === '/') { masked += '  '; i += 1; mode = 'code'; }
        else masked += ' ';
      } else if (mode === 'triple-single' || mode === 'triple-double') {
        const close = mode === 'triple-single' ? "'''" : '"""';
        if (triple === close) { masked += '   '; i += 2; mode = 'code'; }
        else masked += ' ';
      } else if (mode === 'single' || mode === 'double' || mode === 'template') {
        const close = mode === 'single' ? "'" : mode === 'double' ? '"' : '`';
        if (char === '\\') { masked += '  '; i += 1; }
        else { masked += ' '; if (char === close) mode = 'code'; }
      } else if (python && triple === "'''") {
        masked += '   '; i += 2; mode = 'triple-single';
      } else if (python && triple === '"""') {
        masked += '   '; i += 2; mode = 'triple-double';
      } else if (python && char === '#') {
        masked += ' '.repeat(line.length - i); break;
      } else if (!python && char === '/' && next === '/') {
        masked += ' '.repeat(line.length - i); break;
      } else if (!python && char === '/' && next === '*') {
        masked += '  '; i += 1; mode = 'block';
      } else if (char === "'" || char === '"' || (!python && char === '`')) {
        masked += ' ';
        mode = char === "'" ? 'single' : char === '"' ? 'double' : 'template';
      } else masked += char;
    }
    if (mode === 'single' || mode === 'double') mode = 'code';
    return masked;
  });
}

function preview(lines, start, end) {
  const text = lines.slice(start - 1, Math.min(end, start + 7))
    .map((line) => line.trim()).filter(Boolean).join(' ')
    .replace(/\s+/g, ' ');
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS - 1)}…` : text;
}

function braceEnd(masked, start) {
  let depth = 0;
  let opened = false;
  for (let line = start - 1; line < Math.min(masked.length, start + 80_000); line += 1) {
    for (const char of masked[line]) {
      if (char === '{') { depth += 1; opened = true; }
      else if (char === '}' && opened && --depth === 0) return line + 1;
      else if (char === ';' && !opened) return line + 1;
    }
  }
  return opened ? masked.length : start;
}

function pythonEnd(masked, start) {
  const indent = (masked[start - 1].match(/^[ \t]*/) ?? [''])[0].replace(/\t/g, '    ').length;
  let end = start;
  for (let line = start; line < masked.length; line += 1) {
    const value = masked[line];
    if (!value.trim()) { end = line + 1; continue; }
    const currentIndent = (value.match(/^[ \t]*/) ?? [''])[0].replace(/\t/g, '    ').length;
    if (currentIndent <= indent) break;
    end = line + 1;
  }
  return end;
}

function fallbackUnits(lines) {
  const units = [];
  for (let start = 1; start <= lines.length; start += FALLBACK_LINES) {
    const end = Math.min(lines.length, start + FALLBACK_LINES - 1);
    units.push({ name: `lines ${start}-${end}`, start, end, preview: preview(lines, start, end) });
  }
  return units;
}

/**
 * Extract bounded declaration units from source text.
 * @param {string} filePath Path used only to identify the language.
 * @param {string} content UTF-8 file contents; the caller owns file I/O.
 * @returns {{name: string, start: number, end: number, preview: string}[]}
 */
export function extractUnits(filePath, content) {
  const lines = content.split(/\r?\n/);
  if (!content.trim()) return [];
  const extension = extname(filePath).toLowerCase();
  const python = extension === '.py';
  const rust = extension === '.rs';
  const js = ['.js', '.jsx', '.mjs', '.cjs', '.ts', '.tsx', '.mts', '.cts'].includes(extension);
  if (!python && !rust && !js) return fallbackUnits(lines);

  const masked = maskedLines(lines, python);
  const units = [];
  const pattern = python
    ? /^\s*(?:async\s+)?(?:def|class)\s+([A-Za-z_]\w*)\b/
    : rust
      ? /^\s*(?:(?:pub(?:\([^)]*\))?|async|unsafe|extern(?:\s+"[^"]+")?|default)\s+)*(?:fn|struct|enum|trait|impl|mod|type|const|static)\s+([A-Za-z_]\w*)\b/
      : /^\s*(?:(?:export|default|declare|abstract|async)\s+)*(?:(?:function|class|interface|type|enum|namespace)\s+([A-Za-z_$][\w$]*)|(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=)/;

  for (let index = 0; index < masked.length; index += 1) {
    const match = pattern.exec(masked[index]);
    if (!match) continue;
    // Local variables are not useful navigation units. Keep module-level
    // bindings while retaining nested functions, classes, and Rust items.
    if (js && match[2] && /^\s/.test(masked[index])) continue;
    const start = index + 1;
    const end = python ? pythonEnd(masked, start) : braceEnd(masked, start);
    units.push({ name: match[1] ?? match[2], start, end, preview: preview(lines, start, end) });
  }
  return units.length ? units : fallbackUnits(lines);
}
