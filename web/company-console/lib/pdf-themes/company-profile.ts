import type { DocumentBrand, InvoiceProfile } from "@/lib/company-documents/invoice-model";
import type { PdfcnTheme } from "@/types/pdf-themes";

import { defaultPrimitives } from "./primitives";

export const mixHex = (from: string, to: string, weight: number): string => {
  const channel = (hex: string, offset: number) => Number.parseInt(hex.slice(offset, offset + 2), 16);
  const blend = (offset: number) =>
    Math.round(channel(from, offset) * (1 - weight) + channel(to, offset) * weight)
      .toString(16)
      .padStart(2, "0");
  return `#${blend(1)}${blend(3)}${blend(5)}`;
};

const themeColors = (colors: DocumentBrand["colors"]): PdfcnTheme["colors"] => ({
  accent: colors.accent,
  background: colors.paper,
  // Hairline rules sit between the ivory header band and the grey labels.
  border: mixHex(colors.muted, colors.subtle, 0.35),
  destructive: colors.alert,
  foreground: colors.ink,
  info: colors.subtle,
  muted: colors.muted,
  mutedForeground: colors.subtle,
  primary: colors.accent,
  primaryForeground: colors.paper,
  success: colors.accent,
  warning: colors.review,
});

/**
 * pdfcn sizes every component from these tokens (footers from `xs`, badges
 * from `xs`/`sm`, hairlines and badge borders from `spacing[0.5]`). The
 * default scale (10–36 pt, 2 pt rules) is built for 12 pt body copy; company
 * documents set 9 pt body text, so the scale steps down with it and rules
 * become hairlines. Titles set their own display sizes.
 */
export const documentPrimitives: PdfcnTheme["primitives"] = {
  ...defaultPrimitives,
  spacing: { ...defaultPrimitives.spacing, 0.5: 0.75 },
  typography: {
    "2xl": 22,
    "3xl": 34,
    base: 10.5,
    lg: 13,
    sm: 8.5,
    xl: 16,
    xs: 7.5,
  },
};

/**
 * pdfcn theme for a company's resolved document profile: the brand palette
 * drives every semantic token and the profile's typography (resolved through
 * the font library) sets the body and display families.
 */
export const companyProfileTheme = (
  profile: InvoiceProfile,
  /** Family names as registered by the font library (after any substitution). */
  families: { body: string; display: string },
): PdfcnTheme => ({
  colors: themeColors(profile.brand.colors),
  name: `company-${profile.profileId}`,
  page: {
    orientation: "portrait",
    // pdfcn spells sizes in capitals; Forme's <Page> takes the profile value.
    size: profile.pageSize === "A4" ? "A4" : profile.pageSize === "Legal" ? "LEGAL" : "LETTER",
  },
  primitives: documentPrimitives,
  spacing: {
    componentGap: 12,
    page: {
      marginBottom: 44,
      marginLeft: 54,
      marginRight: 54,
      marginTop: 38,
    },
    paragraphGap: 6,
    sectionGap: 22,
  },
  typography: {
    body: {
      fontFamily: families.body,
      fontSize: 9,
      lineHeight: 1.45,
    },
    heading: {
      fontFamily: families.display,
      fontSize: {
        h1: 34,
        h2: 24,
        h3: 18,
        h4: 14,
        h5: 12,
        h6: 10,
      },
      fontWeight: profile.typography.titleWeight,
      lineHeight: 1.1,
    },
  },
});
