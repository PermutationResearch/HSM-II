import { Document, Page } from "@formepdf/react";
import type { FontRegistration } from "@formepdf/react";

import {
  BilingualParagraph,
  both,
  CompanyMasthead,
  DocumentTitle,
  footerContact,
  Label,
  ProvenanceLine,
  ReviewWarnings,
} from "@/components/pdf/blocks/company-shared/company-document-parts";
import { Divider } from "@/components/pdf/divider/divider";
import { KeyValue } from "@/components/pdf/key-value/key-value";
import { PageFooter } from "@/components/pdf/page-footer/page-footer";
import {
  Table,
  TableBody,
  TableCell,
  TableHeader,
  TableRow,
} from "@/components/pdf/table/table";
import { PdfcnThemeProvider, usePdfcnTheme } from "@/components/pdf/theme-provider";
import { PdfWatermark } from "@/components/pdf/watermark/watermark";
import type {
  BilingualText,
  ComputedInvoice,
} from "@/lib/company-documents/invoice-model";
import {
  formatMoney,
  formatPercent,
  formatQuantity,
  invoiceTermsParagraphs,
} from "@/lib/company-documents/invoice-model";
import type { DocumentProvenance } from "@/lib/company-documents/provenance";
import { Text, View } from "@/lib/pdf-primitives";
import { companyProfileTheme, mixHex } from "@/lib/pdf-themes/company-profile";
import type { Style as CellStyle } from "@/types/pdf-components";

export interface CompanyInvoiceDocumentProps {
  invoice: ComputedInvoice;
  provenance: DocumentProvenance;
  fonts: FontRegistration[];
  /** Family names the fonts are registered under (from the font library). */
  families: { body: string; display: string };
  /** Data URI or URL of the company logo; the wordmark is used when absent. */
  logoSrc?: string;
}

const TitleBlock = ({ invoice }: { invoice: ComputedInvoice }) => {
  const { profile } = invoice;
  const items = [
    { key: "No · No.", value: invoice.invoiceNumber },
    { key: "Date", value: invoice.issueDate },
    ...(invoice.dueDate ? [{ key: "Échéance · Due", value: invoice.dueDate }] : []),
    ...(profile.paymentTermsLabel ? [{ key: "Conditions · Terms", value: profile.paymentTermsLabel }] : []),
  ];
  return <DocumentTitle title={profile.title} aside={<KeyValue size="md" items={items} labelFlex={1.1} />} />;
};

const Party = ({ label, name, lines }: { label: BilingualText; name: string; lines: string[] }) => {
  const theme = usePdfcnTheme();
  return (
    <View style={{ flex: 1, paddingRight: 24 }}>
      <Label>{both(label)}</Label>
      <Text style={{ color: theme.colors.foreground, fontSize: 10, fontWeight: 600, marginBottom: 2 }}>{name}</Text>
      {lines.map((line) => (
        <Text key={line} style={{ color: theme.colors.mutedForeground, fontSize: 8.5, lineHeight: 1.45 }}>
          {line}
        </Text>
      ))}
    </View>
  );
};

const Parties = ({ invoice }: { invoice: ComputedInvoice }) => {
  const { brand, fromLabel, billToLabel } = invoice.profile;
  const fromLines = [
    ...brand.addressLines,
    ...[brand.phone, brand.email].filter((value): value is string => value !== null),
  ];
  const billTo = invoice.billTo;
  const billToLines = [
    ...billTo.addressLines,
    ...[billTo.phone, billTo.email].filter((value): value is string => value !== null),
    ...(invoice.reference ? [`Réf. · Ref. ${invoice.reference}`] : []),
  ];
  return (
    <View style={{ flexDirection: "row", marginBottom: 14 }}>
      <Party label={fromLabel} name={brand.legalName} lines={fromLines} />
      <Party label={billToLabel} name={billTo.name} lines={billToLines} />
    </View>
  );
};

// Tighter than pdfcn's default row padding so a typical invoice fits one page.
const BODY_CELL: CellStyle = { paddingVertical: 4 };

const LineItems = ({ invoice }: { invoice: ComputedInvoice }) => {
  const theme = usePdfcnTheme();
  const { brand, currency, primaryLanguage } = invoice.profile;
  const money = (cents: number) => formatMoney(cents, currency, primaryLanguage);
  // Warm-ivory header band; alternating rows get a quieter half-strength tint.
  const stripe = mixHex(brand.colors.paper, brand.colors.muted, 0.4);
  return (
    <Table variant="line">
      <TableHeader>
        <TableRow header style={{ backgroundColor: brand.colors.muted }}>
          <TableCell header>Description</TableCell>
          <TableCell header align="right" width={62}>Qté · Qty</TableCell>
          <TableCell header align="right" width={84}>Prix · Price</TableCell>
          <TableCell header align="right" width={104}>Montant · Amount</TableCell>
        </TableRow>
      </TableHeader>
      <TableBody>
        {invoice.lines.map((line, index) => (
          // Lines have no stable identity beyond their position on the invoice.
          <TableRow
            key={`${index}-${line.description}`}
            style={index % 2 === 1 ? { backgroundColor: stripe } : undefined}
          >
            <TableCell style={BODY_CELL}>
              <View>
                {line.label ? (
                  <Text style={{ color: theme.colors.primary, fontSize: 6.5, fontWeight: 500, letterSpacing: 1, marginBottom: 1.5, textTransform: "uppercase" }}>
                    {both(line.label)}
                  </Text>
                ) : null}
                <Text style={{ color: theme.colors.foreground, fontSize: 9, lineHeight: 1.35 }}>{line.description}</Text>
                {line.detail ? (
                  <Text style={{ color: theme.colors.mutedForeground, fontSize: 7.5, marginTop: 2 }}>{line.detail}</Text>
                ) : null}
              </View>
            </TableCell>
            <TableCell align="right" width={62} style={BODY_CELL}>{formatQuantity(line.quantity, primaryLanguage)}</TableCell>
            <TableCell align="right" width={84} style={BODY_CELL}>{money(line.unitPriceCents)}</TableCell>
            <TableCell align="right" width={104} style={BODY_CELL}>{money(line.amountCents)}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
};

const paymentParagraphs = (invoice: ComputedInvoice): BilingualText[] =>
  [invoice.profile.payment.method, invoice.profile.payment.payee].filter(
    (paragraph): paragraph is BilingualText => paragraph !== null,
  );

// Payment instructions share the totals row so the amount due and how to pay
// it read together; the terms then run full width underneath.
const Totals = ({ invoice }: { invoice: ComputedInvoice }) => {
  const theme = usePdfcnTheme();
  const { currency, payment, primaryLanguage, showShipping } = invoice.profile;
  const money = (cents: number) => formatMoney(cents, currency, primaryLanguage);
  const items = [
    { key: "Sous-total · Subtotal", value: money(invoice.subtotalCents) },
    ...(showShipping ? [{ key: "Livraison · Shipping", value: money(invoice.shippingCents) }] : []),
    ...invoice.taxes.map((tax) => ({
      key: `${both(tax.label)} (${formatPercent(tax.ratePercent, primaryLanguage)})`,
      value: money(tax.amountCents),
    })),
  ];
  const paragraphs = paymentParagraphs(invoice);
  return (
    <View style={{ flexDirection: "row", marginTop: 14 }} wrap={false}>
      <View style={{ flex: 1, paddingRight: 28 }}>
        {paragraphs.length > 0 ? (
          <View style={{ marginBottom: 8 }}>
            <Label>{both(payment.label)}</Label>
            {paragraphs.map((paragraph) => <BilingualParagraph key={paragraph.fr} text={paragraph} />)}
          </View>
        ) : null}
        {invoice.notes ? (
          <>
            <Label>Notes</Label>
            <Text style={{ color: theme.colors.mutedForeground, fontSize: 8.5, lineHeight: 1.45 }}>{invoice.notes}</Text>
          </>
        ) : null}
      </View>
      <View style={{ width: 236 }}>
        <KeyValue size="md" items={items} labelFlex={1.4} divided dividerThickness={0.5} dividerMargin={0} />
        <View
          style={{
            alignItems: "flex-end",
            borderTopColor: theme.colors.foreground,
            borderTopWidth: 1,
            flexDirection: "row",
            marginTop: 6,
            paddingTop: 8,
          }}
        >
          <Label style={{ color: theme.colors.foreground, flex: 1, marginBottom: 3 }}>Total dû · Total due</Label>
          <Text style={{ color: theme.colors.primary, fontFamily: theme.typography.heading.fontFamily, fontSize: 20, fontWeight: 600 }}>
            {money(invoice.totalCents)}
          </Text>
        </View>
      </View>
    </View>
  );
};


// French and English terms sit side by side (the usual Canadian bilingual
// layout); the thank-you line travels with them so it is never orphaned.
const TermsAndClosing = ({ invoice, provenance }: { invoice: ComputedInvoice; provenance: DocumentProvenance }) => {
  const theme = usePdfcnTheme();
  const paragraphs = invoiceTermsParagraphs(invoice);
  const { thankYou } = invoice.profile.footer;
  const column = (language: "fr" | "en") => (
    <View style={{ flex: 1, paddingRight: language === "fr" ? 20 : 0 }}>
      {paragraphs.map((paragraph) => (
        <Text
          key={paragraph[language]}
          style={{
            color: language === "fr" ? theme.colors.foreground : theme.colors.mutedForeground,
            fontSize: 8,
            fontStyle: language === "fr" ? "normal" : "italic",
            lineHeight: 1.4,
            marginBottom: 4,
          }}
        >
          {paragraph[language]}
        </Text>
      ))}
    </View>
  );
  return (
    <View style={{ marginTop: 10 }} wrap={false}>
      {paragraphs.length > 0 ? (
        <>
          <Label>{both(invoice.profile.terms.label)}</Label>
          <View style={{ flexDirection: "row" }}>
            {column("fr")}
            {column("en")}
          </View>
        </>
      ) : null}
      {thankYou ? (
        <Text
          style={{
            color: theme.colors.primary,
            fontSize: 7.5,
            fontWeight: 500,
            letterSpacing: 2,
            marginTop: 10,
            textAlign: "center",
          }}
        >
          {both(thankYou, "   ·   ")}
        </Text>
      ) : null}
      <ProvenanceLine
        profileId={invoice.profile.profileId}
        provenance={provenance}
        style={{ marginTop: thankYou ? 3 : 10, textAlign: "center" }}
      />
    </View>
  );
};

const CompanyInvoiceContent = ({ invoice, provenance, fonts, logoSrc }: CompanyInvoiceDocumentProps) => {
  const theme = usePdfcnTheme();
  const { profile } = invoice;
  const { brand, footer } = profile;
  const margins = theme.spacing.page;
  const footerLeft = footerContact(brand, footer.website, footer.email);
  const footerRight = [
    `${invoice.invoiceNumber}`,
    footer.showPageNumber ? "{{pageNumber}} / {{totalPages}}" : null,
  ].filter((value): value is string => value !== null).join("   ·   ");

  return (
    <Document
      // Forme writes Info strings without PDFDocEncoding, so keep separators ASCII.
      title={`${both(profile.title, " / ")} ${invoice.invoiceNumber} - ${brand.displayName}`}
      author={brand.legalName}
      subject={`${both(profile.title, " / ")} ${invoice.invoiceNumber}`}
      creator="Company OS"
      lang={profile.primaryLanguage}
      fonts={fonts}
      style={{ color: theme.colors.foreground, fontFamily: theme.typography.body.fontFamily, fontSize: theme.typography.body.fontSize }}
    >
      <Page
        size={profile.pageSize}
        margin={{ bottom: margins.marginBottom, left: margins.marginLeft, right: margins.marginRight, top: margins.marginTop }}
      >
        <PageFooter fixed variant="simple" marginTop={8} leftText={footerLeft} rightText={footerRight} />
        {invoice.status === "draft" ? (
          <PdfWatermark text="BROUILLON · DRAFT" color="warning" opacity={0.07} fontSize={62} />
        ) : null}
        <CompanyMasthead
          brand={brand}
          logoSrc={logoSrc}
          badges={footer.showStatus
            ? [invoice.status === "draft"
              ? { label: "BROUILLON · DRAFT", variant: "warning" }
              : { label: "ÉMISE · ISSUED", variant: "outline" }]
            : []}
        />
        <Divider spacing="none" thickness="thin" />
        <TitleBlock invoice={invoice} />
        <Parties invoice={invoice} />
        <ReviewWarnings warnings={invoice.warnings} tint={brand.colors.reviewTint} />
        <LineItems invoice={invoice} />
        <Totals invoice={invoice} />
        <TermsAndClosing invoice={invoice} provenance={provenance} />
      </Page>
    </Document>
  );
};

/** Branded invoice for a company's resolved Company OS document profile. */
export const CompanyInvoiceDocument = (props: CompanyInvoiceDocumentProps) => (
  <PdfcnThemeProvider theme={companyProfileTheme(props.invoice.profile, props.families)}>
    <CompanyInvoiceContent {...props} />
  </PdfcnThemeProvider>
);
