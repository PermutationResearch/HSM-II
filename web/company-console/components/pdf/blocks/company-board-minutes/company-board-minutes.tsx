import { Document, Page } from "@formepdf/react";
import type { FontRegistration } from "@formepdf/react";
import type { ReactNode } from "react";

import { Badge } from "@/components/pdf/badge/badge";
import type { BadgeVariant } from "@/components/pdf/badge/badge";
import {
  BilingualParagraph,
  CompanyMasthead,
  DocumentTitle,
  Label,
  ProvenanceLine,
  ReviewWarnings,
} from "@/components/pdf/blocks/company-shared/company-document-parts";
import type { MastheadBadge } from "@/components/pdf/blocks/company-shared/company-document-parts";
import { Divider } from "@/components/pdf/divider/divider";
import { KeyValue } from "@/components/pdf/key-value/key-value";
import { PdfList } from "@/components/pdf/list/list";
import { PageFooter } from "@/components/pdf/page-footer/page-footer";
import { PdfSignatureBlock } from "@/components/pdf/signature/signature";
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
  CommitmentStatus,
  ComputedBoardMinutes,
  ComputedDecision,
  DecisionStatus,
  Presence,
  UnresolvedKind,
} from "@/lib/company-documents/board-minutes-model";
import type { BilingualText } from "@/lib/company-documents/document-fields";
import type { DocumentProvenance } from "@/lib/company-documents/provenance";
import { Text, View } from "@/lib/pdf-primitives";
import { companyProfileTheme, mixHex } from "@/lib/pdf-themes/company-profile";
import type { Style as CellStyle } from "@/types/pdf-components";

export interface CompanyBoardMinutesDocumentProps {
  minutes: ComputedBoardMinutes;
  provenance: DocumentProvenance;
  fonts: FontRegistration[];
  /** Family names the fonts are registered under (from the font library). */
  families: { body: string; display: string };
  /** Data URI or URL of the company logo; the wordmark is used when absent. */
  logoSrc?: string;
}

const TITLE: BilingualText = { en: "Minutes", fr: "Procès-verbal" };
const UNKNOWN = "Inconnu · Unknown";
// Left blank for the signatory; minutes are dated when signed, not when drafted.
const SIGNATURE_DATE = "Date : ____________________";

const DECISION_STATUS = {
  adopted: { label: "Adoptée · Adopted", variant: "success" },
  deferred: { label: "Reportée · Deferred", variant: "default" },
  proposed: { label: "Proposée · Proposed", variant: "warning" },
  rejected: { label: "Rejetée · Rejected", variant: "destructive" },
} satisfies Record<DecisionStatus, { label: string; variant: BadgeVariant }>;

const COMMITMENT_STATUS = {
  done: { en: "Done", fr: "Terminé" },
  in_progress: { en: "In progress", fr: "En cours" },
  open: { en: "Open", fr: "Ouvert" },
} satisfies Record<CommitmentStatus, BilingualText>;

const PRESENCE_ORDER: ReadonlyArray<Presence> = ["present", "proxy", "absent", "guest"];

const PRESENCE = {
  absent: "Absents · Absent",
  guest: "Invités · Guests",
  present: "Présents · Present",
  proxy: "Procuration · Proxy",
} satisfies Record<Presence, string>;

const UNRESOLVED_KIND = {
  ambiguous_decision: "Décision ambiguë · Ambiguous decision",
  legal_interpretation: "Interprétation juridique · Legal interpretation",
  missing_evidence: "Preuve manquante · Missing evidence",
  other: "Autre · Other",
  unclear_owner: "Responsable incertain · Unclear owner",
  unverified_claim: "Affirmation non vérifiée · Unverified claim",
} satisfies Record<UnresolvedKind, string>;

const BODY_CELL: CellStyle = { paddingVertical: 4 };

/** Section label kept on the same page as its first entry; the rest flows. */
const MinutesSection = ({ label, children }: { label: string; children: ReactNode[] }) => {
  if (children.length === 0) return null;
  const [first, ...rest] = children;
  return (
    <View style={{ marginTop: 14 }}>
      <View wrap={false}>
        <Label>{label}</Label>
        {first}
      </View>
      {rest}
    </View>
  );
};

const SourceRef = ({ id }: { id: string | null }) => {
  const theme = usePdfcnTheme();
  if (!id) return null;
  return <Text style={{ color: theme.colors.mutedForeground, fontSize: 7, marginTop: 2 }}>{`Source : ${id}`}</Text>;
};

const MeetingHeader = ({ minutes }: { minutes: ComputedBoardMinutes }) => {
  const theme = usePdfcnTheme();
  const { meeting, property } = minutes;
  const items = [
    { key: "Date", value: meeting.date },
    ...(meeting.time ? [{ key: "Heure · Time", value: meeting.time }] : []),
    ...(meeting.location ? [{ key: "Lieu · Place", value: meeting.location }] : []),
    { key: "Présidence · Chair", value: meeting.chair ?? UNKNOWN },
    { key: "Secrétariat · Secretary", value: meeting.secretary ?? UNKNOWN },
  ];
  // Forme drops Fragments and arrays returned from a component; wrap in a View.
  return (
    <View>
      <DocumentTitle title={TITLE} aside={<KeyValue size="md" items={items} labelFlex={1.2} />} />
      <View style={{ marginBottom: 12 }}>
        <Text style={{ color: theme.colors.foreground, fontSize: 11, fontWeight: 600 }}>{meeting.title}</Text>
        {[meeting.body, property ? [property.name, property.address].filter(Boolean).join(", ") : null]
          .filter((line): line is string => Boolean(line))
          .map((line) => (
            <Text key={line} style={{ color: theme.colors.mutedForeground, fontSize: 8.5, marginTop: 2 }}>{line}</Text>
          ))}
      </View>
    </View>
  );
};

const Attendance = ({ minutes }: { minutes: ComputedBoardMinutes }) => {
  const theme = usePdfcnTheme();
  const groups = PRESENCE_ORDER
    .map((presence) => ({
      label: PRESENCE[presence],
      people: minutes.attendees.filter((attendee) => attendee.presence === presence),
    }))
    .filter((group) => group.people.length > 0);
  const { quorum } = minutes;
  const quorumText: BilingualText = quorum.required === null
    ? {
        en: `${quorum.present} present · required quorum not stated`,
        fr: `${quorum.present} présents · quorum requis non indiqué`,
      }
    : {
        en: `${quorum.present} present / ${quorum.required} required — ${quorum.met ? "met" : "NOT met"}`,
        fr: `${quorum.present} présents / ${quorum.required} requis — ${quorum.met ? "atteint" : "NON atteint"}`,
      };
  return (
    <View style={{ marginBottom: 4 }} wrap={false}>
      <View style={{ flexDirection: "row" }}>
        {groups.map((group) => (
          <View key={group.label} style={{ flex: 1, paddingRight: 16 }}>
            <Label>{group.label}</Label>
            {group.people.map((person) => (
              <View key={person.name} style={{ marginBottom: 4 }}>
                <Text style={{ color: theme.colors.foreground, fontSize: 8.5, lineHeight: 1.3 }}>{person.name}</Text>
                {person.role ? (
                  <Text style={{ color: theme.colors.mutedForeground, fontSize: 7.5, lineHeight: 1.3 }}>{person.role}</Text>
                ) : null}
              </View>
            ))}
          </View>
        ))}
      </View>
      <View style={{ flexDirection: "row", marginTop: 8 }}>
        <Label style={{ marginBottom: 0, marginRight: 8 }}>Quorum</Label>
        <Text
          style={{
            color: quorum.met === false ? theme.colors.destructive : theme.colors.foreground,
            fontSize: 8,
          }}
        >
          {`${quorumText.fr}  ·  ${quorumText.en}`}
        </Text>
      </View>
    </View>
  );
};

/** Deck-style agenda row: serif ordinal, hairline rule, one row per item so the list can break across pages. */
const AgendaItem = ({ index, text }: { index: number; text: string }) => {
  const theme = usePdfcnTheme();
  return (
    <View
      wrap={false}
      style={{
        alignItems: "flex-start",
        borderBottomColor: theme.colors.border,
        borderBottomWidth: 0.5,
        flexDirection: "row",
        paddingVertical: 4,
      }}
    >
      <Text style={{ color: theme.colors.primary, fontFamily: theme.typography.heading.fontFamily, fontSize: 9, width: 24 }}>
        {`${String(index + 1).padStart(2, "0")}.`}
      </Text>
      <Text style={{ color: theme.colors.foreground, flex: 1, fontSize: 9, lineHeight: 1.35 }}>{text}</Text>
    </View>
  );
};

const Decision = ({ decision }: { decision: ComputedDecision }) => {
  const theme = usePdfcnTheme();
  const status = DECISION_STATUS[decision.status];
  const motion = [
    decision.movedBy ? `Proposée par · Moved by ${decision.movedBy}` : null,
    decision.secondedBy ? `Appuyée par · Seconded by ${decision.secondedBy}` : null,
    decision.vote
      ? `Pour · For ${decision.vote.for}   Contre · Against ${decision.vote.against}   Abst. ${decision.vote.abstain}`
      : null,
  ].filter((line): line is string => line !== null);
  return (
    <View
      wrap={false}
      style={{
        borderBottomColor: theme.colors.border,
        borderBottomWidth: 0.5,
        flexDirection: "row",
        paddingVertical: 7,
      }}
    >
      <Text style={{ color: theme.colors.primary, fontFamily: theme.typography.heading.fontFamily, fontSize: 10.5, width: 72 }}>
        {decision.number}
      </Text>
      <View style={{ flex: 1, paddingRight: 12 }}>
        <Text style={{ color: theme.colors.foreground, fontSize: 9, lineHeight: 1.4 }}>{decision.text}</Text>
        {motion.map((line) => (
          <Text key={line} style={{ color: theme.colors.mutedForeground, fontSize: 7.5, marginTop: 2 }}>{line}</Text>
        ))}
        <SourceRef id={decision.sourceRef} />
      </View>
      <Badge variant={status.variant} size="sm">{status.label}</Badge>
    </View>
  );
};

const CommitmentLedger = ({ minutes }: { minutes: ComputedBoardMinutes }) => {
  const theme = usePdfcnTheme();
  const { brand } = minutes.profile;
  const stripe = mixHex(brand.colors.paper, brand.colors.muted, 0.4);
  // French over English, like every other bilingual pair, so narrow cells never break mid-phrase.
  const unknown = (value: string | null) =>
    value ?? (
      <View>
        <Text style={{ color: theme.colors.destructive, fontSize: 8 }}>Inconnu</Text>
        <Text style={{ color: theme.colors.destructive, fontSize: 7, fontStyle: "italic" }}>Unknown</Text>
      </View>
    );
  return (
    <Table variant="line">
      <TableHeader>
        <TableRow header style={{ backgroundColor: brand.colors.muted }}>
          <TableCell header>Action</TableCell>
          <TableCell header width={90}>Responsable · Owner</TableCell>
          <TableCell header width={72}>Échéance · Due</TableCell>
          <TableCell header width={90}>Statut · Status</TableCell>
          <TableCell header width={52}>Source</TableCell>
        </TableRow>
      </TableHeader>
      <TableBody>
        {minutes.commitments.map((commitment, index) => (
          <TableRow
            key={`${index}-${commitment.action}`}
            style={index % 2 === 1 ? { backgroundColor: stripe } : undefined}
          >
            <TableCell style={BODY_CELL}>{commitment.action}</TableCell>
            <TableCell width={90} style={BODY_CELL}>{unknown(commitment.owner)}</TableCell>
            <TableCell width={72} style={BODY_CELL}>{unknown(commitment.dueDate)}</TableCell>
            <TableCell width={90} style={BODY_CELL}>
              <View>
                <Text style={{ color: theme.colors.foreground, fontSize: 8.5 }}>{COMMITMENT_STATUS[commitment.status].fr}</Text>
                <Text style={{ color: theme.colors.mutedForeground, fontSize: 7, fontStyle: "italic" }}>
                  {COMMITMENT_STATUS[commitment.status].en}
                </Text>
              </View>
            </TableCell>
            <TableCell width={52} style={BODY_CELL}>{commitment.sourceRef ?? "—"}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
};

const Unresolved = ({ minutes }: { minutes: ComputedBoardMinutes }) => {
  const theme = usePdfcnTheme();
  const tint = minutes.profile.brand.colors.reviewTint;
  return (
    <View>
      {minutes.unresolved.map((item) => (
    <View
      key={item.item}
      wrap={false}
      style={{
        backgroundColor: tint,
        borderLeftColor: theme.colors.warning,
        borderLeftWidth: 2,
        marginBottom: 4,
        paddingHorizontal: 10,
        paddingVertical: 6,
      }}
    >
      <Text style={{ color: theme.colors.warning, fontSize: 7, fontWeight: 500, letterSpacing: 0.6 }}>
        {UNRESOLVED_KIND[item.kind]}
      </Text>
      <Text style={{ color: theme.colors.foreground, fontSize: 8.5, lineHeight: 1.4, marginTop: 2 }}>{item.item}</Text>
      <SourceRef id={item.sourceRef} />
    </View>
      ))}
    </View>
  );
};

const distributionNotice = (minutes: ComputedBoardMinutes): BilingualText =>
  minutes.adoption
    ? {
        en: `Adopted by the board on ${minutes.adoption.date} (${minutes.adoption.reference}). Distribution still requires approval of the recipients.`,
        fr: `Adopté par le conseil le ${minutes.adoption.date} (${minutes.adoption.reference}). Toute diffusion exige l'approbation des destinataires.`,
      }
    : {
        en: "Draft for board review. It is not adopted, and distribution requires explicit approval of this version and its recipients.",
        fr: "Brouillon pour revue du conseil. Il n'est pas adopté, et toute diffusion exige l'approbation explicite de cette version et de ses destinataires.",
      };

const Closing = ({ minutes, provenance }: { minutes: ComputedBoardMinutes; provenance: DocumentProvenance }) => {
  const theme = usePdfcnTheme();
  return (
    <View wrap={false} style={{ marginTop: 18 }}>
      <PdfSignatureBlock
        variant="double"
        signers={[
          { date: SIGNATURE_DATE, label: "Présidence · Chair", name: minutes.meeting.chair ?? undefined },
          { date: SIGNATURE_DATE, label: "Secrétariat · Secretary", name: minutes.meeting.secretary ?? undefined },
        ]}
      />
      <Label>Distribution</Label>
      <BilingualParagraph text={distributionNotice(minutes)} />
      <Text style={{ color: theme.colors.mutedForeground, fontSize: 7.5, marginTop: 4 }}>
        {`Préparé par · Prepared by ${minutes.preparedBy}`}
      </Text>
      <ProvenanceLine profileId={minutes.profile.profileId} provenance={provenance} style={{ marginTop: 4 }} />
    </View>
  );
};

const CompanyBoardMinutesContent = ({ minutes, provenance, fonts, logoSrc }: CompanyBoardMinutesDocumentProps) => {
  const theme = usePdfcnTheme();
  const { profile } = minutes;
  const { brand, footer } = profile;
  const margins = theme.spacing.page;
  const draft = minutes.status === "draft";
  const statusBadge: MastheadBadge = draft
    ? { label: "BROUILLON · DRAFT", variant: "warning" }
    : { label: "ADOPTÉ · ADOPTED", variant: "outline" };
  const confidentialBadge: MastheadBadge = { label: "CONFIDENTIEL", variant: "destructive" };
  const badges = minutes.confidential ? [statusBadge, confidentialBadge] : [statusBadge];
  // The confidentiality marker repeats on every page, beside the website.
  const footerLeft = [minutes.confidential ? "CONFIDENTIEL · CONFIDENTIAL" : null, footer.website ?? brand.website]
    .filter((value): value is string => value !== null)
    .join("   ·   ");
  const footerRight = `PV ${minutes.meeting.date}   ·   {{pageNumber}} / {{totalPages}}`;
  const text = (value: string) => (
    <Text key={value} style={{ color: theme.colors.foreground, fontSize: 9, lineHeight: 1.45 }}>{value}</Text>
  );

  return (
    <Document
      // Forme writes Info strings without PDFDocEncoding, so keep separators ASCII.
      title={`PV / Minutes ${minutes.meeting.date} - ${brand.displayName}`}
      author={brand.legalName}
      subject={minutes.meeting.title}
      creator="Company OS"
      lang={profile.primaryLanguage}
      fonts={fonts}
      style={{ color: theme.colors.foreground, fontFamily: theme.typography.body.fontFamily, fontSize: theme.typography.body.fontSize }}
    >
      <Page
        size={profile.pageSize}
        margin={{ bottom: margins.marginBottom, left: margins.marginLeft, right: margins.marginRight, top: margins.marginTop }}
      >
        <PageFooter
          fixed
          variant="simple"
          marginTop={8}
          leftText={footerLeft}
          rightText={footerRight}
        />
        {draft ? <PdfWatermark text="BROUILLON · DRAFT" color="warning" opacity={0.07} fontSize={62} /> : null}
        <CompanyMasthead brand={brand} badges={badges} logoSrc={logoSrc} />
        <Divider spacing="none" thickness="thin" />
        <MeetingHeader minutes={minutes} />
        <ReviewWarnings
          warnings={minutes.warnings}
          tint={brand.colors.reviewTint}
          heading="À vérifier par le conseil · For board review"
        />
        <Attendance minutes={minutes} />
        <MinutesSection label="Ordre du jour · Agenda">
          {minutes.agenda.map((item, index) => <AgendaItem key={item} index={index} text={item} />)}
        </MinutesSection>
        <MinutesSection label="Délibérations · Discussion">
          {minutes.discussions.map((discussion) => (
            <View key={discussion.topic} style={{ marginBottom: 8 }}>
              <Text style={{ color: theme.colors.foreground, fontSize: 9.5, fontWeight: 600, marginBottom: 2 }}>
                {discussion.topic}
              </Text>
              <PdfList
                variant="bullet"
                gap="xs"
                items={discussion.notes.map((note) => ({ text: note }))}
                style={{ marginBottom: 0 }}
              />
              <SourceRef id={discussion.sourceRef} />
            </View>
          ))}
        </MinutesSection>
        <MinutesSection label="Résolutions · Resolutions">
          {minutes.decisions.map((decision) => <Decision key={decision.number} decision={decision} />)}
        </MinutesSection>
        <MinutesSection label="Engagements · Action ledger">
          {minutes.commitments.length > 0 ? [<CommitmentLedger key="ledger" minutes={minutes} />] : []}
        </MinutesSection>
        <MinutesSection label="Points non résolus · Unresolved items">
          {minutes.unresolved.length > 0 ? [<Unresolved key="unresolved" minutes={minutes} />] : []}
        </MinutesSection>
        <MinutesSection label="Prochaine réunion · Next meeting">
          {minutes.nextMeeting
            ? [
                <View key="next">
                  {text([minutes.nextMeeting.date ?? UNKNOWN, minutes.nextMeeting.time].filter(Boolean).join(" · "))}
                  {minutes.nextMeeting.agenda.length > 0 ? (
                    <PdfList variant="bullet" gap="xs" items={minutes.nextMeeting.agenda.map((item) => ({ text: item }))} />
                  ) : null}
                </View>,
              ]
            : []}
        </MinutesSection>
        <MinutesSection label="Sources">
          {minutes.sources.map((source) => (
            <Text key={source.id} style={{ color: theme.colors.mutedForeground, fontSize: 8, lineHeight: 1.45 }}>
              {`${source.id} — ${source.label}`}
            </Text>
          ))}
        </MinutesSection>
        <Closing minutes={minutes} provenance={provenance} />
      </Page>
    </Document>
  );
};

/** Branded board minutes (procès-verbal) for a company's resolved document profile. */
export const CompanyBoardMinutesDocument = (props: CompanyBoardMinutesDocumentProps) => (
  <PdfcnThemeProvider theme={companyProfileTheme(props.minutes.profile, props.families)}>
    <CompanyBoardMinutesContent {...props} />
  </PdfcnThemeProvider>
);
