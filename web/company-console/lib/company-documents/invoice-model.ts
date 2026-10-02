/**
 * Company invoice model for branded PDFs.
 *
 * The resolved Company OS document profile
 * (`company_os.document_brand_profile.v1`) owns identity, palette, labels,
 * taxes, and terms. This module turns that profile plus one invoice request
 * into a fully computed, render-ready invoice. It never invents a commercial
 * rule: anything the profile or request does not supply becomes a visible
 * review warning instead of a guessed value.
 */

import type { JsonObject, JsonValue } from "@/app/lib/json-value";

import {
  bilingual,
  bilingualOr,
  CompanyDocumentError,
  ISO_DATE,
  isObject,
  list,
  num,
  record,
  text,
} from "./document-fields";
import type { BilingualText, Field } from "./document-fields";

export { CompanyDocumentError } from "./document-fields";
export type { BilingualText } from "./document-fields";

export const DOCUMENT_PROFILE_SCHEMA = "company_os.document_brand_profile.v1";
export const INVOICE_DOCUMENT_SCHEMA = "company_os.invoice_document.v1";

export interface ProfileTax {
  code: string;
  label: BilingualText;
  rate: number;
  ratePercent: number;
  registrationNumber: string | null;
}

export interface DocumentBrand {
  legalName: string;
  displayName: string;
  wordmark: string;
  monogram: string;
  tagline: BilingualText | null;
  addressLines: string[];
  phone: string | null;
  email: string | null;
  website: string | null;
  colors: {
    ink: string;
    paper: string;
    accent: string;
    muted: string;
    subtle: string;
    alert: string;
    alertTint: string;
    review: string;
    reviewTint: string;
  };
}

export interface DocumentTypography {
  /** Requested families; the font library resolves what is actually embedded. */
  body: string;
  display: string;
  titleWeight: number;
}

/** Gestion Velora baseline family, used when a profile states no typography. */
export const DEFAULT_TYPOGRAPHY: DocumentTypography = { body: "Calibri", display: "Calibri", titleWeight: 300 };

/**
 * Layout family for company documents: `editorial` (light, the default) or
 * `terminal` (dark monospace, as on the Gestion Velora invoices 110–113).
 */
export type DocumentStyle = "editorial" | "terminal";

export interface InvoiceProfile {
  profileId: string;
  brand: DocumentBrand;
  documentStyle: DocumentStyle;
  /** House typography for every document. */
  typography: DocumentTypography;
  /** Invoice-only typography (`invoice_format.typography`), else the house typography. */
  invoiceTypography: DocumentTypography;
  currency: string;
  primaryLanguage: string;
  pageSize: "Letter" | "A4" | "Legal";
  title: BilingualText;
  paymentTermsLabel: string | null;
  netDays: number | null;
  fromLabel: BilingualText;
  billToLabel: BilingualText;
  taxes: ProfileTax[];
  showShipping: boolean;
  shippingDefault: number;
  labor: {
    rate: number;
    minimumHours: number;
    label: BilingualText;
  } | null;
  reimbursement: {
    label: BilingualText;
    includeReceiptReference: boolean;
  } | null;
  payment: {
    label: BilingualText;
    method: BilingualText | null;
    payee: BilingualText | null;
  };
  terms: {
    label: BilingualText;
    lateFeeMonthlyPercent: number | null;
    lateFeeAnnualPercent: number | null;
    reminderDays: number[];
    suspension: BilingualText | null;
  };
  footer: {
    website: string | null;
    email: string | null;
    showStatus: boolean;
    showPageNumber: boolean;
    thankYou: BilingualText | null;
  };
}

export type InvoiceLineKind = "service" | "after_hours" | "reimbursement";

export interface InvoiceLineInput {
  kind?: InvoiceLineKind;
  description: string;
  quantity?: number;
  hours?: number;
  unit_price?: number;
  receipt_reference?: string;
  taxable?: boolean;
}

export interface InvoiceInput {
  schema: typeof INVOICE_DOCUMENT_SCHEMA;
  status?: "draft" | "issued";
  invoice_number: string;
  issue_date: string;
  due_date?: string;
  reference?: string;
  bill_to: {
    name: string;
    address_lines?: string[];
    email?: string;
    phone?: string;
  };
  lines: InvoiceLineInput[];
  shipping?: number;
  notes?: string;
}

export interface ComputedLine {
  kind: InvoiceLineKind;
  label: BilingualText | null;
  description: string;
  detail: string | null;
  quantity: number;
  unitPriceCents: number;
  amountCents: number;
  taxable: boolean;
}

export interface ComputedTax {
  code: string;
  label: BilingualText;
  ratePercent: number;
  registrationNumber: string | null;
  amountCents: number;
}

export interface ComputedInvoice {
  profile: InvoiceProfile;
  status: "draft" | "issued";
  invoiceNumber: string;
  issueDate: string;
  dueDate: string | null;
  reference: string | null;
  billTo: {
    name: string;
    addressLines: string[];
    email: string | null;
    phone: string | null;
  };
  lines: ComputedLine[];
  subtotalCents: number;
  shippingCents: number;
  taxes: ComputedTax[];
  totalCents: number;
  notes: string | null;
  warnings: BilingualText[];
}

const HEX_COLOR = /^#[0-9a-f]{6}$/i;

const color = (source: JsonObject, key: string, fallback: string): string => {
  const value = text(source[key]);
  return value && HEX_COLOR.test(value) ? value : fallback;
};

export const monogramFor = (name: string): string => {
  const initials = name
    .split(/\s+/)
    .map((word) => word.match(/\p{L}/u)?.[0] ?? "")
    .filter(Boolean)
    .join("")
    .toUpperCase();
  return initials.slice(0, 2) || "·";
};

/**
 * `family` sets both roles; `body_family` / `display_family` set one each;
 * `title_weight` wins over a `title_style` mentioning "light" (300). Anything
 * unstated comes from `fallback`.
 */
const parseTypography = (value: Field, fallback: DocumentTypography): DocumentTypography => {
  if (!isObject(value)) return fallback;
  const family = text(value.family);
  const titleWeight = num(value.title_weight);
  return {
    body: text(value.body_family) ?? family ?? fallback.body,
    display: text(value.display_family) ?? family ?? fallback.display,
    titleWeight: titleWeight !== null && titleWeight >= 100 && titleWeight <= 900
      ? titleWeight
      : /\blight\b/i.test(text(value.title_style) ?? "") ? 300 : fallback.titleWeight,
  };
};

/**
 * The profile itself, whether given raw or as the
 * `GET /api/company/companies/{id}/document-profile` response, which wraps
 * it under `document_profile`. Digests are taken over this value so both
 * forms record the same profile digest.
 */
export const unwrapDocumentProfile = (input: JsonValue): JsonObject => {
  const root = record(input);
  return isObject(root.document_profile) ? root.document_profile : root;
};

export const parseDocumentProfile = (input: JsonValue): InvoiceProfile => {
  const profile = unwrapDocumentProfile(input);
  if (profile.schema !== DOCUMENT_PROFILE_SCHEMA) {
    throw new CompanyDocumentError(
      `Expected a ${DOCUMENT_PROFILE_SCHEMA} document profile, got ${JSON.stringify(profile.schema ?? null)}.`,
    );
  }
  const brand = record(profile.brand);
  const format = record(profile.invoice_format);
  if (!isObject(profile.brand) || !isObject(profile.invoice_format)) {
    throw new CompanyDocumentError("Document profile must contain `brand` and `invoice_format` objects.");
  }

  const displayName = text(brand.display_name) ?? text(brand.legal_name);
  if (!displayName) {
    throw new CompanyDocumentError("Document profile brand has no display_name or legal_name.");
  }
  const contact = record(brand.contact);
  const colors = record(brand.colors);
  const header = record(format.header);
  const recipient = record(format.recipient);
  const totals = record(format.totals);
  const labor = record(format.labor);
  const reimbursements = record(format.reimbursements);
  const payment = record(format.payment);
  const terms = record(format.terms);
  const footer = record(format.footer);
  const page = record(format.page);

  const paymentTermsLabel = text(header.payment_terms_label);
  const netMatch = paymentTermsLabel?.match(/NET\s*(\d{1,3})/i);

  const taxes: ProfileTax[] = list(format.taxes)
    .filter(isObject)
    .flatMap((tax) => {
      const code = text(tax.code);
      const rate = num(tax.rate);
      if (!code || rate === null || rate < 0 || rate > 1) return [];
      return [{
        code,
        label: bilingualOr(tax, "label", { en: code, fr: code }),
        rate,
        ratePercent: num(tax.rate_percent) ?? Math.round(rate * 100_000) / 1000,
        registrationNumber: text(tax.registration_number),
      }];
    });

  const pageSize = text(page.size);
  const houseTypography = parseTypography(brand.typography, DEFAULT_TYPOGRAPHY);
  const laborRate = num(labor.after_hours_rate);

  return {
    billToLabel: bilingualOr(recipient, "bill_to_label", { en: "BILL TO", fr: "FACTURÉ À" }),
    brand: {
      addressLines: list(contact.address_lines)
        .map((line) => text(line))
        .filter((line): line is string => line !== null),
      colors: {
        accent: color(colors, "velora_olive", "#6F7A5F"),
        alert: color(colors, "alert_red", "#8A3D35"),
        alertTint: color(colors, "alert_tint", "#F4E3DE"),
        ink: color(colors, "ink", "#1F1E1B"),
        muted: color(colors, "warm_ivory", "#ECE6D9"),
        paper: color(colors, "white", "#FFFFFF"),
        review: color(colors, "review_amber", "#8A6426"),
        reviewTint: color(colors, "review_tint", "#F3E7CC"),
        subtle: color(colors, "warm_grey", "#858078"),
      },
      displayName,
      email: text(contact.email),
      legalName: text(brand.legal_name) ?? displayName,
      monogram: monogramFor(displayName),
      phone: text(contact.phone),
      tagline: bilingual(brand, "tagline"),
      website: text(contact.website),
      wordmark: text(brand.wordmark) ?? displayName.toUpperCase(),
    },
    currency: text(format.currency) ?? "CAD",
    footer: {
      email: text(footer.email),
      showPageNumber: footer.show_page_number !== false,
      showStatus: footer.show_status !== false,
      thankYou: bilingual(footer, "thank_you"),
      website: text(footer.website),
    },
    fromLabel: bilingualOr(recipient, "from_label", { en: "FROM", fr: "ÉMETTEUR" }),
    labor: laborRate === null ? null : {
      label: bilingualOr(labor, "label", { en: "After-hours work", fr: "Travaux hors heures" }),
      minimumHours: num(labor.minimum_hours) ?? 0,
      rate: laborRate,
    },
    netDays: netMatch ? Number(netMatch[1]) : null,
    pageSize: pageSize === "A4" || pageSize === "Legal" ? pageSize : "Letter",
    payment: {
      label: bilingualOr(payment, "label", { en: "PAYMENT", fr: "PAIEMENT" }),
      method: bilingual(payment, "method_text"),
      payee: bilingual(payment, "payee_text"),
    },
    paymentTermsLabel,
    primaryLanguage: text(format.primary_language) ?? "fr-CA",
    profileId: text(profile.profile_id) ?? "company",
    reimbursement: reimbursements.enabled === false ? null : {
      includeReceiptReference: reimbursements.include_receipt_reference === true,
      label: bilingualOr(reimbursements, "line_item_label", { en: "Reimbursement", fr: "Remboursement" }),
    },
    showShipping: totals.show_shipping === true,
    shippingDefault: num(totals.shipping_default) ?? 0,
    taxes,
    terms: {
      label: bilingualOr(terms, "label", { en: "TERMS", fr: "CONDITIONS" }),
      lateFeeAnnualPercent: num(terms.late_fee_annual_percent),
      lateFeeMonthlyPercent: num(terms.late_fee_monthly_percent),
      reminderDays: list(terms.automatic_reminders_days)
        .map((day) => num(day))
        .filter((day): day is number => day !== null),
      suspension: bilingual(terms, "suspension_text"),
    },
    documentStyle: text(brand.document_style) === "terminal" ? "terminal" : "editorial",
    invoiceTypography: parseTypography(format.typography, houseTypography),
    typography: houseTypography,
    title: {
      en: text(header.label_en) ?? "INVOICE",
      fr: text(header.label_fr) ?? "FACTURE",
    },
  };
};

const toCents = (amount: number): number => Math.round(amount * 100);

const addDays = (isoDate: string, days: number): string => {
  const date = new Date(`${isoDate}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() + days);
  return date.toISOString().slice(0, 10);
};

const requireNumber = (value: Field, field: string): number => {
  const parsed = num(value);
  if (parsed === null || parsed < 0) {
    throw new CompanyDocumentError(`${field} must be a non-negative number.`);
  }
  return parsed;
};

const computeLine = (
  profile: InvoiceProfile,
  line: InvoiceLineInput,
  index: number,
  warnings: BilingualText[],
): ComputedLine => {
  const field = `lines[${index}]`;
  const description = text(line.description);
  if (!description) throw new CompanyDocumentError(`${field}.description is required.`);
  const kind: InvoiceLineKind = line.kind ?? "service";
  const taxable = line.taxable !== false;

  if (kind === "after_hours") {
    if (!profile.labor) {
      throw new CompanyDocumentError(`${field} is after_hours but the profile has no labor rate.`);
    }
    const worked = requireNumber(line.hours ?? line.quantity, `${field}.hours`);
    const billed = Math.max(worked, profile.labor.minimumHours);
    const unitPriceCents = toCents(profile.labor.rate);
    return {
      amountCents: Math.round(billed * unitPriceCents),
      description,
      detail: billed > worked
        ? `${formatQuantity(worked, profile.primaryLanguage)} h · minimum ${formatQuantity(profile.labor.minimumHours, profile.primaryLanguage)} h`
        : null,
      kind,
      label: profile.labor.label,
      quantity: billed,
      taxable,
      unitPriceCents,
    };
  }

  const quantity = requireNumber(line.quantity ?? 1, `${field}.quantity`);
  const unitPriceCents = toCents(requireNumber(line.unit_price, `${field}.unit_price`));

  if (kind === "reimbursement") {
    if (!profile.reimbursement) {
      throw new CompanyDocumentError(`${field} is a reimbursement but the profile disables reimbursements.`);
    }
    const receipt = text(line.receipt_reference);
    if (profile.reimbursement.includeReceiptReference && !receipt) {
      warnings.push({
        en: `Reimbursement "${description}" has no receipt reference.`,
        fr: `Le remboursement « ${description} » n'a pas de référence de reçu.`,
      });
    }
    return {
      amountCents: Math.round(quantity * unitPriceCents),
      description,
      detail: receipt ? `Reçu / Receipt ${receipt}` : null,
      kind,
      label: profile.reimbursement.label,
      quantity,
      taxable,
      unitPriceCents,
    };
  }

  return {
    amountCents: Math.round(quantity * unitPriceCents),
    description,
    detail: null,
    kind: "service",
    label: null,
    quantity,
    taxable,
    unitPriceCents,
  };
};

export const computeInvoice = (profile: InvoiceProfile, input: InvoiceInput): ComputedInvoice => {
  if (input?.schema !== INVOICE_DOCUMENT_SCHEMA) {
    throw new CompanyDocumentError(`Expected a ${INVOICE_DOCUMENT_SCHEMA} invoice.`);
  }
  const invoiceNumber = text(input.invoice_number);
  if (!invoiceNumber) throw new CompanyDocumentError("invoice_number is required.");
  if (!ISO_DATE.test(input.issue_date ?? "")) {
    throw new CompanyDocumentError("issue_date must be YYYY-MM-DD.");
  }
  if (input.due_date !== undefined && !ISO_DATE.test(input.due_date)) {
    throw new CompanyDocumentError("due_date must be YYYY-MM-DD.");
  }
  const billToName = text(input.bill_to?.name);
  if (!billToName) throw new CompanyDocumentError("bill_to.name is required.");
  if (!Array.isArray(input.lines) || input.lines.length === 0) {
    throw new CompanyDocumentError("An invoice needs at least one line.");
  }

  const status = input.status === "issued" ? "issued" : "draft";
  const warnings: BilingualText[] = [];
  const lines = input.lines.map((line, index) => computeLine(profile, line, index, warnings));

  const subtotalCents = lines.reduce((sum, line) => sum + line.amountCents, 0);
  const shippingCents = toCents(
    input.shipping === undefined ? profile.shippingDefault : requireNumber(input.shipping, "shipping"),
  );
  // Shipping is part of the taxable supply unless a line says otherwise;
  // exemptions are never inferred.
  const taxableCents = lines
    .filter((line) => line.taxable)
    .reduce((sum, line) => sum + line.amountCents, 0) + shippingCents;
  // Each tax is computed on the same pre-tax base and rounded on its own,
  // as GST and QST are reported separately.
  const taxes = profile.taxes.map((tax) => ({
    amountCents: Math.round(taxableCents * tax.rate),
    code: tax.code,
    label: tax.label,
    ratePercent: tax.ratePercent,
    registrationNumber: tax.registrationNumber,
  }));
  const totalCents = subtotalCents + shippingCents
    + taxes.reduce((sum, tax) => sum + tax.amountCents, 0);

  const { brand } = profile;
  if (brand.addressLines.length === 0) {
    warnings.push({
      en: "Sender address missing from the company profile.",
      fr: "Adresse de l'émetteur absente du profil de l'entreprise.",
    });
  }
  if (!brand.email && !brand.phone) {
    warnings.push({
      en: "Sender contact (email or phone) missing from the company profile.",
      fr: "Coordonnées de l'émetteur (courriel ou téléphone) absentes du profil de l'entreprise.",
    });
  }
  const missingRegistrations = taxes.filter((tax) => !tax.registrationNumber).map((tax) => tax.code);
  if (missingRegistrations.length > 0) {
    warnings.push({
      en: `Tax registration numbers missing from the profile: ${missingRegistrations.join(", ")}.`,
      fr: `Numéros d'inscription aux taxes absents du profil : ${missingRegistrations.join(", ")}.`,
    });
  }
  if (lines.some((line) => !line.taxable)) {
    warnings.push({
      en: "One or more lines are marked tax-exempt; confirm the exemption before sending.",
      fr: "Une ou plusieurs lignes sont exemptées de taxes; confirmer l'exemption avant l'envoi.",
    });
  }

  const dueDate = input.due_date
    ?? (profile.netDays === null ? null : addDays(input.issue_date, profile.netDays));

  return {
    billTo: {
      addressLines: (input.bill_to.address_lines ?? []).map(text).filter((line): line is string => line !== null),
      email: text(input.bill_to.email),
      name: billToName,
      phone: text(input.bill_to.phone),
    },
    dueDate,
    invoiceNumber,
    issueDate: input.issue_date,
    lines,
    notes: text(input.notes),
    profile,
    reference: text(input.reference),
    shippingCents,
    status,
    subtotalCents,
    taxes,
    totalCents,
    warnings,
  };
};

/** `1 234,56 $` for fr-CA, `$1,234.56` for en-CA. */
export const formatMoney = (cents: number, currency: string, locale = "fr-CA"): string =>
  new Intl.NumberFormat(locale, { currency, style: "currency" })
    .format(cents / 100)
    // PDF fonts lack U+202F/U+00A0 glyphs in some subsets; use a plain space.
    .replace(/[  ]/g, " ");

export const formatQuantity = (quantity: number, locale = "fr-CA"): string =>
  new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format(quantity).replace(/[  ]/g, " ");

export const formatPercent = (percent: number, locale = "fr-CA"): string =>
  `${new Intl.NumberFormat(locale, { maximumFractionDigits: 3 }).format(percent)} %`;

/** The profile's late-fee, reminder, and suspension terms as bilingual sentences. */
export const invoiceTermsParagraphs = (invoice: ComputedInvoice): BilingualText[] => {
  const { terms, primaryLanguage } = invoice.profile;
  const paragraphs: BilingualText[] = [];
  if (terms.lateFeeMonthlyPercent !== null) {
    const monthly = formatPercent(terms.lateFeeMonthlyPercent, primaryLanguage);
    const annual = terms.lateFeeAnnualPercent === null
      ? null
      : formatPercent(terms.lateFeeAnnualPercent, primaryLanguage);
    paragraphs.push({
      en: `Late fee of ${terms.lateFeeMonthlyPercent}% per month${terms.lateFeeAnnualPercent === null ? "" : ` (${terms.lateFeeAnnualPercent}% per year)`} on overdue balances.`,
      fr: `Frais de retard de ${monthly} par mois${annual ? ` (${annual} par année)` : ""} sur les soldes en souffrance.`,
    });
  }
  if (terms.reminderDays.length > 0) {
    paragraphs.push({
      en: `Automatic reminders at ${terms.reminderDays.join(" and ")} days.`,
      fr: `Rappels automatiques à ${terms.reminderDays.join(" et ")} jours.`,
    });
  }
  if (terms.suspension) paragraphs.push(terms.suspension);
  return paragraphs;
};
