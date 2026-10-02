import type { ReactNode } from "react";

import { Badge } from "@/components/pdf/badge/badge";
import type { BadgeVariant } from "@/components/pdf/badge/badge";
import { usePdfcnTheme } from "@/components/pdf/theme-provider";
import type { BilingualText } from "@/lib/company-documents/document-fields";
import type { DocumentBrand } from "@/lib/company-documents/invoice-model";
import type { DocumentProvenance } from "@/lib/company-documents/provenance";
import { shortDigest } from "@/lib/company-documents/provenance";
import { Image, Text, View } from "@/lib/pdf-primitives";
import type { Style } from "@/lib/pdf-primitives";

/** Shared building blocks for company-branded documents (invoice, minutes). */

export const both = (label: BilingualText, separator = " · ") =>
  label.fr === label.en ? label.fr : `${label.fr}${separator}${label.en}`;

export const capitalize = (value: string) =>
  value.charAt(0).toLocaleUpperCase("fr-CA") + value.slice(1).toLocaleLowerCase("fr-CA");

/** Small tracked uppercase section label, as in the Velora deck. */
export const Label = ({ children, style }: { children: string; style?: Style }) => {
  const theme = usePdfcnTheme();
  return (
    <Text
      style={{
        color: theme.colors.mutedForeground,
        fontSize: 7,
        fontWeight: 500,
        letterSpacing: 1.4,
        marginBottom: 5,
        textTransform: "uppercase",
        ...style,
      }}
    >
      {children}
    </Text>
  );
};

/** French line, then the English rendering in muted italics. */
export const BilingualParagraph = ({ text }: { text: BilingualText }) => {
  const theme = usePdfcnTheme();
  return (
    <View style={{ marginBottom: 6 }}>
      <Text style={{ color: theme.colors.foreground, fontSize: 8.5, lineHeight: 1.45 }}>{text.fr}</Text>
      {text.en !== text.fr ? (
        <Text style={{ color: theme.colors.mutedForeground, fontSize: 8, fontStyle: "italic", lineHeight: 1.45 }}>
          {text.en}
        </Text>
      ) : null}
    </View>
  );
};

export interface MastheadBadge {
  label: string;
  variant: BadgeVariant;
}

export const CompanyMasthead = ({
  brand,
  badges,
  logoSrc,
}: {
  brand: DocumentBrand;
  badges: MastheadBadge[];
  logoSrc?: string;
}) => {
  const theme = usePdfcnTheme();
  return (
    <View style={{ alignItems: "flex-start", flexDirection: "row", marginBottom: 12 }}>
      {logoSrc ? null : (
        // Monogram tile in the flow; an absolutely positioned one would paint over text.
        <View
          style={{
            alignItems: "center",
            backgroundColor: theme.colors.muted,
            height: 26,
            justifyContent: "center",
            marginRight: 10,
            width: 26,
          }}
        >
          <Text style={{ color: theme.colors.foreground, fontFamily: theme.typography.heading.fontFamily, fontSize: 11, fontWeight: 600 }}>
            {brand.monogram}
          </Text>
        </View>
      )}
      <View style={{ flex: 1 }}>
        {logoSrc ? (
          <Image src={logoSrc} height={30} alt={brand.displayName} />
        ) : (
          <Text style={{ color: theme.colors.foreground, fontSize: 9, fontWeight: 600, letterSpacing: 2.4 }}>
            {brand.wordmark}
          </Text>
        )}
        {brand.tagline ? (
          <Text style={{ color: theme.colors.primary, fontSize: 8, fontStyle: "italic", marginTop: 4 }}>
            {both(brand.tagline, " — ")}
          </Text>
        ) : null}
      </View>
      {badges.map((badge) => (
        <View key={badge.label} style={{ marginLeft: 6 }}>
          <Badge variant={badge.variant} size="sm">
            {badge.label}
          </Badge>
        </View>
      ))}
    </View>
  );
};

/** Large Playfair French title with the English title in olive italics. */
export const DocumentTitle = ({ title, aside }: { title: BilingualText; aside?: ReactNode }) => {
  const theme = usePdfcnTheme();
  return (
    <View style={{ alignItems: "flex-end", flexDirection: "row", marginBottom: 12, marginTop: 8 }}>
      <View style={{ flex: 1 }}>
        <Text
          style={{
            color: theme.colors.foreground,
            fontFamily: theme.typography.heading.fontFamily,
            fontSize: 34,
            fontWeight: theme.typography.heading.fontWeight,
            lineHeight: 1,
          }}
        >
          {capitalize(title.fr)}
        </Text>
        {title.en !== title.fr ? (
          <Text style={{ color: theme.colors.primary, fontFamily: theme.typography.heading.fontFamily, fontSize: 16, fontStyle: "italic", marginTop: 4 }}>
            {capitalize(title.en)}
          </Text>
        ) : null}
      </View>
      {aside ? <View style={{ width: 210 }}>{aside}</View> : null}
    </View>
  );
};

/** Review box: gaps a human must resolve before the document leaves the company. */
export const ReviewWarnings = ({
  warnings,
  tint,
  heading = "À vérifier avant l'envoi · Review before sending",
}: {
  warnings: BilingualText[];
  tint: string;
  heading?: string;
}) => {
  const theme = usePdfcnTheme();
  const colors = theme.colors;
  if (warnings.length === 0) return null;
  return (
    <View
      style={{
        backgroundColor: tint,
        borderLeftColor: colors.warning,
        borderLeftWidth: 2,
        marginBottom: 12,
        paddingHorizontal: 12,
        paddingVertical: 8,
      }}
    >
      <Label style={{ color: colors.warning, marginBottom: 4 }}>{heading}</Label>
      {warnings.map((warning) => (
        <View key={warning.en} style={{ marginTop: 2 }}>
          <Text style={{ color: colors.foreground, fontSize: 8, lineHeight: 1.4 }}>{warning.fr}</Text>
          <Text style={{ color: colors.mutedForeground, fontSize: 7.5, fontStyle: "italic", lineHeight: 1.4 }}>
            {warning.en}
          </Text>
        </View>
      ))}
    </View>
  );
};

/** Profile and source digests, per the pack's document-governance policy. */
export const ProvenanceLine = ({
  profileId,
  provenance,
  style,
}: {
  profileId: string;
  provenance: DocumentProvenance;
  style?: Style;
}) => {
  const theme = usePdfcnTheme();
  return (
    <Text style={{ color: theme.colors.mutedForeground, fontSize: 6.5, letterSpacing: 0.3, ...style }}>
      {`Profil · Profile ${profileId} ${shortDigest(provenance.profileDigest)}   ·   Source ${shortDigest(provenance.sourceDigest)}`}
    </Text>
  );
};

export const footerContact = (brand: DocumentBrand, website: string | null, email: string | null) =>
  [website ?? brand.website, email ?? brand.email]
    .filter((value): value is string => value !== null)
    .join("   ·   ");
