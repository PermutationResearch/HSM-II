import { Document, Page } from "@formepdf/react";
import type { FontRegistration } from "@formepdf/react";

import { Fixed, Text, View } from "@/lib/pdf-primitives";

export interface SpecimenFamily {
  /** Name the face is registered under in `fonts`. */
  family: string;
  /** Family name shown to the reader. */
  name: string;
  category: string;
  origin: string;
  license: string;
  note?: string;
}

export interface FontSpecimenDocumentProps {
  families: SpecimenFamily[];
  fonts: FontRegistration[];
  /** Family used for labels; must be present in `fonts`. */
  labelFamily: string;
  generatedOn: string;
}

const INK = "#1F1E1B";
const MUTED = "#858078";
const RULE = "#D9D3C7";
const ACCENT = "#596B5C";

const CATEGORY_LABEL: ReadonlyMap<string, string> = new Map([
  ["display", "Display · Titres"],
  ["mono", "Monospace · Chasse fixe"],
  ["other", "Other · Autres"],
  ["sans", "Sans serif · Linéales"],
  ["serif", "Serif · Empattements"],
]);

const ORIGIN_LABEL: ReadonlyMap<string, string> = new Map([
  ["bundled", "bundled"],
  ["google", "Google Fonts"],
  ["system", "installed on this computer"],
  ["vercel", "Vercel"],
]);

const SAMPLE = "Procès-verbal · Facture n° 142 · Total dû 1 369,24 $";
const ALPHABET = "Aa Bb Cc Éé Èè Çç Ôô — 0123456789 « guillemets »";

const Row = ({ entry, labelFamily }: { entry: SpecimenFamily; labelFamily: string }) => (
  <View wrap={false} style={{ borderBottomColor: RULE, borderBottomWidth: 0.5, flexDirection: "row", paddingVertical: 7 }}>
    <View style={{ flex: 1, paddingRight: 12 }}>
      <Text style={{ color: INK, fontFamily: entry.family, fontSize: 15, lineHeight: 1.15 }}>{entry.name}</Text>
      <Text style={{ color: INK, fontFamily: entry.family, fontSize: 9.5, lineHeight: 1.35, marginTop: 3 }}>{SAMPLE}</Text>
      <Text style={{ color: MUTED, fontFamily: entry.family, fontSize: 8, lineHeight: 1.35, marginTop: 1 }}>{ALPHABET}</Text>
    </View>
    <View style={{ width: 150 }}>
      <Text style={{ color: ACCENT, fontFamily: labelFamily, fontSize: 7, letterSpacing: 0.4, textAlign: "right" }}>
        {ORIGIN_LABEL.get(entry.origin) ?? entry.origin}
      </Text>
      <Text style={{ color: MUTED, fontFamily: labelFamily, fontSize: 6.5, marginTop: 2, textAlign: "right" }}>
        {entry.license === "installed" ? "licence of the installed font" : entry.license}
      </Text>
      {entry.note ? (
        <Text style={{ color: MUTED, fontFamily: labelFamily, fontSize: 6.5, marginTop: 2, textAlign: "right" }}>{entry.note}</Text>
      ) : null}
    </View>
  </View>
);

/** One row per family, set in the family itself, grouped by category. */
export const FontSpecimenDocument = ({ families, fonts, labelFamily, generatedOn }: FontSpecimenDocumentProps) => {
  const categories = ["sans", "serif", "mono", "display", "other"]
    .map((category) => ({ category, entries: families.filter((family) => family.category === category) }))
    .filter((group) => group.entries.length > 0);
  return (
    <Document title="Company OS font library" creator="Company OS" lang="fr-CA" fonts={fonts} style={{ fontFamily: labelFamily }}>
      <Page size="Letter" margin={{ bottom: 44, left: 54, right: 54, top: 42 }}>
        <Fixed position="footer" style={{ borderTopColor: RULE, borderTopWidth: 0.5, flexDirection: "row", marginTop: 8, paddingTop: 6 }}>
          <Text style={{ color: MUTED, flex: 1, fontFamily: labelFamily, fontSize: 7 }}>
            {`Company OS · Bibliothèque de polices · Font library · ${generatedOn}`}
          </Text>
          <Text style={{ color: MUTED, fontFamily: labelFamily, fontSize: 7 }}>{"{{pageNumber}} / {{totalPages}}"}</Text>
        </Fixed>
        <View style={{ marginBottom: 14 }}>
          <Text style={{ color: INK, fontFamily: labelFamily, fontSize: 22, fontWeight: 600 }}>Bibliothèque de polices</Text>
          <Text style={{ color: MUTED, fontFamily: labelFamily, fontSize: 9, marginTop: 3 }}>
            {`Font library for company branding and templates — ${families.length} families`}
          </Text>
        </View>
        {categories.map((group) => (
          <View key={group.category}>
            <View wrap={false}>
              <Text
                style={{
                  color: MUTED,
                  fontFamily: labelFamily,
                  fontSize: 7,
                  fontWeight: 500,
                  letterSpacing: 1.4,
                  marginBottom: 2,
                  marginTop: 14,
                  textTransform: "uppercase",
                }}
              >
                {`${CATEGORY_LABEL.get(group.category) ?? group.category} (${group.entries.length})`}
              </Text>
              <Row entry={group.entries[0]} labelFamily={labelFamily} />
            </View>
            {group.entries.slice(1).map((entry) => (
              <Row key={`${entry.origin}-${entry.family}`} entry={entry} labelFamily={labelFamily} />
            ))}
          </View>
        ))}
      </Page>
    </Document>
  );
};
