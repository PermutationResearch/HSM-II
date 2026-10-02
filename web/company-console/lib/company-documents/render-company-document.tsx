import { renderDocument } from "@formepdf/core";
import type { FontRegistration } from "@formepdf/react";

import type { JsonValue } from "@/app/lib/json-value";
import { CompanyBoardMinutesDocument } from "@/components/pdf/blocks/company-board-minutes/company-board-minutes";
import { CompanyInvoiceDocument } from "@/components/pdf/blocks/company-invoice/company-invoice";
import { CompanyInvoiceTerminalDocument } from "@/components/pdf/blocks/company-invoice-terminal/company-invoice-terminal";

import { computeBoardMinutes } from "./board-minutes-model";
import type { BoardMinutesInput, ComputedBoardMinutes } from "./board-minutes-model";
import { computeInvoice, parseDocumentProfile, unwrapDocumentProfile } from "./invoice-model";
import type { ComputedInvoice, DocumentStyle, InvoiceInput, InvoiceProfile } from "./invoice-model";
import { documentProvenance } from "./provenance";
import type { DocumentProvenance } from "./provenance";

/** Resolution of one requested family, as reported by the font loader. */
export interface ResolvedFont {
  requested: string;
  family: string;
  origin: string;
  substitutedFor?: string;
  fallback: boolean;
}

export interface LoadedDocumentFonts {
  fonts: FontRegistration[];
  body: ResolvedFont;
  display: ResolvedFont;
}

/** Supplied by the environment: the Node font library, or a browser loader. */
export type DocumentFontLoader = (families: { body: string; display: string }) => Promise<LoadedDocumentFonts>;

interface RenderCompanyDocumentInput<Input> {
  /** Raw profile or the `GET …/document-profile` response, as decoded JSON. */
  profile: JsonValue;
  /** The document record; its canonical JSON is the recorded source digest. */
  source: Input;
  loadFonts: DocumentFontLoader;
  /** Try other families without editing the profile. */
  typography?: { body?: string; display?: string };
  /** Try another layout family without editing the profile. */
  style?: DocumentStyle;
  logoSrc?: string;
}

export interface RenderedCompanyDocument<Computed> {
  pdf: Uint8Array;
  document: Computed;
  provenance: DocumentProvenance;
  fonts: { body: ResolvedFont; display: ResolvedFont };
}

type DocumentKind = "invoice" | "board_minutes";

/**
 * The profile as one document sees it: invoices take `invoice_format.typography`
 * when set, every other document the house typography; then any override.
 */
const profileForDocument = (
  profile: InvoiceProfile,
  kind: DocumentKind,
  override: { body?: string; display?: string } | undefined,
  style: DocumentStyle | undefined,
): InvoiceProfile => {
  const base = kind === "invoice" ? profile.invoiceTypography : profile.typography;
  return {
    ...profile,
    documentStyle: style ?? profile.documentStyle,
    typography: {
      ...base,
      body: override?.body ?? base.body,
      display: override?.display ?? override?.body ?? base.display,
    },
  };
};

const prepare = async (
  profileJson: JsonValue,
  kind: DocumentKind,
  input: { loadFonts: DocumentFontLoader; typography?: { body?: string; display?: string }; style?: DocumentStyle },
) => {
  const profile = profileForDocument(parseDocumentProfile(profileJson), kind, input.typography, input.style);
  const loaded = await input.loadFonts({ body: profile.typography.body, display: profile.typography.display });
  return {
    families: { body: loaded.body.family, display: loaded.display.family },
    fonts: loaded.fonts,
    profile,
    resolved: { body: loaded.body, display: loaded.display },
  };
};

export const renderCompanyInvoicePdf = async ({
  profile: profileJson,
  source,
  loadFonts,
  typography,
  style,
  logoSrc,
}: RenderCompanyDocumentInput<InvoiceInput & JsonValue>): Promise<RenderedCompanyDocument<ComputedInvoice>> => {
  const { profile, families, fonts, resolved } = await prepare(profileJson, "invoice", { loadFonts, style, typography });
  const invoice = computeInvoice(profile, source);
  const provenance = await documentProvenance(unwrapDocumentProfile(profileJson), source);
  const props = { families, fonts, invoice, logoSrc, provenance };
  const pdf = await renderDocument(
    profile.documentStyle === "terminal" ? <CompanyInvoiceTerminalDocument {...props} /> : <CompanyInvoiceDocument {...props} />,
  );
  return { document: invoice, fonts: resolved, pdf, provenance };
};

export const renderCompanyBoardMinutesPdf = async ({
  profile: profileJson,
  source,
  loadFonts,
  typography,
  logoSrc,
}: RenderCompanyDocumentInput<BoardMinutesInput & JsonValue>): Promise<RenderedCompanyDocument<ComputedBoardMinutes>> => {
  const { profile, families, fonts, resolved } = await prepare(profileJson, "board_minutes", { loadFonts, typography });
  const minutes = computeBoardMinutes(profile, source);
  const provenance = await documentProvenance(unwrapDocumentProfile(profileJson), source);
  const pdf = await renderDocument(
    <CompanyBoardMinutesDocument minutes={minutes} provenance={provenance} fonts={fonts} families={families} logoSrc={logoSrc} />,
  );
  return { document: minutes, fonts: resolved, pdf, provenance };
};
