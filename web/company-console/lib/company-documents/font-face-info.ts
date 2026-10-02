/**
 * Reads the family name, weight, and italic flag from a TrueType/OpenType
 * file (`name`, `OS/2`, and `head` tables) so installed fonts can be found by
 * the family name a designer would type. Collections (.ttc) and web formats
 * are not parsed.
 *
 * Installed fonts total well over a gigabyte, so callers read only the table
 * directory and these three tables (`sfntTableRanges`) rather than whole files.
 */
export interface FontFaceInfo {
  family: string;
  weight: number;
  italic: boolean;
  /** Draws Latin text with French accents; symbol and CJK-only fonts do not. */
  latin: boolean;
}

export interface SfntTables {
  name: Uint8Array;
  os2: Uint8Array | null;
  head: Uint8Array | null;
  cmap: Uint8Array | null;
}

export interface TableRange {
  offset: number;
  length: number;
}

const SFNT_TAGS = new Set([0x00010000, 0x74727565 /* 'true' */, 0x4f54544f /* 'OTTO' */]);
const WANTED = ["name", "OS/2", "head", "cmap"];

const viewOf = (bytes: Uint8Array) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

/**
 * CFF-flavoured OpenType ('OTTO'). Forme embeds these outlines as TrueType,
 * which strict PDF readers reject ("mismatch between font type and embedded
 * font file"), so the font library leaves them out.
 */
export const isCffFlavor = (header: Uint8Array): boolean =>
  header.length >= 4 && viewOf(header).getUint32(0) === 0x4f54544f;

/** Bytes needed to read the table directory, from the 12-byte sfnt header. */
export const sfntDirectoryLength = (header: Uint8Array): number | null => {
  if (header.length < 12) return null;
  const view = viewOf(header);
  if (!SFNT_TAGS.has(view.getUint32(0))) return null;
  return 12 + view.getUint16(4) * 16;
};

/** Where the `name`, `OS/2`, and `head` tables live, from the table directory. */
export const sfntTableRanges = (directory: Uint8Array): Map<string, TableRange> => {
  const view = viewOf(directory);
  const ranges = new Map<string, TableRange>();
  const count = view.getUint16(4);
  for (let index = 0; index < count; index += 1) {
    const record = 12 + index * 16;
    if (record + 16 > directory.length) break;
    const name = String.fromCharCode(...directory.subarray(record, record + 4));
    if (WANTED.includes(name)) {
      ranges.set(name, { length: view.getUint32(record + 12), offset: view.getUint32(record + 8) });
    }
  }
  return ranges;
};

const decodeName = (bytes: Uint8Array, platformId: number): string => {
  if (platformId === 0 || platformId === 3) {
    let decoded = "";
    for (let index = 0; index + 1 < bytes.length; index += 2) {
      decoded += String.fromCharCode((bytes[index] << 8) | bytes[index + 1]);
    }
    return decoded;
  }
  return new TextDecoder("latin1").decode(bytes);
};

/** Prefer the typographic family (ID 16) over the legacy one (ID 1), English first. */
const familyName = (table: Uint8Array): string | null => {
  const view = viewOf(table);
  const count = view.getUint16(2);
  const storage = view.getUint16(4);
  let best: { rank: number; value: string } | null = null;
  for (let index = 0; index < count; index += 1) {
    const record = 6 + index * 12;
    if (record + 12 > table.length) break;
    const platformId = view.getUint16(record);
    const languageId = view.getUint16(record + 4);
    const nameId = view.getUint16(record + 6);
    if (nameId !== 1 && nameId !== 16) continue;
    const start = storage + view.getUint16(record + 10);
    const value = decodeName(table.subarray(start, start + view.getUint16(record + 8)), platformId).trim();
    if (!value) continue;
    const english = platformId === 3 ? languageId === 0x409 : languageId === 0;
    const rank = (nameId === 16 ? 0 : 2) + (english ? 0 : 1);
    if (!best || rank < best.rank) best = { rank, value };
  }
  return best?.value ?? null;
};

/** Glyph for `code` in a format 4 (BMP) or 12 (full Unicode) cmap subtable; 0 = missing. */
const glyphFor = (view: DataView, subtable: number, code: number): number => {
  const format = view.getUint16(subtable);
  if (format === 4) {
    const segCount = view.getUint16(subtable + 6) / 2;
    const ends = subtable + 14;
    const starts = ends + segCount * 2 + 2;
    const deltas = starts + segCount * 2;
    const rangeOffsets = deltas + segCount * 2;
    for (let segment = 0; segment < segCount; segment += 1) {
      if (code > view.getUint16(ends + segment * 2)) continue;
      const start = view.getUint16(starts + segment * 2);
      if (code < start) return 0;
      const delta = view.getInt16(deltas + segment * 2);
      const rangeOffset = view.getUint16(rangeOffsets + segment * 2);
      if (rangeOffset === 0) return (code + delta) & 0xffff;
      const glyph = view.getUint16(rangeOffsets + segment * 2 + rangeOffset + (code - start) * 2);
      return glyph === 0 ? 0 : (glyph + delta) & 0xffff;
    }
    return 0;
  }
  if (format === 12) {
    const groups = view.getUint32(subtable + 12);
    for (let group = 0; group < groups; group += 1) {
      const record = subtable + 16 + group * 12;
      const start = view.getUint32(record);
      if (code >= start && code <= view.getUint32(record + 4)) return view.getUint32(record + 8) + code - start;
    }
  }
  return 0;
};

/** True when a Unicode cmap subtable maps "A", "e", and "é" to real glyphs. */
const drawsFrenchLatin = (cmap: Uint8Array): boolean => {
  const view = viewOf(cmap);
  const count = view.getUint16(2);
  for (let index = 0; index < count; index += 1) {
    const record = 4 + index * 8;
    const platformId = view.getUint16(record);
    const encodingId = view.getUint16(record + 2);
    const unicode = platformId === 0 || (platformId === 3 && (encodingId === 1 || encodingId === 10));
    if (!unicode) continue;
    const subtable = view.getUint32(record + 4);
    if ([0x41, 0x65, 0xe9].every((code) => glyphFor(view, subtable, code) !== 0)) return true;
  }
  return false;
};

export const readFontFaceTables = ({ name, os2, head, cmap }: SfntTables): FontFaceInfo | null => {
  try {
    const family = familyName(name);
    if (!family) return null;
    const weight = os2 && os2.length >= 6 ? viewOf(os2).getUint16(4) : 400;
    const italic = os2 && os2.length >= 64
      ? (viewOf(os2).getUint16(62) & 0x1) === 1
      : head !== null && head.length >= 46 && (viewOf(head).getUint16(44) & 0x2) === 2;
    let latin = false;
    try {
      latin = cmap !== null && drawsFrenchLatin(cmap);
    } catch {
      latin = false;
    }
    return { family, italic, latin, weight: weight >= 1 && weight <= 1000 ? weight : 400 };
  } catch {
    // Truncated or unusual table layout: treat the face as unreadable.
    return null;
  }
};

/** Convenience for whole files already in memory (bundled fonts, tests). */
export const readFontFaceInfo = (bytes: Uint8Array): FontFaceInfo | null => {
  const directoryLength = sfntDirectoryLength(bytes);
  if (directoryLength === null || directoryLength > bytes.length) return null;
  const ranges = sfntTableRanges(bytes.subarray(0, directoryLength));
  const slice = (tagName: string) => {
    const range = ranges.get(tagName);
    return range && range.offset + range.length <= bytes.length
      ? bytes.subarray(range.offset, range.offset + range.length)
      : null;
  };
  const name = slice("name");
  return name ? readFontFaceTables({ cmap: slice("cmap"), head: slice("head"), name, os2: slice("OS/2") }) : null;
};
