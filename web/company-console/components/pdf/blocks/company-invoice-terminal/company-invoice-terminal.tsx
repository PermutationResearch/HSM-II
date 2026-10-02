import { Document, Page } from "@formepdf/react";
import type { FontRegistration } from "@formepdf/react";

import { both } from "@/components/pdf/blocks/company-shared/company-document-parts";
import {
  Table,
  TableBody,
  TableCell,
  TableHeader,
  TableRow,
} from "@/components/pdf/table/table";
import { PdfcnThemeProvider, usePdfcnTheme } from "@/components/pdf/theme-provider";
import { PdfWatermark } from "@/components/pdf/watermark/watermark";
import type { BilingualText } from "@/lib/company-documents/document-fields";
import {
  formatMoney,
  formatPercent,
  formatQuantity,
  invoiceTermsParagraphs,
} from "@/lib/company-documents/invoice-model";
import type { ComputedInvoice } from "@/lib/company-documents/invoice-model";
import type { DocumentProvenance } from "@/lib/company-documents/provenance";
import { shortDigest } from "@/lib/company-documents/provenance";
import { Image, Text, View } from "@/lib/pdf-primitives";
import type { Style } from "@/lib/pdf-primitives";
import { companyTerminalTheme, TERMINAL_PAGE_BACKGROUND, TERMINAL_PALETTE as C } from "@/lib/pdf-themes/company-terminal";
import type { Style as CellStyle } from "@/types/pdf-components";

export interface CompanyInvoiceTerminalDocumentProps {
  invoice: ComputedInvoice;
  provenance: DocumentProvenance;
  fonts: FontRegistration[];
  /** Family names the fonts are registered under (from the font library). */
  families: { body: string; display: string };
  /** Data URI or URL of the company logo; a monogram tile is drawn when absent. */
  logoSrc?: string;
}

/** "fr / en" on one line, the way the Velora invoices pair their labels. */
const slash = (label: BilingualText) => (label.fr === label.en ? label.fr : `${label.fr} / ${label.en}`);

/** `[ ÉMETTEUR / FROM ]` section label in the accent colour. */
const Bracket = ({ children, style }: { children: string; style?: Style }) => (
  <Text style={{ color: C.accent, fontSize: 7.5, fontWeight: 700, marginBottom: 3, textTransform: "uppercase", ...style }}>
    {`[ ${children} ]`}
  </Text>
);

// Forme draws border styles and SVG dash arrays solid, so dashed and dotted
// rules are rows of short segments.
const CONTENT_WIDTH = 524;
const DASH = { dashed: { gap: 3, length: 4 }, dotted: { gap: 2, length: 1 } };
const Rule = ({ variant = "dashed", width = CONTENT_WIDTH }: { variant?: "dashed" | "dotted"; width?: number }) => {
  const { gap, length } = DASH[variant];
  // Dotted hairline segments round up slightly when drawn; leave one of slack.
  const count = Math.floor((width + gap) / (length + gap)) - (variant === "dotted" ? 1 : 0);
  return (
    <View style={{ flexDirection: "row", height: 0.75, width }}>
      {Array.from({ length: count }, (_, index) => (
        <View key={index} style={{ backgroundColor: C.rule, height: 0.75, marginRight: gap, width: length }} />
      ))}
    </View>
  );
};

const Masthead = ({ invoice, logoSrc }: { invoice: ComputedInvoice; logoSrc?: string }) => {
  const theme = usePdfcnTheme();
  const { brand, currency, primaryLanguage } = invoice.profile;
  const money = formatMoney(invoice.totalCents, currency, primaryLanguage);
  const meta = [
    { key: "DATE", value: invoice.issueDate },
    ...(invoice.dueDate ? [{ key: "ÉCHÉANCE / DUE", value: invoice.dueDate }] : []),
    ...(invoice.profile.paymentTermsLabel ? [{ key: "CONDITIONS / TERMS", value: invoice.profile.paymentTermsLabel }] : []),
  ];
  const [wordmark, ...rest] = brand.wordmark.split(/\s+(?=INC\.?$|IMMOBILIER)/i);
  return (
    <View style={{ alignItems: "flex-start", flexDirection: "row", marginBottom: 12 }}>
      {logoSrc ? (
        <Image src={logoSrc} width={40} height={40} alt={brand.displayName} style={{ marginRight: 10 }} />
      ) : (
        <View style={{ alignItems: "center", backgroundColor: C.text, height: 40, justifyContent: "center", marginRight: 10, width: 40 }}>
          <Text style={{ color: C.page, fontFamily: theme.typography.heading.fontFamily, fontSize: 14, fontWeight: 700 }}>
            {brand.monogram}
          </Text>
        </View>
      )}
      <View style={{ flex: 1 }}>
        <Text style={{ color: C.text, fontFamily: theme.typography.heading.fontFamily, fontSize: 18, fontWeight: 700, lineHeight: 1.05 }}>
          {wordmark}
        </Text>
        <Text style={{ color: C.text, fontFamily: theme.typography.heading.fontFamily, fontSize: 6.5, fontWeight: 700, marginTop: 2 }}>
          {rest.join(" ") || brand.legalName.toUpperCase()}
        </Text>
        {brand.tagline ? (
          <Text style={{ color: C.textSecondary, fontSize: 7, marginTop: 4 }}>{brand.tagline.fr}</Text>
        ) : null}
      </View>
      <View style={{ alignItems: "flex-end", width: 250 }}>
        <Text style={{ color: C.accent, fontSize: 11, fontWeight: 700 }}>
          {`[ ${slash(invoice.profile.title)} - ${invoice.invoiceNumber} ]`}
        </Text>
        <Text style={{ color: C.text, fontSize: 8.5, fontWeight: 700, marginTop: 3 }}>
          {`TOTAL DÛ / TOTAL DUE   ${money} ${currency}`}
        </Text>
        {meta.map((row) => (
          <View key={row.key} style={{ flexDirection: "row", justifyContent: "flex-end", marginTop: 2, width: 200 }}>
            <Text style={{ color: C.subtle, fontSize: 6.5, textAlign: "right", width: 110 }}>{row.key}</Text>
            <Text style={{ color: C.textSecondary, fontSize: 6.5, marginLeft: 12, textAlign: "right", width: 78 }}>{row.value}</Text>
          </View>
        ))}
      </View>
    </View>
  );
};

const Party = ({ label, name, lines }: { label: BilingualText; name: string; lines: string[] }) => (
  <View style={{ flex: 1, paddingRight: 20 }}>
    <Bracket>{slash(label)}</Bracket>
    <Text style={{ color: C.text, fontSize: 8, fontWeight: 700 }}>{name}</Text>
    {lines.map((line) => (
      <Text key={line} style={{ color: C.textSecondary, fontSize: 7.5, lineHeight: 1.35 }}>{line}</Text>
    ))}
  </View>
);

const ReviewBox = ({ warnings }: { warnings: BilingualText[] }) =>
  warnings.length === 0 ? null : (
    <View style={{ backgroundColor: C.reviewPanel, borderLeftColor: C.review, borderLeftWidth: 2, marginTop: 12, paddingHorizontal: 10, paddingVertical: 7 }}>
      <Bracket style={{ color: C.review }}>À vérifier avant l'envoi / Review before sending</Bracket>
      {warnings.map((warning) => (
        <Text key={warning.en} style={{ color: C.text, fontSize: 7, lineHeight: 1.4 }}>{`${warning.fr} / ${warning.en}`}</Text>
      ))}
    </View>
  );

const CELL: CellStyle = { paddingHorizontal: 6, paddingVertical: 6 };
// pdfcn's minimal table pads itself vertically; these tables stack flush between rules.
const TABLE: CellStyle = { marginBottom: 0, marginTop: 0, paddingVertical: 0 };

const LineItems = ({ invoice }: { invoice: ComputedInvoice }) => {
  const { currency, primaryLanguage } = invoice.profile;
  const money = (cents: number) => formatMoney(cents, currency, primaryLanguage);
  const header = (label: string, align: "left" | "right", width?: number) => (
    <TableCell header align={align} width={width} style={CELL}>
      <Text style={{ color: C.subtle, fontSize: 6.5, fontWeight: 700 }}>{label}</Text>
    </TableCell>
  );
  // pdfcn tables lay out their direct rows, so each line is its own table and
  // the dashed separators sit between them, as on the Velora invoices.
  return (
    <View>
      <Table variant="minimal" style={TABLE}>
        <TableHeader>
          <TableRow header style={{ backgroundColor: C.panel }}>
            {header("DESCRIPTION", "left")}
            {header("QTÉ", "right", 44)}
            {header("PRIX UNIT.", "right", 82)}
            {header("MONTANT", "right", 88)}
          </TableRow>
        </TableHeader>
      </Table>
      {invoice.lines.map((line, index) => (
        <View key={`${index}-${line.description}`} wrap={false}>
          <Table variant="minimal" style={TABLE}>
            <TableBody>
              <TableRow style={{ borderBottomWidth: 0 }}>
                <TableCell style={CELL}>
                  <View>
                    <Text style={{ color: C.text, fontSize: 7.5, fontWeight: 700, lineHeight: 1.3 }}>{line.description}</Text>
                    {[line.label ? slash(line.label) : null, line.detail]
                      .filter((part): part is string => part !== null)
                      .map((part) => (
                        <Text key={part} style={{ color: C.subtle, fontSize: 6.5, lineHeight: 1.3, marginTop: 1 }}>{part}</Text>
                      ))}
                  </View>
                </TableCell>
                <TableCell align="right" width={44} style={CELL}>
                  <Text style={{ color: C.text, fontSize: 7.5 }}>{formatQuantity(line.quantity, primaryLanguage)}</Text>
                </TableCell>
                <TableCell align="right" width={82} style={CELL}>
                  <Text style={{ color: C.text, fontSize: 7.5 }}>{money(line.unitPriceCents)}</Text>
                </TableCell>
                <TableCell align="right" width={88} style={CELL}>
                  <Text style={{ color: C.text, fontSize: 7.5 }}>{money(line.amountCents)}</Text>
                </TableCell>
              </TableRow>
            </TableBody>
          </Table>
          <Rule />
        </View>
      ))}
    </View>
  );
};

const Totals = ({ invoice }: { invoice: ComputedInvoice }) => {
  const { currency, primaryLanguage, showShipping } = invoice.profile;
  const money = (cents: number) => formatMoney(cents, currency, primaryLanguage);
  const rows = [
    { key: "SOUS-TOTAL / SUBTOTAL", value: money(invoice.subtotalCents) },
    ...invoice.taxes.map((tax) => ({
      key: `${slash(tax.label).toUpperCase()} (${formatPercent(tax.ratePercent, primaryLanguage)})`,
      value: money(tax.amountCents),
    })),
    ...(showShipping ? [{ key: "EXPÉDITION / SHIPPING", value: money(invoice.shippingCents) }] : []),
  ];
  return (
    <View wrap={false} style={{ flexDirection: "row", marginTop: 16 }}>
      <View style={{ flex: 1 }} />
      <View style={{ width: 270 }}>
        {rows.map((row) => (
          <View key={row.key}>
            <View style={{ flexDirection: "row", paddingHorizontal: 6, paddingVertical: 5 }}>
              <Text style={{ color: C.subtle, flex: 1, fontSize: 7, textAlign: "right" }}>{row.key}</Text>
              <Text style={{ color: C.text, fontSize: 7.5, textAlign: "right", width: 90 }}>{row.value}</Text>
            </View>
            <Rule variant="dotted" width={270} />
          </View>
        ))}
        <View style={{ backgroundColor: C.panel, flexDirection: "row", paddingHorizontal: 6, paddingVertical: 6 }}>
          <Text style={{ color: C.accent, flex: 1, fontSize: 7.5, fontWeight: 700, textAlign: "right" }}>TOTAL DÛ / TOTAL DUE</Text>
          <Text style={{ color: C.accent, fontSize: 8, fontWeight: 700, textAlign: "right", width: 90 }}>
            {money(invoice.totalCents)}
          </Text>
        </View>
      </View>
    </View>
  );
};

const Section = ({ label, lines, emphasis }: { label: string; lines: string[]; emphasis?: string }) => (
  <View wrap={false} style={{ marginTop: 16 }}>
    <Rule />
    <View style={{ paddingVertical: 7 }}>
      <Bracket>{label}</Bracket>
      {lines.map((line) => (
        <Text key={line} style={{ color: C.textSecondary, fontSize: 7, lineHeight: 1.4 }}>{line}</Text>
      ))}
      {emphasis ? <Text style={{ color: C.text, fontSize: 7, fontWeight: 700, lineHeight: 1.4 }}>{emphasis}</Text> : null}
    </View>
    <Rule />
  </View>
);

const CompanyInvoiceTerminalContent = ({ invoice, provenance, fonts, logoSrc }: CompanyInvoiceTerminalDocumentProps) => {
  const theme = usePdfcnTheme();
  const { profile } = invoice;
  const { brand, payment, terms, footer } = profile;
  const margins = theme.spacing.page;
  const fromLines = [...brand.addressLines, ...[brand.phone, brand.email].filter((v): v is string => v !== null)];
  const billTo = invoice.billTo;
  const billToLines = [
    ...billTo.addressLines,
    ...[billTo.phone, billTo.email].filter((v): v is string => v !== null),
    ...(invoice.reference ? [`Réf. / Ref. ${invoice.reference}`] : []),
  ];
  const paymentLines = [payment.method, payment.payee]
    .filter((line): line is BilingualText => line !== null)
    .map(slash);
  const termLines = invoiceTermsParagraphs(invoice).flatMap((line) => [line.fr, line.en]);
  const contact = [brand.phone, brand.email].filter((v): v is string => v !== null).join(" | ");

  return (
    <Document
      // Forme writes Info strings without PDFDocEncoding, so keep separators ASCII.
      title={`${both(profile.title, " / ")} ${invoice.invoiceNumber} - ${brand.displayName}`}
      author={brand.legalName}
      creator="Company OS"
      lang={profile.primaryLanguage}
      fonts={fonts}
      style={{ color: C.text, fontFamily: theme.typography.body.fontFamily, fontSize: theme.typography.body.fontSize }}
    >
      <Page
        size={profile.pageSize}
        margin={{ bottom: margins.marginBottom, left: margins.marginLeft, right: margins.marginRight, top: margins.marginTop }}
        backgroundImage={TERMINAL_PAGE_BACKGROUND}
        backgroundSize="fill"
      >
        {invoice.status === "draft" ? (
          <PdfWatermark text="BROUILLON / DRAFT" color="warning" opacity={0.08} fontSize={62} />
        ) : null}
        <Masthead invoice={invoice} logoSrc={logoSrc} />
        <Rule />
        <View style={{ flexDirection: "row", marginTop: 14 }}>
          <Party label={profile.fromLabel} name={brand.legalName} lines={fromLines} />
          <Party label={profile.billToLabel} name={billTo.name} lines={billToLines} />
        </View>
        <ReviewBox warnings={invoice.warnings} />
        <View style={{ marginTop: 14 }}>
          <Rule />
          <LineItems invoice={invoice} />
        </View>
        <Totals invoice={invoice} />
        {paymentLines.length > 0 ? <Section label={slash(payment.label)} lines={paymentLines} /> : null}
        <Section
          label={slash(terms.label)}
          lines={termLines}
          emphasis={contact ? `Questions : ${contact}` : undefined}
        />
        {footer.thankYou ? (
          <Text style={{ color: C.text, fontSize: 7, fontWeight: 700, marginTop: 14, textAlign: "center" }}>
            {slash(footer.thankYou)}
          </Text>
        ) : null}
        <Text style={{ color: C.subtle, fontSize: 5.5, marginTop: 6, textAlign: "center" }}>
          {`Profil / Profile ${profile.profileId} ${shortDigest(provenance.profileDigest)}  ·  Source ${shortDigest(provenance.sourceDigest)}  ·  {{pageNumber}} / {{totalPages}}`}
        </Text>
      </Page>
    </Document>
  );
};

/** Dark monospace invoice after the Gestion Velora invoices 110–113. */
export const CompanyInvoiceTerminalDocument = (props: CompanyInvoiceTerminalDocumentProps) => (
  <PdfcnThemeProvider theme={companyTerminalTheme(props.invoice.profile, props.families)}>
    <CompanyInvoiceTerminalContent {...props} />
  </PdfcnThemeProvider>
);
