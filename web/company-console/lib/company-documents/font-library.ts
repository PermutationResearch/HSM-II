/**
 * Font library for company documents (Node only).
 *
 * A family name resolves through four sources, in order:
 *   1. bundled  — OFL fonts shipped in `public/fonts/pdf/` (always offline);
 *   2. vercel   — Geist and Geist Mono from the `geist` package (Geist Pixel
 *                 ships only as woff2, which Forme cannot embed);
 *   3. system   — fonts installed on this machine (user/system fonts,
 *                 Microsoft Office, LibreOffice), read in place and never
 *                 copied into the repository, since many are not
 *                 redistributable;
 *   4. google   — the curated Google Fonts catalog, fetched once from
 *                 Fontsource and cached outside the repository.
 * A family that is unavailable everywhere falls back to its metric-compatible
 * open substitute (Calibri → Carlito, Arial → Arimo, …) so line breaks match,
 * and the caller is told exactly what was used.
 */
import { mkdir, open, readdir, readFile, stat, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, dirname, extname, join } from "node:path";

import type { FontRegistration } from "@formepdf/react";

import { isJsonObject } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

import { isCffFlavor, readFontFaceTables, sfntDirectoryLength, sfntTableRanges } from "./font-face-info";
import type { FontFaceInfo } from "./font-face-info";
import { GOOGLE_FONTS } from "./google-fonts";
import type { FontCategory } from "./google-fonts";
import { PDF_FONT_PUBLIC_DIR, pdfFontFiles } from "./pdf-fonts";

export type FontOrigin = "bundled" | "vercel" | "system" | "google";

export interface FontFaceFile {
  weight: number;
  italic: boolean;
  /** Local file (bundled, vercel, system, or cached download). */
  path?: string;
  /** Remote file, downloaded into the cache on first use. */
  url?: string;
  cachePath?: string;
  variable?: boolean;
}

export interface LibraryFamily {
  family: string;
  origin: FontOrigin;
  license: string;
  faces: FontFaceFile[];
  category?: FontCategory;
  note?: string;
}

export interface FontLibraryOptions {
  consoleRoot: string;
  systemDirs?: string[];
  cacheDir?: string;
  /** Allow Google Fonts downloads (default true). Cached files are used either way. */
  network?: boolean;
  fetchBytes?: (url: string) => Promise<Uint8Array | null>;
}

export interface FontResolution {
  requested: string;
  /** Family name the fonts are registered under — use this in styles. */
  family: string;
  origin: FontOrigin;
  /** Set when a metric-compatible substitute or the fallback was used. */
  substitutedFor?: string;
  fallback: boolean;
}

/** Open, metric-compatible substitutes for common proprietary families. */
export const METRIC_SUBSTITUTES: ReadonlyMap<string, string> = new Map([
  ["arial", "Arimo"],
  ["calibri", "Carlito"],
  ["cambria", "Caladea"],
  ["courier", "Cousine"],
  ["courier new", "Cousine"],
  ["georgia", "Gelasio"],
  ["helvetica", "Arimo"],
  ["helvetica neue", "Arimo"],
  ["liberation mono", "Cousine"],
  ["liberation sans", "Arimo"],
  ["liberation serif", "Tinos"],
  ["times", "Tinos"],
  ["times new roman", "Tinos"],
]);

/** Always available offline; used when nothing else resolves. */
export const FALLBACK_FAMILY = "Inter";

/** Faces the document blocks use; each maps to the nearest real face. */
const NEEDED_FACES: ReadonlyArray<{ weight: number; italic: boolean }> = [
  { italic: false, weight: 300 },
  { italic: false, weight: 400 },
  { italic: true, weight: 400 },
  { italic: false, weight: 500 },
  { italic: false, weight: 600 },
  { italic: false, weight: 700 },
  { italic: true, weight: 700 },
];

const FONT_EXTENSIONS = new Set([".ttf", ".otf"]);

export const defaultSystemFontDirs = (): string[] => [
  join(homedir(), "Library/Fonts"),
  "/Library/Fonts",
  "/System/Library/Fonts",
  "/System/Library/Fonts/Supplemental",
  "/Applications/Microsoft Word.app/Contents/Resources/DFonts",
  "/Applications/LibreOffice.app/Contents/Resources/fonts/truetype",
  "/usr/share/fonts",
  "/usr/local/share/fonts",
  join(homedir(), ".fonts"),
  join(homedir(), ".local/share/fonts"),
  ...(process.env.COMPANY_OS_FONT_DIRS ?? "").split(":").filter(Boolean),
];

export const defaultFontCacheDir = (): string =>
  process.env.COMPANY_OS_FONT_CACHE ?? join(homedir(), ".cache/company-os/fonts");

const normalize = (family: string) => family.trim().toLowerCase().replace(/\s+/g, " ");

// ---------------------------------------------------------------- sources

const bundledFamilies = (consoleRoot: string): LibraryFamily[] => {
  const families = new Map<string, LibraryFamily>();
  for (const font of pdfFontFiles) {
    const entry = families.get(font.family) ?? {
      category: GOOGLE_FONTS.find((google) => google.family === font.family)?.category,
      faces: [],
      family: font.family,
      license: "OFL-1.1",
      origin: "bundled" as const,
    };
    entry.faces.push({
      italic: font.fontStyle === "italic",
      path: join(consoleRoot, PDF_FONT_PUBLIC_DIR, font.file),
      weight: font.fontWeight,
    });
    families.set(font.family, entry);
  }
  return [...families.values()];
};

const vercelFamilies = async (consoleRoot: string, cacheDir: string): Promise<LibraryFamily[]> => {
  const fontsDir = join(consoleRoot, "node_modules/geist/dist/fonts");
  const scanned = await scanFontDirs([join(fontsDir, "geist-sans"), join(fontsDir, "geist-mono")], cacheDir, "vercel");
  return scanned.map((family): LibraryFamily => ({
    ...family,
    category: /mono/i.test(family.family) ? "mono" : "sans",
    license: "OFL-1.1",
    note: "Vercel",
  }));
};

const googleFamilies = (cacheDir: string): LibraryFamily[] =>
  GOOGLE_FONTS.map((entry) => ({
    category: entry.category,
    faces: entry.weights.flatMap((weight) =>
      (entry.italic ? [false, true] : [false]).map((italic) => {
        // TrueType, not woff2: Forme silently substitutes its own font for woff2.
        const file = `latin-${weight}-${italic ? "italic" : "normal"}.ttf`;
        return {
          cachePath: join(cacheDir, "google", entry.id, file),
          italic,
          url: `https://cdn.jsdelivr.net/fontsource/fonts/${entry.id}@latest/${file}`,
          weight,
        };
      })),
    family: entry.family,
    license: "OFL-1.1",
    note: entry.note,
    origin: "google",
  }));

// ------------------------------------------------------ system font scan

interface IndexEntry {
  mtimeMs: number;
  size: number;
  info: FontFaceInfo | null;
}

const exists = async (path: string) => stat(path).then(() => true, () => false);

const readRange = async (path: string, offset: number, length: number): Promise<Uint8Array> => {
  const handle = await open(path, "r");
  try {
    const buffer = new Uint8Array(length);
    const { bytesRead } = await handle.read(buffer, 0, length, offset);
    return buffer.subarray(0, bytesRead);
  } finally {
    await handle.close();
  }
};

/** Reads only the sfnt directory and the name/OS-2/head tables of one file. */
const readFaceInfoFromFile = async (path: string): Promise<FontFaceInfo | null> => {
  const header = await readRange(path, 0, 12);
  if (isCffFlavor(header)) return null;
  const directoryLength = sfntDirectoryLength(header);
  if (directoryLength === null) return null;
  const ranges = sfntTableRanges(await readRange(path, 0, directoryLength));
  const table = async (tagName: string) => {
    const range = ranges.get(tagName);
    return range ? readRange(path, range.offset, range.length) : null;
  };
  const name = await table("name");
  return name
    ? readFontFaceTables({ cmap: await table("cmap"), head: await table("head"), name, os2: await table("OS/2") })
    : null;
};

const isIndexEntry = (value: JsonValue | undefined): value is JsonValue & IndexEntry => {
  if (value === undefined || value === null || !isJsonObject(value)) return false;
  const info = value.info;
  return typeof value.mtimeMs === "number" && typeof value.size === "number"
    && (info === null || (info !== undefined && isJsonObject(info) && typeof info.family === "string"
      && typeof info.weight === "number" && typeof info.italic === "boolean" && typeof info.latin === "boolean"));
};

const loadIndex = async (indexPath: string): Promise<Map<string, IndexEntry>> => {
  try {
    const parsed: JsonValue = JSON.parse(await readFile(indexPath, "utf8"));
    const index = new Map<string, IndexEntry>();
    if (parsed !== null && isJsonObject(parsed)) {
      for (const [path, entry] of Object.entries(parsed)) {
        if (isIndexEntry(entry)) index.set(path, entry);
      }
    }
    return index;
  } catch {
    return new Map();
  }
};

/** Families found in `dirs` (one level deep, plus one subdirectory level). */
export const scanFontDirs = async (
  dirs: string[],
  cacheDir: string,
  origin: FontOrigin = "system",
): Promise<LibraryFamily[]> => {
  const indexPath = join(cacheDir, `${origin}-index.v4.json`);
  const previous = await loadIndex(indexPath);
  const next = new Map<string, IndexEntry>();
  const families = new Map<string, LibraryFamily>();

  const visit = async (dir: string, depth: number) => {
    const entries = await readdir(dir, { withFileTypes: true }).catch(() => []);
    for (const entry of entries) {
      const path = join(dir, entry.name);
      if (entry.isDirectory() && depth < 1) {
        await visit(path, depth + 1);
        continue;
      }
      if (!entry.isFile() || !FONT_EXTENSIONS.has(extname(entry.name).toLowerCase())) continue;
      const stats = await stat(path).catch(() => null);
      if (!stats) continue;
      const cached = previous.get(path);
      const info = cached && cached.mtimeMs === stats.mtimeMs && cached.size === stats.size
        ? cached.info
        : await readFaceInfoFromFile(path).catch(() => null);
      next.set(path, { info, mtimeMs: stats.mtimeMs, size: stats.size });
      // Symbol, dingbat, and CJK-only faces cannot set document text.
      if (!info || !info.latin) continue;
      const key = normalize(info.family);
      const family = families.get(key) ?? { faces: [], family: info.family, license: "installed", origin };
      family.faces.push({
        italic: info.italic,
        path,
        variable: /\[|variable/i.test(basename(path)),
        weight: info.weight,
      });
      families.set(key, family);
    }
  };
  for (const dir of dirs) await visit(dir, 0);

  await mkdir(dirname(indexPath), { recursive: true }).catch(() => undefined);
  await writeFile(indexPath, JSON.stringify(Object.fromEntries(next))).catch(() => undefined);
  return [...families.values()];
};

// ------------------------------------------------------------ the library

export interface FontLibrary {
  families: LibraryFamily[];
  find: (family: string) => LibraryFamily | null;
}

const ORIGIN_ORDER: ReadonlyArray<FontOrigin> = ["bundled", "vercel", "system", "google"];

export const openFontLibrary = async (options: FontLibraryOptions): Promise<FontLibrary> => {
  const cacheDir = options.cacheDir ?? defaultFontCacheDir();
  const families = [
    ...bundledFamilies(options.consoleRoot),
    ...await vercelFamilies(options.consoleRoot, cacheDir),
    ...await scanFontDirs(options.systemDirs ?? defaultSystemFontDirs(), cacheDir, "system"),
    ...googleFamilies(cacheDir),
  ];
  const find = (family: string) => {
    const key = normalize(family);
    const matches = families.filter((candidate) => normalize(candidate.family) === key);
    return ORIGIN_ORDER.map((origin) => matches.find((match) => match.origin === origin))
      .find((match) => match !== undefined) ?? null;
  };
  return { families, find };
};

const defaultFetchBytes = async (url: string): Promise<Uint8Array | null> => {
  const response = await fetch(url, {
    headers: { "User-Agent": "company-os-fonts" },
    signal: AbortSignal.timeout(20_000),
  });
  return response.ok ? new Uint8Array(await response.arrayBuffer()) : null;
};

/**
 * Forme embeds TrueType-flavoured sfnt only. Anything else (woff, woff2, CFF
 * OpenType) is silently replaced by its built-in font, so reject it here.
 */
export const isEmbeddableFont = (bytes: Uint8Array): boolean =>
  sfntDirectoryLength(bytes.subarray(0, 12)) !== null && !isCffFlavor(bytes);

const faceBytes = async (face: FontFaceFile, options: FontLibraryOptions): Promise<Uint8Array | null> => {
  const local = face.path ?? face.cachePath;
  if (local && await exists(local)) {
    const bytes = new Uint8Array(await readFile(local));
    return isEmbeddableFont(bytes) ? bytes : null;
  }
  if (!face.url || !face.cachePath || options.network === false) return null;
  const bytes = await (options.fetchBytes ?? defaultFetchBytes)(face.url).catch(() => null);
  if (!bytes || !isEmbeddableFont(bytes)) return null;
  await mkdir(dirname(face.cachePath), { recursive: true });
  await writeFile(face.cachePath, bytes);
  return bytes;
};

/** Nearest face by weight, same style first; heavier wins ties. Static beats variable. */
const nearestFace = (faces: FontFaceFile[], weight: number, italic: boolean): FontFaceFile | null => {
  const rank = (face: FontFaceFile) =>
    (face.italic === italic ? 0 : 10_000) + (face.variable ? 5_000 : 0)
    + Math.abs(face.weight - weight) * 2 + (face.weight < weight ? 1 : 0);
  return [...faces].sort((a, b) => rank(a) - rank(b))[0] ?? null;
};

/**
 * Registrations for every weight/style the blocks use, each backed by the
 * nearest real face, so Forme never falls back to a built-in font.
 */
export const loadFamilyFaces = async (
  family: LibraryFamily,
  options: FontLibraryOptions,
): Promise<FontRegistration[]> => {
  const loaded = new Map<FontFaceFile, Uint8Array>();
  const unavailable = new Set<FontFaceFile>();
  // Walk outward from the ideal face; only faces actually needed are read or downloaded.
  const load = async (weight: number, italic: boolean): Promise<FontFaceFile | null> => {
    for (;;) {
      const face = nearestFace(family.faces.filter((candidate) => !unavailable.has(candidate)), weight, italic);
      if (!face || loaded.has(face)) return face;
      const bytes = await faceBytes(face, options);
      if (bytes) {
        loaded.set(face, bytes);
        return face;
      }
      unavailable.add(face);
    }
  };
  const registrations: FontRegistration[] = [];
  for (const needed of NEEDED_FACES) {
    const face = await load(needed.weight, needed.italic);
    const src = face ? loaded.get(face) : undefined;
    if (src) {
      registrations.push({
        family: family.family,
        fontStyle: needed.italic ? "italic" : "normal",
        fontWeight: needed.weight,
        src,
      });
    }
  }
  return registrations;
};

/**
 * Resolve and load one family: the family itself, else its metric-compatible
 * substitute, else the offline fallback.
 */
export const resolveFontFamily = async (
  requested: string,
  library: FontLibrary,
  options: FontLibraryOptions,
): Promise<{ resolution: FontResolution; fonts: FontRegistration[] }> => {
  const substitute = METRIC_SUBSTITUTES.get(normalize(requested));
  const attempts = [requested, ...(substitute ? [substitute] : []), FALLBACK_FAMILY];
  for (const candidate of attempts) {
    const family = library.find(candidate);
    if (!family) continue;
    const fonts = await loadFamilyFaces(family, options);
    if (fonts.length === 0) continue;
    const resolution: FontResolution = {
      fallback: normalize(candidate) === normalize(FALLBACK_FAMILY) && normalize(requested) !== normalize(FALLBACK_FAMILY),
      family: family.family,
      origin: family.origin,
      requested,
    };
    if (normalize(candidate) !== normalize(requested)) resolution.substitutedFor = requested;
    return { fonts, resolution };
  }
  throw new Error(`No font could be loaded for "${requested}", including the bundled fallback.`);
};

export interface DocumentFonts {
  fonts: FontRegistration[];
  body: FontResolution;
  display: FontResolution;
}

/** Fonts for a document's body and display roles, deduplicated by family. */
export const loadDocumentFonts = async (
  families: { body: string; display: string },
  options: FontLibraryOptions,
  library?: FontLibrary,
): Promise<DocumentFonts> => {
  const opened = library ?? await openFontLibrary(options);
  const body = await resolveFontFamily(families.body, opened, options);
  const display = normalize(families.display) === normalize(families.body)
    ? body
    : await resolveFontFamily(families.display, opened, options);
  const fonts = body.resolution.family === display.resolution.family
    ? body.fonts
    : [...body.fonts, ...display.fonts];
  return { body: body.resolution, display: display.resolution, fonts };
};
