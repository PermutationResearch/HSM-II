import { isStringValue } from "@/app/lib/json-value";

export type VoiceIntentAction =
  | "create_task"
  | "add_note"
  | "start_run"
  | "record_approval_intent";

export type VoiceIntentEvidence = {
  action: VoiceIntentAction;
  rawTranscript: string;
  cleanedTranscript: string;
  cleanupProvider?: string;
  createdTaskId?: string;
  createdRunId?: string;
  targetTaskId?: string;
  targetRunId?: string;
  approvalIntent?: "approve" | "reject" | "revise";
};

export const VOICE_ACTION_LABELS = {
  create_task: "Create task",
  add_note: "Add task note",
  start_run: "Create task + start run",
  record_approval_intent: "Record approval intent",
} satisfies Record<VoiceIntentAction, string>;

export const VOICE_INTENT_ACTIONS = [
  "create_task",
  "add_note",
  "start_run",
  "record_approval_intent",
] as const satisfies readonly VoiceIntentAction[];

export function isVoiceIntentAction<T>(value: T): value is T & VoiceIntentAction {
  return isStringValue(value) && VOICE_INTENT_ACTIONS.some((action) => action === value);
}

export const VOICE_MUTATION_FIREWALL_COPY =
  "Mutation firewall: voice cannot apply mutations, promote changes, or approve patches by itself. It can only capture reviewed intent and write an evidence record after the operator presses the explicit action.";

export function titleFromVoiceIntent(cleanedTranscript: string): string {
  const firstLine = cleanedTranscript
    .trim()
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find(Boolean);
  const base = firstLine || "Voice-captured task";
  return base.length > 96 ? `${base.slice(0, 93).trimEnd()}...` : base;
}

export function buildVoiceTaskSpecification(evidence: VoiceIntentEvidence): string {
  return [
    "## Operator voice intent",
    "",
    evidence.cleanedTranscript.trim(),
    "",
    "## Voice evidence",
    "",
    `- Action: ${VOICE_ACTION_LABELS[evidence.action]}`,
    `- Cleanup provider: ${evidence.cleanupProvider || "browser/manual"}`,
    `- Raw transcript: ${evidence.rawTranscript.trim() || "(not captured)"}`,
    "",
    "## Mutation firewall",
    "",
    "This task was created from reviewed voice intent. Voice can propose or record intent only; code/file mutations, promotions, and approvals still require the normal explicit approval path.",
  ].join("\n");
}

export function buildVoiceEvidenceNote(evidence: VoiceIntentEvidence): string {
  const lines = [
    "Voice-to-Verified-Task evidence",
    "",
    `Action: ${VOICE_ACTION_LABELS[evidence.action]}`,
    `Cleanup provider: ${evidence.cleanupProvider || "browser/manual"}`,
    `Cleaned command: ${evidence.cleanedTranscript.trim() || "(empty)"}`,
    `Raw transcript: ${evidence.rawTranscript.trim() || "(not captured)"}`,
    "",
    "Mutation firewall: voice cannot apply mutations. This record captures reviewed operator intent only.",
  ];
  if (evidence.approvalIntent) {
    lines.push(`Approval intent: ${evidence.approvalIntent}`);
  }
  if (evidence.createdTaskId) lines.push(`Created task: ${evidence.createdTaskId}`);
  if (evidence.createdRunId) lines.push(`Created run: ${evidence.createdRunId}`);
  return lines.join("\n");
}
