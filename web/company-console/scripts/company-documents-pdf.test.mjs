// Branded company document PDFs (pdfcn + Forme) — invoices and board minutes —
// driven by the Company OS document profile. Run with the `.tsx` loader:
//   npm run test:company-documents
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";

import {
  computeInvoice,
  CompanyDocumentError,
  parseDocumentProfile,
} from "@/lib/company-documents/invoice-model";
import { computeBoardMinutes } from "@/lib/company-documents/board-minutes-model";
import { readFontFaceInfo } from "@/lib/company-documents/font-face-info";
import {
  isEmbeddableFont,
  loadDocumentFonts,
  loadFamilyFaces,
  openFontLibrary,
  resolveFontFamily,
  scanFontDirs,
} from "@/lib/company-documents/font-library";
import { PDF_FONT_PUBLIC_DIR } from "@/lib/company-documents/pdf-fonts";
import { canonicalJson, sha256Digest } from "@/lib/company-documents/provenance";
import {
  renderCompanyBoardMinutesPdf,
  renderCompanyInvoicePdf,
} from "@/lib/company-documents/render-company-document";

const consoleRoot = new URL("../", import.meta.url).pathname;
const platformProfile = JSON.parse(
  readFileSync(join(consoleRoot, "../../config/company-os-document-brand-profile.v1.json"), "utf8"),
);
const sampleInvoice = JSON.parse(
  readFileSync(join(consoleRoot, "scripts/fixtures/company-invoice.sample.json"), "utf8"),
);

const sampleMinutes = JSON.parse(
  readFileSync(join(consoleRoot, "scripts/fixtures/company-board-minutes.sample.json"), "utf8"),
);

const clone = (value) => structuredClone(value);

const profileWithTaxNumbers = () => {
  const profile = clone(platformProfile);
  profile.invoice_format.taxes[0].registration_number = "123456789 RT0001";
  profile.invoice_format.taxes[1].registration_number = "1234567890 TQ0001";
  return profile;
};

const pdfText = async (pdf) => {
  const document = await getDocument({ data: pdf.slice(), verbosity: 0 }).promise;
  const pages = [];
  for (let number = 1; number <= document.numPages; number += 1) {
    const content = await (await document.getPage(number)).getTextContent();
    pages.push(content.items.map((item) => item.str).join(" "));
  }
  return { pageCount: document.numPages, text: pages.join("\n") };
};

// Offline, no installed fonts, empty cache: renders are identical on any machine.
const libraryOptions = () => ({
  cacheDir: mkdtempSync(join(tmpdir(), "company-fonts-")),
  consoleRoot,
  network: false,
  systemDirs: [],
});
const loadFonts = (families) => loadDocumentFonts(families, libraryOptions());
const bundledFont = (file) => new Uint8Array(readFileSync(join(consoleRoot, PDF_FONT_PUBLIC_DIR, file)));

test("platform profile resolves to the Gestion Velora invoice rules", () => {
  const profile = parseDocumentProfile(platformProfile);
  assert.equal(profile.brand.displayName, "Gestion Velora");
  assert.equal(profile.brand.monogram, "GV");
  assert.equal(profile.currency, "CAD");
  assert.equal(profile.pageSize, "Letter");
  assert.equal(profile.netDays, 30, "NET 30 label drives the due date");
  assert.deepEqual(profile.taxes.map(({ code, rate }) => [code, rate]), [["GST", 0.05], ["QST", 0.09975]]);
  assert.deepEqual(profile.labor, {
    label: { en: "After-hours emergency call-out", fr: "Prestation spéciale d'urgence" },
    minimumHours: 3,
    rate: 60,
  });
  assert.equal(profile.brand.colors.accent, "#6F7A5F", "velora olive is the accent");
});

test("the document-profile API response is accepted as well as the raw profile", () => {
  const wrapped = {
    company_id: "11111111-1111-1111-1111-111111111111",
    document_profile: platformProfile,
    document_profile_source: "platform_default",
    schema: "company_os.document_profile_response.v1",
  };
  assert.deepEqual(parseDocumentProfile(wrapped), parseDocumentProfile(platformProfile));
});

test("an adapted company keeps the invoice structure but shows its own identity", () => {
  const adapted = clone(platformProfile);
  adapted.brand.display_name = "Élan Bâtiments";
  adapted.brand.legal_name = "Élan Bâtiments inc.";
  delete adapted.brand.wordmark;
  const profile = parseDocumentProfile(adapted);
  assert.equal(profile.brand.monogram, "ÉB");
  assert.equal(profile.brand.wordmark, "ÉLAN BÂTIMENTS");
  assert.equal(profile.taxes.length, 2, "tax rules survive identity adaptation");
});

test("sample invoice computes Québec GST and QST on the same pre-tax base", () => {
  const invoice = computeInvoice(parseDocumentProfile(platformProfile), sampleInvoice);
  // 850.00 + after-hours 3 h × 60 (1.5 h worked, 3 h minimum) + 142.50 + 18.40
  assert.equal(invoice.subtotalCents, 119_090);
  assert.deepEqual(invoice.taxes.map(({ code, amountCents }) => [code, amountCents]), [
    ["GST", 5_955],
    ["QST", 11_879],
  ]);
  assert.equal(invoice.totalCents, 136_924);
  assert.equal(invoice.dueDate, "2026-10-29");
  const afterHours = invoice.lines[1];
  assert.equal(afterHours.quantity, 3, "the profile's three-hour minimum is billed");
  assert.equal(afterHours.detail, "1,5 h · minimum 3 h");
});

test("missing receipts and tax registration numbers become visible review warnings", () => {
  const invoice = computeInvoice(parseDocumentProfile(platformProfile), sampleInvoice);
  assert.deepEqual(invoice.warnings.map((warning) => warning.en), [
    'Reimbursement "Timbres et envois / Postage" has no receipt reference.',
    "Tax registration numbers missing from the profile: GST, QST.",
  ]);

  const complete = clone(sampleInvoice);
  complete.lines[3].receipt_reference = "R-8842";
  assert.deepEqual(computeInvoice(parseDocumentProfile(profileWithTaxNumbers()), complete).warnings, []);
});

test("a profile without sender address or contact is flagged instead of printing a bare sender", () => {
  const profile = profileWithTaxNumbers();
  delete profile.brand.contact;
  const complete = clone(sampleInvoice);
  complete.lines[3].receipt_reference = "R-8842";
  assert.deepEqual(computeInvoice(parseDocumentProfile(profile), complete).warnings.map((warning) => warning.en), [
    "Sender address missing from the company profile.",
    "Sender contact (email or phone) missing from the company profile.",
  ]);
});

test("a tax-exempt line leaves the tax base and is flagged, never silently accepted", () => {
  const input = clone(sampleInvoice);
  input.lines = [
    { description: "Service", quantity: 1, unit_price: 100 },
    { description: "Exempt item", quantity: 1, taxable: false, unit_price: 50 },
  ];
  const invoice = computeInvoice(parseDocumentProfile(profileWithTaxNumbers()), input);
  assert.equal(invoice.subtotalCents, 15_000);
  assert.deepEqual(invoice.taxes.map(({ amountCents }) => amountCents), [500, 998]);
  assert.match(invoice.warnings.map((warning) => warning.en).join(" "), /tax-exempt/);
});

test("malformed profiles and invoices are rejected with a reason", () => {
  const profile = parseDocumentProfile(platformProfile);
  assert.throws(() => parseDocumentProfile({ schema: "something.else" }), CompanyDocumentError);
  assert.throws(() => computeInvoice(profile, { ...sampleInvoice, schema: "v0" }), /company_os.invoice_document.v1/);
  assert.throws(() => computeInvoice(profile, { ...sampleInvoice, issue_date: "29/09/2026" }), /issue_date/);
  assert.throws(() => computeInvoice(profile, { ...sampleInvoice, lines: [] }), /at least one line/);
  assert.throws(
    () => computeInvoice(profile, { ...sampleInvoice, lines: [{ description: "x", unit_price: -1 }] }),
    /unit_price/,
  );
});

test("renders a branded bilingual PDF with embedded brand fonts", async () => {
  const { pdf, document: invoice, fonts } = await renderCompanyInvoicePdf({
    loadFonts,
    profile: platformProfile,
    source: sampleInvoice,
  });
  assert.equal(new TextDecoder().decode(pdf.slice(0, 5)), "%PDF-");
  assert.deepEqual(
    fonts.body,
    { fallback: true, family: "Inter", origin: "bundled", requested: "Calibri", substitutedFor: "Calibri" },
    "offline with nothing installed or cached, Calibri falls back to the bundled face and says so",
  );
  assert.equal(invoice.totalCents, 136_924);

  const { text } = await pdfText(pdf);
  for (const expected of [
    "Facture",
    "Invoice",
    "GV-2026-0142",
    "Velora immobilier inc.",
    "Syndicat de copropriété Exemple",
    "1 369,24 $",
    "BROUILLON · DRAFT",
    // Tracked uppercase labels extract letter-spaced, so assert on warning bodies.
    "n'a pas de référence de reçu.",
    "Tax registration numbers missing from the profile: GST, QST.",
    "Chèques à l'ordre de Velora immobilier inc.",
  ]) {
    assert.ok(text.includes(expected), `PDF text should include ${JSON.stringify(expected)}`);
  }
  const raw = new TextDecoder("latin1").decode(pdf);
  assert.match(raw, /\/BaseFont \/[A-Z]{6}\+Inter|\/BaseFont \/Inter/, "the resolved family is embedded");
  assert.doesNotMatch(raw, /\/BaseFont \/(?:[A-Z]{6}\+)?NotoSans/, "no silent substitution by Forme's built-in font");
});

test("a clean issued three-line invoice fits on one Letter page", async () => {
  const input = clone(sampleInvoice);
  input.status = "issued";
  input.lines = input.lines.slice(0, 3);
  delete input.notes;
  const { pdf, document: invoice } = await renderCompanyInvoicePdf({
    loadFonts,
    profile: profileWithTaxNumbers(),
    source: input,
  });
  assert.deepEqual(invoice.warnings, []);
  const { pageCount, text } = await pdfText(pdf);
  assert.equal(pageCount, 1);
  assert.ok(text.includes("ÉMISE · ISSUED"));
  assert.ok(!text.includes("BROUILLON"), "issued invoices carry no draft watermark");
});

test("document provenance digests are canonical and identical for raw and wrapped profiles", async () => {
  assert.equal(canonicalJson({ b: [2, { d: 1, c: null }], a: "x" }), '{"a":"x","b":[2,{"c":null,"d":1}]}');
  const wrapped = { document_profile: platformProfile, schema: "company_os.document_profile_response.v1" };
  const [raw, viaResponse] = await Promise.all([
    renderCompanyInvoicePdf({ loadFonts, profile: platformProfile, source: sampleInvoice }),
    renderCompanyInvoicePdf({ loadFonts, profile: wrapped, source: sampleInvoice }),
  ]);
  assert.equal(raw.provenance.profileDigest, viaResponse.provenance.profileDigest);
  assert.equal(raw.provenance.sourceDigest, await sha256Digest(sampleInvoice));
  const { text } = await pdfText(raw.pdf);
  assert.ok(text.includes(raw.provenance.sourceDigest.slice(0, 19)), "the source digest is printed on the invoice");
});

test("board minutes keep decision status, quorum, and unknown owners exactly as recorded", () => {
  const minutes = computeBoardMinutes(parseDocumentProfile(platformProfile), sampleMinutes);
  assert.equal(minutes.status, "draft");
  assert.deepEqual(minutes.quorum, { met: true, present: 4, required: 3 }, "proxies count, guests and absentees do not");
  assert.deepEqual(minutes.decisions.map(({ number, status }) => [number, status]), [
    ["2026-09-01", "adopted"],
    ["2026-09-02", "adopted"],
    ["2026-09-03", "proposed"],
    ["2026-09-04", "deferred"],
  ]);
  const unowned = minutes.commitments[2];
  assert.equal(unowned.owner, null, "a missing owner stays unknown");
  assert.equal(unowned.dueDate, null, "a missing due date stays unknown");
  assert.deepEqual(minutes.warnings.map((warning) => warning.en), [
    "Resolution 2026-09-04 cites no source.",
    'Commitment "Ventiler le poste entretien du budget 2027": due date unknown.',
    'Commitment "Obtenir trois offres de service pour l\'étude du fonds de prévoyance": owner unknown.',
    'Commitment "Obtenir trois offres de service pour l\'étude du fonds de prévoyance": due date unknown.',
    'Commitment "Obtenir trois offres de service pour l\'étude du fonds de prévoyance" cites no source.',
  ]);
});

test("board minutes flag quorum gaps, contradictions, and unlisted sources", () => {
  const profile = parseDocumentProfile(platformProfile);
  const input = clone(sampleMinutes);
  input.quorum = { present: 6, required: 5 };
  input.decisions[0].source_ref = "NOPE";
  const warnings = computeBoardMinutes(profile, input).warnings.map((warning) => warning.en);
  assert.ok(warnings.includes("Stated attendance (6) does not match the recorded attendees (4)."));
  assert.ok(warnings.includes("Resolution 2026-09-01 cites an unlisted source (NOPE)."));
  assert.equal(computeBoardMinutes(profile, input).quorum.met, true, "the stated count is kept, not overwritten");

  delete input.quorum;
  assert.ok(
    computeBoardMinutes(profile, input).warnings.some((warning) => warning.en.startsWith("Required quorum not stated")),
  );
  const short = clone(sampleMinutes);
  short.quorum = { required: 5 };
  assert.equal(computeBoardMinutes(profile, short).quorum.met, false);
});

test("adopted minutes require the adoption reference; malformed records are rejected", () => {
  const profile = parseDocumentProfile(platformProfile);
  assert.throws(() => computeBoardMinutes(profile, { ...sampleMinutes, status: "adopted" }), /adoption\.date/);
  assert.throws(() => computeBoardMinutes(profile, { ...sampleMinutes, attendees: [] }), CompanyDocumentError);
  assert.throws(
    () => computeBoardMinutes(profile, { ...sampleMinutes, decisions: [{ status: "approved", text: "x" }] }),
    /decisions\[0\]\.status/,
  );
  const adopted = computeBoardMinutes(profile, {
    ...sampleMinutes,
    adoption: { date: "2026-10-22", reference: "Résolution 2026-10-01" },
    status: "adopted",
  });
  assert.deepEqual(adopted.adoption, { date: "2026-10-22", reference: "Résolution 2026-10-01" });
});

test("renders a branded bilingual procès-verbal with every ledger section", async () => {
  const { pdf, provenance } = await renderCompanyBoardMinutesPdf({
    loadFonts,
    profile: platformProfile,
    source: sampleMinutes,
  });
  const { text } = await pdfText(pdf);
  for (const expected of [
    "Procès-verbal",
    "Minutes",
    "Réunion ordinaire du conseil d'administration",
    "4 présents / 3 requis — atteint",
    "Proposée · Proposed",
    "Reportée · Deferred",
    "Inconnu",
    "Unknown",
    "Partage des coûts du dégât d'eau",
    "BROUILLON · DRAFT",
    "Draft for board review. It is not adopted",
    provenance.sourceDigest.slice(0, 19),
  ]) {
    assert.ok(text.includes(expected), `PDF text should include ${JSON.stringify(expected)}`);
  }
  assert.ok(text.includes("CONFIDENTIEL · CONFIDENTIAL"), "confidential minutes are marked in the footer");
});

test("font files are identified by their real family, weight, style, and Latin coverage", () => {
  assert.deepEqual(readFontFaceInfo(bundledFont("inter-400-italic.ttf")), {
    family: "Inter", italic: true, latin: true, weight: 400,
  });
  assert.deepEqual(readFontFaceInfo(bundledFont("playfair-display-600-normal.ttf")), {
    family: "Playfair Display", italic: false, latin: true, weight: 600,
  });
  assert.equal(readFontFaceInfo(new TextEncoder().encode("wOF2 not a truetype file")), null);
});

test("only TrueType-flavoured fonts are embeddable; woff2 and CFF would be silently replaced", () => {
  assert.equal(isEmbeddableFont(bundledFont("inter-400-normal.ttf")), true);
  assert.equal(isEmbeddableFont(new TextEncoder().encode("wOF2\u0000\u0001\u0000\u0000xxxx")), false);
  const cff = bundledFont("inter-400-normal.ttf").slice();
  cff.set([0x4f, 0x54, 0x54, 0x4f], 0); // 'OTTO'
  assert.equal(isEmbeddableFont(cff), false);
});

test("a font folder scan groups faces by family", async () => {
  const families = await scanFontDirs([join(consoleRoot, PDF_FONT_PUBLIC_DIR)], mkdtempSync(join(tmpdir(), "company-fonts-")));
  const inter = families.find((family) => family.family === "Inter");
  assert.deepEqual(
    inter?.faces.map(({ italic, weight }) => `${weight}${italic ? "i" : ""}`).sort(),
    ["400", "400i", "500", "600"],
  );
  assert.ok(families.some((family) => family.family === "Playfair Display"));
});

test("Calibri resolves to its metric-compatible Google substitute, downloaded once as TrueType", async () => {
  const options = libraryOptions();
  options.network = true;
  const requested = [];
  // Stand-in download: any TrueType bytes will do for the resolution logic.
  options.fetchBytes = async (url) => {
    requested.push(url);
    return url.includes("/carlito@") ? bundledFont("inter-400-normal.ttf") : null;
  };
  const library = await openFontLibrary(options);
  const { resolution, fonts } = await resolveFontFamily("Calibri", library, options);
  assert.deepEqual(resolution, {
    fallback: false, family: "Carlito", origin: "google", requested: "Calibri", substitutedFor: "Calibri",
  });
  assert.ok(requested.every((url) => url.endsWith(".ttf")), "never woff2");
  assert.ok(existsSync(join(options.cacheDir, "google", "carlito", "latin-400-normal.ttf")), "download is cached");
  assert.equal(fonts.length, 7, "every weight and style the blocks use is registered");
});

test("every weight the blocks use maps to the nearest real face", async () => {
  const options = libraryOptions();
  const library = await openFontLibrary(options);
  const faces = await loadFamilyFaces(library.find("Playfair Display"), options);
  const byFace = new Map(faces.map((face) => [`${face.fontWeight}${face.fontStyle === "italic" ? "i" : ""}`, face.src]));
  assert.deepEqual([...byFace.keys()], ["300", "400", "400i", "500", "600", "700", "700i"]);
  const regular = bundledFont("playfair-display-400-normal.ttf");
  const semibold = bundledFont("playfair-display-600-normal.ttf");
  assert.deepEqual(byFace.get("300"), regular);
  assert.deepEqual(byFace.get("500"), semibold, "ties go to the heavier face");
  assert.deepEqual(byFace.get("700"), semibold);
});

test("profile typography: declared family, explicit roles, and the Velora default", () => {
  const baseline = parseDocumentProfile(platformProfile).typography;
  assert.deepEqual(baseline, { body: "Calibri", display: "Calibri", titleWeight: 300 }, "title_style says light");
  const custom = clone(platformProfile);
  custom.brand.typography = { body_family: "Liberation Mono", display_family: "Liberation Sans", title_weight: 700 };
  assert.deepEqual(parseDocumentProfile(custom).typography, {
    body: "Liberation Mono", display: "Liberation Sans", titleWeight: 700,
  });
  const bare = clone(platformProfile);
  delete bare.brand.typography;
  assert.deepEqual(
    parseDocumentProfile(bare).typography,
    { body: "Calibri", display: "Calibri", titleWeight: 300 },
    "adapted company profiles carry no typography and get the Velora baseline",
  );
});

test("font overrides change the rendered families without editing the profile", async () => {
  const { pdf, fonts } = await renderCompanyInvoicePdf({
    loadFonts,
    profile: platformProfile,
    source: sampleInvoice,
    typography: { body: "Inter", display: "Playfair Display" },
  });
  assert.equal(fonts.body.family, "Inter");
  assert.equal(fonts.display.family, "Playfair Display");
  assert.match(new TextDecoder("latin1").decode(pdf), /PlayfairDisplay/);
});

test("the terminal document style renders the Velora invoice layout; unknown styles stay editorial", async () => {
  const terminal = clone(platformProfile);
  terminal.brand.document_style = "terminal";
  assert.equal(parseDocumentProfile(terminal).documentStyle, "terminal");
  const odd = clone(platformProfile);
  odd.brand.document_style = "neon";
  assert.equal(parseDocumentProfile(odd).documentStyle, "editorial");

  const { pdf, document: invoice } = await renderCompanyInvoicePdf({ loadFonts, profile: terminal, source: sampleInvoice });
  assert.equal(invoice.totalCents, 136_924, "the style changes layout, never the amounts");
  const { text } = await pdfText(pdf);
  for (const expected of ["[ FACTURE / INVOICE - GV-2026-0142 ]", "[ ÉMETTEUR / FROM ]", "TOTAL DÛ / TOTAL DUE", "1 369,24 $"]) {
    assert.ok(text.includes(expected), `terminal PDF should include ${JSON.stringify(expected)}`);
  }
  const editorial = await pdfText((await renderCompanyInvoicePdf({ loadFonts, profile: platformProfile, source: sampleInvoice, style: "editorial" })).pdf);
  assert.ok(!editorial.text.includes("[ FACTURE"), "the editorial layout has no bracketed header");
});

test("invoice-only typography reaches invoices and never the procès-verbal", async () => {
  const profile = clone(platformProfile);
  profile.invoice_format.typography = { body_family: "Inter", display_family: "Playfair Display", title_weight: 600 };
  const parsed = parseDocumentProfile(profile);
  assert.deepEqual(parsed.invoiceTypography, { body: "Inter", display: "Playfair Display", titleWeight: 600 });
  assert.deepEqual(parsed.typography, { body: "Calibri", display: "Calibri", titleWeight: 300 }, "house typography unchanged");

  const invoice = await renderCompanyInvoicePdf({ loadFonts, profile, source: sampleInvoice });
  assert.equal(invoice.fonts.display.requested, "Playfair Display");
  const minutes = await renderCompanyBoardMinutesPdf({ loadFonts, profile, source: sampleMinutes });
  assert.equal(minutes.fonts.body.requested, "Calibri", "minutes keep the house font");
  assert.equal(minutes.fonts.display.requested, "Calibri");

  assert.deepEqual(
    parseDocumentProfile(platformProfile).invoiceTypography,
    parsed.typography,
    "without invoice typography, invoices use the house font",
  );
});
