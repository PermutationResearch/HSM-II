/**
 * Board minutes (procès-verbal) model for branded PDFs.
 *
 * Follows the Gestion Velora board-minutes handbook: decisions keep their
 * proposal/adoption status, every decision and commitment cites a source,
 * missing owners and dates stay "unknown", unresolved questions get their own
 * section, and a draft never implies approval for distribution. Gaps become
 * visible review warnings, never invented content.
 */
import { CompanyDocumentError, ISO_DATE, text } from "./document-fields";
import type { BilingualText } from "./document-fields";
import type { InvoiceProfile } from "./invoice-model";

export const BOARD_MINUTES_DOCUMENT_SCHEMA = "company_os.board_minutes_document.v1";

export type Presence = "present" | "proxy" | "absent" | "guest";
export type DecisionStatus = "adopted" | "proposed" | "rejected" | "deferred";
export type CommitmentStatus = "open" | "in_progress" | "done";
export type UnresolvedKind =
  | "unclear_owner"
  | "missing_evidence"
  | "ambiguous_decision"
  | "unverified_claim"
  | "legal_interpretation"
  | "other";

const PRESENCE: ReadonlyArray<Presence> = ["present", "proxy", "absent", "guest"];
const DECISION_STATUS: ReadonlyArray<DecisionStatus> = ["adopted", "proposed", "rejected", "deferred"];
const COMMITMENT_STATUS: ReadonlyArray<CommitmentStatus> = ["open", "in_progress", "done"];
const UNRESOLVED_KIND: ReadonlyArray<UnresolvedKind> = [
  "unclear_owner",
  "missing_evidence",
  "ambiguous_decision",
  "unverified_claim",
  "legal_interpretation",
  "other",
];

export interface BoardMinutesInput {
  schema: typeof BOARD_MINUTES_DOCUMENT_SCHEMA;
  status?: "draft" | "adopted";
  /** Required when `status` is `adopted`: when and by which resolution. */
  adoption?: { date: string; reference: string };
  confidential?: boolean;
  meeting: {
    title: string;
    body?: string;
    date: string;
    start_time?: string;
    end_time?: string;
    location?: string;
    chair?: string;
    secretary?: string;
  };
  property?: { name: string; address?: string };
  attendees: { name: string; role?: string; presence?: Presence }[];
  quorum?: { required?: number; present?: number };
  agenda?: string[];
  discussions?: { topic: string; notes: string[]; source_ref?: string }[];
  decisions?: {
    number?: string;
    text: string;
    status: DecisionStatus;
    moved_by?: string;
    seconded_by?: string;
    vote?: { for?: number; against?: number; abstain?: number };
    source_ref?: string;
  }[];
  commitments?: {
    action: string;
    owner?: string;
    due_date?: string;
    status?: CommitmentStatus;
    source_ref?: string;
  }[];
  unresolved?: { item: string; kind?: UnresolvedKind; source_ref?: string }[];
  next_meeting?: { date?: string; time?: string; agenda?: string[] };
  sources?: { id: string; label: string }[];
  prepared_by: string;
}

export interface ComputedAttendee {
  name: string;
  role: string | null;
  presence: Presence;
}

export interface ComputedDecision {
  number: string;
  text: string;
  status: DecisionStatus;
  movedBy: string | null;
  secondedBy: string | null;
  vote: { for: number; against: number; abstain: number } | null;
  sourceRef: string | null;
}

export interface ComputedCommitment {
  action: string;
  owner: string | null;
  dueDate: string | null;
  status: CommitmentStatus;
  sourceRef: string | null;
}

export interface ComputedBoardMinutes {
  profile: InvoiceProfile;
  status: "draft" | "adopted";
  adoption: { date: string; reference: string } | null;
  confidential: boolean;
  meeting: {
    title: string;
    body: string | null;
    date: string;
    time: string | null;
    location: string | null;
    chair: string | null;
    secretary: string | null;
  };
  property: { name: string; address: string | null } | null;
  attendees: ComputedAttendee[];
  quorum: { required: number | null; present: number; met: boolean | null };
  agenda: string[];
  discussions: { topic: string; notes: string[]; sourceRef: string | null }[];
  decisions: ComputedDecision[];
  commitments: ComputedCommitment[];
  unresolved: { item: string; kind: UnresolvedKind; sourceRef: string | null }[];
  nextMeeting: { date: string | null; time: string | null; agenda: string[] } | null;
  sources: { id: string; label: string }[];
  preparedBy: string;
  warnings: BilingualText[];
}

const oneOf = <T extends string>(allowed: ReadonlyArray<T>, value: string | undefined, fallback: T, field: string): T => {
  if (value === undefined) return fallback;
  const match = allowed.find((candidate) => candidate === value);
  if (!match) throw new CompanyDocumentError(`${field} must be one of ${allowed.join(", ")}.`);
  return match;
};

const required = (value: string | undefined, field: string): string => {
  const found = text(value);
  if (!found) throw new CompanyDocumentError(`${field} is required.`);
  return found;
};

const isoDate = (value: string | undefined, field: string): string | null => {
  if (value === undefined) return null;
  if (!ISO_DATE.test(value)) throw new CompanyDocumentError(`${field} must be YYYY-MM-DD.`);
  return value;
};

const count = (value: number | undefined, field: string): number | null => {
  if (value === undefined) return null;
  if (!Number.isInteger(value) || value < 0) throw new CompanyDocumentError(`${field} must be a non-negative integer.`);
  return value;
};

const texts = (values: string[] | undefined): string[] =>
  (values ?? []).map((value) => text(value)).filter((value): value is string => value !== null);

export const computeBoardMinutes = (profile: InvoiceProfile, input: BoardMinutesInput): ComputedBoardMinutes => {
  if (input?.schema !== BOARD_MINUTES_DOCUMENT_SCHEMA) {
    throw new CompanyDocumentError(`Expected a ${BOARD_MINUTES_DOCUMENT_SCHEMA} record.`);
  }
  const warnings: BilingualText[] = [];
  const warn = (fr: string, en: string) => warnings.push({ en, fr });

  const status = oneOf(["draft", "adopted"], input.status, "draft", "status");
  const adoption = status === "adopted"
    ? {
        date: isoDate(required(input.adoption?.date, "adoption.date"), "adoption.date") ?? "",
        reference: required(input.adoption?.reference, "adoption.reference"),
      }
    : null;

  const meetingDate = isoDate(required(input.meeting?.date, "meeting.date"), "meeting.date") ?? "";
  const start = text(input.meeting.start_time);
  const end = text(input.meeting.end_time);
  const meeting = {
    body: text(input.meeting.body),
    chair: text(input.meeting.chair),
    date: meetingDate,
    location: text(input.meeting.location),
    secretary: text(input.meeting.secretary),
    time: start && end ? `${start} – ${end}` : start ?? end,
    title: required(input.meeting.title, "meeting.title"),
  };
  if (!meeting.chair) warn("Président·e de séance non indiqué·e.", "Meeting chair not stated.");
  if (!meeting.secretary) warn("Secrétaire de séance non indiqué·e.", "Meeting secretary not stated.");

  if (!Array.isArray(input.attendees) || input.attendees.length === 0) {
    throw new CompanyDocumentError("attendees must list at least one person.");
  }
  const attendees = input.attendees.map((attendee, index) => ({
    name: required(attendee.name, `attendees[${index}].name`),
    presence: oneOf(PRESENCE, attendee.presence, "present", `attendees[${index}].presence`),
    role: text(attendee.role),
  }));

  const counted = attendees.filter(({ presence }) => presence === "present" || presence === "proxy").length;
  const statedPresent = count(input.quorum?.present, "quorum.present");
  const requiredQuorum = count(input.quorum?.required, "quorum.required");
  if (statedPresent !== null && statedPresent !== counted) {
    warn(
      `Le quorum déclaré (${statedPresent}) ne correspond pas aux présences inscrites (${counted}).`,
      `Stated attendance (${statedPresent}) does not match the recorded attendees (${counted}).`,
    );
  }
  const present = statedPresent ?? counted;
  if (requiredQuorum === null) {
    warn("Quorum requis non indiqué; vérifier la déclaration de copropriété.", "Required quorum not stated; check the declaration.");
  } else if (present < requiredQuorum) {
    warn(
      `Quorum non atteint (${present}/${requiredQuorum}); les décisions doivent être revues.`,
      `Quorum not met (${present}/${requiredQuorum}); decisions need review.`,
    );
  }

  const sources = (input.sources ?? []).map((source, index) => ({
    id: required(source.id, `sources[${index}].id`),
    label: required(source.label, `sources[${index}].label`),
  }));
  const knownSources = new Set(sources.map(({ id }) => id));
  const citation = (ref: string | undefined, what: BilingualText): string | null => {
    const id = text(ref);
    if (!id) {
      warn(`${what.fr} ne cite aucune source.`, `${what.en} cites no source.`);
      return null;
    }
    if (sources.length > 0 && !knownSources.has(id)) {
      warn(`${what.fr} cite une source inconnue (${id}).`, `${what.en} cites an unlisted source (${id}).`);
    }
    return id;
  };

  const agenda = texts(input.agenda);
  if (agenda.length === 0) warn("Ordre du jour absent du dossier de réunion.", "Agenda missing from the meeting record.");

  const discussions = (input.discussions ?? []).map((discussion, index) => ({
    notes: texts(discussion.notes),
    sourceRef: text(discussion.source_ref),
    topic: required(discussion.topic, `discussions[${index}].topic`),
  }));

  const decisions = (input.decisions ?? []).map((decision, index): ComputedDecision => {
    const number = text(decision.number) ?? String(index + 1);
    const vote = decision.vote
      ? {
          abstain: count(decision.vote.abstain, `decisions[${index}].vote.abstain`) ?? 0,
          against: count(decision.vote.against, `decisions[${index}].vote.against`) ?? 0,
          for: count(decision.vote.for, `decisions[${index}].vote.for`) ?? 0,
        }
      : null;
    return {
      movedBy: text(decision.moved_by),
      number,
      secondedBy: text(decision.seconded_by),
      sourceRef: citation(decision.source_ref, { en: `Resolution ${number}`, fr: `La résolution ${number}` }),
      status: oneOf(DECISION_STATUS, decision.status, "proposed", `decisions[${index}].status`),
      text: required(decision.text, `decisions[${index}].text`),
      vote,
    };
  });

  const commitments = (input.commitments ?? []).map((commitment, index): ComputedCommitment => {
    const action = required(commitment.action, `commitments[${index}].action`);
    const owner = text(commitment.owner);
    const dueDate = isoDate(commitment.due_date, `commitments[${index}].due_date`);
    if (!owner) warn(`Engagement « ${action} » : responsable inconnu.`, `Commitment "${action}": owner unknown.`);
    if (!dueDate) warn(`Engagement « ${action} » : échéance inconnue.`, `Commitment "${action}": due date unknown.`);
    return {
      action,
      dueDate,
      owner,
      sourceRef: citation(commitment.source_ref, { en: `Commitment "${action}"`, fr: `L'engagement « ${action} »` }),
      status: oneOf(COMMITMENT_STATUS, commitment.status, "open", `commitments[${index}].status`),
    };
  });

  const unresolved = (input.unresolved ?? []).map((item, index) => ({
    item: required(item.item, `unresolved[${index}].item`),
    kind: oneOf(UNRESOLVED_KIND, item.kind, "other", `unresolved[${index}].kind`),
    sourceRef: text(item.source_ref),
  }));

  const nextMeeting = input.next_meeting
    ? {
        agenda: texts(input.next_meeting.agenda),
        date: isoDate(input.next_meeting.date, "next_meeting.date"),
        time: text(input.next_meeting.time),
      }
    : null;

  return {
    adoption,
    agenda,
    attendees,
    commitments,
    confidential: input.confidential === true,
    decisions,
    discussions,
    meeting,
    nextMeeting,
    preparedBy: required(input.prepared_by, "prepared_by"),
    profile,
    property: input.property
      ? { address: text(input.property.address), name: required(input.property.name, "property.name") }
      : null,
    quorum: { met: requiredQuorum === null ? null : present >= requiredQuorum, present, required: requiredQuorum },
    sources,
    status,
    unresolved,
    warnings,
  };
};
