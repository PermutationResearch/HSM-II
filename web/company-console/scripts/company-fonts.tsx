// Company OS font library for branded documents.
//
//   npm run fonts -- list [--category sans|serif|mono|display] [--origin bundled|vercel|system|google] [--json]
//   npm run fonts -- install [FAMILY ...] [--all]      # cache Google Fonts for offline rendering
//   npm run fonts -- specimen --out fonts.pdf [--category …] [--origin …] [--all-system] [--offline]
//
// Families resolve bundled → Vercel (geist) → installed on this computer →
// Google Fonts (cached in $COMPANY_OS_FONT_CACHE or ~/.cache/company-os/fonts).
// Installed fonts are read in place and never copied into the repository.
import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseArgs } from "node:util";

import { renderDocument } from "@formepdf/core";
import type { FontRegistration } from "@formepdf/react";

import { FontSpecimenDocument } from "@/components/pdf/blocks/company-font-specimen/company-font-specimen";
import type { SpecimenFamily } from "@/components/pdf/blocks/company-font-specimen/company-font-specimen";
import {
  defaultFontCacheDir,
  FALLBACK_FAMILY,
  loadFamilyFaces,
  openFontLibrary,
} from "@/lib/company-documents/font-library";
import type { FontLibraryOptions, LibraryFamily } from "@/lib/company-documents/font-library";

const consoleRoot = new URL("../", import.meta.url).pathname;
const callerPath = (path: string) => resolve(process.env.INIT_CWD ?? process.cwd(), path);

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    all: { type: "boolean" },
    "all-system": { type: "boolean" },
    category: { type: "string" },
    json: { type: "boolean" },
    offline: { type: "boolean" },
    origin: { type: "string" },
    out: { type: "string" },
  },
});
const [command, ...families] = positionals;
const options: FontLibraryOptions = { consoleRoot, network: values.offline !== true };

const ORIGIN_RANK = ["bundled", "vercel", "system", "google"];
const MONO_HINT = /mono|code|courier|consol|menlo|iosevka|meslo|cousine|typewriter/i;
const SERIF_HINT = /serif|times|georgia|garamond|cambria|caladea|tinos|baskerville|palatino|didot|bodoni|charter|hoefler|century|book antiqua|constantia/i;
const SANS_HINT = /sans|calibri|carlito|aptos|arial|arimo|helvetica|verdana|tahoma|segoe|avenir|futura|gill|inter|geist|dejavu|liberation/i;

const categoryOf = (family: LibraryFamily): string => {
  if (family.category) return family.category;
  if (MONO_HINT.test(family.family)) return "mono";
  if (SERIF_HINT.test(family.family) && !/sans/i.test(family.family)) return "serif";
  return SANS_HINT.test(family.family) ? "sans" : "other";
};

/** Installed fonts from apps and the user's own collection, not the whole OS. */
const isBrandingRelevantSystemFont = (family: LibraryFamily) =>
  family.faces.some((face) => face.path !== undefined && !face.path.startsWith("/System/Library/"));

const selectFamilies = (all: LibraryFamily[]): LibraryFamily[] => {
  const seen = new Set<string>();
  return [...all]
    .sort((a, b) => ORIGIN_RANK.indexOf(a.origin) - ORIGIN_RANK.indexOf(b.origin))
    .filter((family) => {
      const key = family.family.toLowerCase();
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    })
    .filter((family) => !values.origin || family.origin === values.origin)
    .filter((family) => !values.category || categoryOf(family) === values.category)
    .filter((family) => family.origin !== "system" || values["all-system"] === true || isBrandingRelevantSystemFont(family))
    .sort((a, b) => categoryOf(a).localeCompare(categoryOf(b)) || a.family.localeCompare(b.family));
};

const list = async () => {
  const library = await openFontLibrary(options);
  const selected = selectFamilies(library.families);
  if (values.json) {
    console.log(JSON.stringify(selected.map((family) => ({
      category: categoryOf(family),
      faces: family.faces.length,
      family: family.family,
      license: family.license,
      note: family.note,
      origin: family.origin,
    })), null, 2));
    return;
  }
  for (const family of selected) {
    console.log(
      `${family.family.padEnd(30)} ${categoryOf(family).padEnd(8)} ${family.origin.padEnd(8)} ${String(family.faces.length).padStart(3)} faces  ${family.note ?? ""}`,
    );
  }
  console.log(`\n${selected.length} families. Cache: ${defaultFontCacheDir()}`);
};

const install = async () => {
  const library = await openFontLibrary(options);
  const targets = values.all
    ? library.families.filter((family) => family.origin === "google")
    : families.map((name) => library.find(name)).filter((family): family is LibraryFamily => family !== null);
  if (targets.length === 0) {
    console.error("usage: fonts install FAMILY [FAMILY …] | --all   (see `fonts list`)");
    process.exit(2);
  }
  let failed = 0;
  for (const family of targets) {
    const faces = await loadFamilyFaces(family, options);
    if (faces.length === 0) failed += 1;
    console.log(`${faces.length > 0 ? "ok  " : "FAIL"} ${family.family} (${family.origin})`);
  }
  if (failed > 0) process.exit(1);
};

const specimen = async () => {
  if (!values.out) {
    console.error("usage: fonts specimen --out fonts.pdf [--category …] [--origin …] [--all-system] [--offline]");
    process.exit(2);
  }
  const library = await openFontLibrary(options);
  const fonts: FontRegistration[] = [];
  const entries: SpecimenFamily[] = [];
  const skipped: string[] = [];
  const label = library.find(FALLBACK_FAMILY);
  if (!label) throw new Error("The bundled fallback font is missing.");
  fonts.push(...await loadFamilyFaces(label, options));
  for (const family of selectFamilies(library.families)) {
    // One upright regular face per family keeps the specimen small.
    const regular = (await loadFamilyFaces(family, options))
      .find((face) => face.fontWeight === 400 && face.fontStyle === "normal");
    if (!regular) {
      skipped.push(family.family);
      continue;
    }
    const registered = `${family.family} ·${family.origin}`;
    fonts.push({ ...regular, family: registered });
    entries.push({
      category: categoryOf(family),
      family: registered,
      license: family.license,
      name: family.family,
      note: family.note,
      origin: family.origin,
    });
  }
  const pdf = await renderDocument(
    <FontSpecimenDocument
      families={entries}
      fonts={fonts}
      generatedOn={new Date().toISOString().slice(0, 10)}
      labelFamily={label.family}
    />,
  );
  const out = callerPath(values.out);
  await writeFile(out, pdf);
  console.log(JSON.stringify({ bytes: pdf.length, families: entries.length, out, skipped }, null, 2));
};

switch (command) {
  case "list":
    await list();
    break;
  case "install":
    await install();
    break;
  case "specimen":
    await specimen();
    break;
  default:
    console.error("usage: fonts list | install FAMILY… | install --all | specimen --out FILE.pdf");
    process.exit(2);
}
