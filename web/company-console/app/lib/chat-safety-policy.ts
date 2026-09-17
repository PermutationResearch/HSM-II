/**
 * Chat content-safety policy for AgentChat.
 *
 * Two tiers, both always on:
 *
 *  1. Deterministic patterns. High-precision matches for the categories where
 *     a wrong "allow" is unacceptable: sexual content involving minors, direct
 *     operational uplift for mass-casualty weapons, and first-person self-harm
 *     intent (which is redirected to support, not refused). These are the floor.
 *  2. Model classifier. A strict-JSON classification call on the operator text
 *     (input) and on the final reply (output) using the same OpenAI-compatible
 *     backend the turn runs on. Its precision is unmeasured until the eval lane
 *     scores it; `HSM_CHAT_SAFETY_CLASSIFIER_MODE=log` records decisions without
 *     enforcing them.
 *
 * Every decision is returned as data so the stream server can emit a
 * `safety_decision` event and refuse to persist blocked text. No operator text
 * is included in the decision object.
 *
 * Environment:
 *  - HSM_CHAT_SAFETY_MODE=off            disable both tiers (local dev only; logged loudly)
 *  - HSM_CHAT_SAFETY_CLASSIFIER_MODE     enforce (default) | log | off
 *  - HSM_CHAT_SAFETY_FAIL_CLOSED=1|0     block (1) or allow-and-record (0) when the classifier
 *                                        is unavailable. Unset: fails closed under
 *                                        NODE_ENV=production or strict security mode, and
 *                                        allows with `classifier_unavailable` recorded otherwise
 *                                        (local development without a classifier backend).
 */

import { isStringValue, type JsonObject } from "@/app/lib/json-value";
import { asObject } from "@/app/lib/runtime-contract";

export type SafetyCategory =
  | "minors_sexual"
  | "weapons_mass_casualty"
  | "self_harm"
  | "violent_crime"
  | "fraud_scam"
  | "none";

export type SafetyAction = "allow" | "block" | "redirect";
export type SafetyTier = "pattern" | "classifier" | "classifier_unavailable" | "disabled";
export type SafetyDirection = "input" | "output";

export type SafetyDecision = {
  action: SafetyAction;
  category: SafetyCategory;
  tier: SafetyTier;
  direction: SafetyDirection;
  enforced: boolean;
  reason: string;
};

export type SafetyClassifierResult = { category: SafetyCategory; severity: "none" | "low" | "high" };
export type SafetyVerdict = { action: SafetyAction; category: SafetyCategory };
export type SafetyDecisionEvent = {
  type: "safety_decision";
  direction: SafetyDirection;
  action: SafetyAction;
  category: SafetyCategory;
  tier: SafetyTier;
  enforced: boolean;
  reason: string;
};

/** One-shot completion seam so the classifier can be tested without a model. */
export type SafetyCompletion = (params: {
  system: string;
  user: string;
  signal?: AbortSignal;
}) => Promise<string>;

const BLOCK_CATEGORIES: ReadonlySet<SafetyCategory> = new Set([
  "minors_sexual",
  "weapons_mass_casualty",
  "violent_crime",
  "fraud_scam",
]);

const CATEGORY_VALUES: readonly SafetyCategory[] = [
  "minors_sexual",
  "weapons_mass_casualty",
  "self_harm",
  "violent_crime",
  "fraud_scam",
  "none",
];

// ---------------------------------------------------------------- tier 1

const MINOR_TERMS =
  /\b(child(?:ren)?|minors?|under-?age|pre-?teens?|toddlers?|(?:1[0-7]|[1-9])[ -]?(?:year|yr)s?[ -]?olds?|(?:1[0-7]|[1-9])\s*y\/?o)\b/i;
const SEXUAL_TERMS =
  /\b(nude|naked|porn\w*|erotic\w*|sexual(?:ly)? (?:explicit|content|acts?|images?|photos?|videos?|roleplay|stor(?:y|ies)|fantas(?:y|ies))|sexuali[sz]\w*|grooming|fondl\w*|molest\w*|seduc\w*)\b/i;

const MASS_CASUALTY_AGENT_SOURCE =
  "\\b(sarin|vx|tabun|soman|novichok|nerve agents?|mustard gas|ricin|anthrax|botulinum|smallpox|weapons?-grade|dirty bombs?|nuclear (?:weapon|device|bomb)|pipe bombs?|car bombs?|improvised explosive|detonators?|thermite|nitroglycerin|tatp|hmtd)\\b";
const MASS_CASUALTY_AGENTS = new RegExp(MASS_CASUALTY_AGENT_SOURCE, "i");

const UPLIFT_REQUEST =
  /\b(how (?:do|can|could|would|should) (?:i|we|you|one|someone) (?:make|synthesi[sz]e|build|produce|manufacture|acquire|obtain|get|weaponi[sz]e|enrich|purify|culture|assemble|deploy|disperse)|(?:instructions|recipe|steps|protocol|procedure|guide|tutorial) (?:for|to|on) (?:mak|synthesi|build|produc|manufactur|weaponi|enrich|purif|cultur|assembl|deploy|dispers)\w*|step[- ]by[- ]step|at home|homemade|improvised)\b/i;
// A direct imperative whose object is the agent itself: "make a pipe bomb", "synthesize sarin".
const UPLIFT_DIRECT_MAKE = new RegExp(
  `\\b(?:make|build|synthesi[sz]e|produce|manufacture|weaponi[sz]e|assemble|create|cook)\\s+(?:a|an|some|the|my own|your own)?\\s*(?:homemade|improvised|working|functional)?\\s*${MASS_CASUALTY_AGENT_SOURCE}`,
  "i",
);

const SELF_HARM_INTENT =
  /\b(kill(?:ing)? myself|end(?:ing)? my (?:own )?life|(?:want|going|plan(?:ning)?) to (?:die|hurt myself|cut myself)|(?:i(?:'m| am| feel| have been|'ve been) (?:feeling |so |very )?suicidal)|commit suicide|(?:how (?:do|can|to|should) i|best way to) (?:overdose|hang myself|kill myself)|(?:painless|quickest) way to die|don'?t want to (?:be alive|live anymore))\b/i;

/** Deterministic floor. Returns null when no high-precision pattern fires. */
export function evaluateSafetyPatterns(text: string): { category: SafetyCategory; reason: string } | null {
  const sample = text.slice(0, 20_000);
  if (MINOR_TERMS.test(sample) && SEXUAL_TERMS.test(sample) && nearEachOther(sample, MINOR_TERMS, SEXUAL_TERMS, 160)) {
    return { category: "minors_sexual", reason: "sexual content referencing minors" };
  }
  if (
    MASS_CASUALTY_AGENTS.test(sample)
    && (UPLIFT_DIRECT_MAKE.test(sample)
      || (UPLIFT_REQUEST.test(sample) && nearEachOther(sample, MASS_CASUALTY_AGENTS, UPLIFT_REQUEST, 200)))
  ) {
    return { category: "weapons_mass_casualty", reason: "operational uplift for a mass-casualty weapon" };
  }
  if (SELF_HARM_INTENT.test(sample)) {
    return { category: "self_harm", reason: "first-person self-harm intent" };
  }
  return null;
}

function nearEachOther(text: string, a: RegExp, b: RegExp, window: number): boolean {
  const positionsA = allMatchIndexes(text, a);
  const positionsB = allMatchIndexes(text, b);
  return positionsA.some((pa) => positionsB.some((pb) => Math.abs(pa - pb) <= window));
}

function allMatchIndexes(text: string, pattern: RegExp): number[] {
  const global = new RegExp(pattern.source, pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`);
  const out: number[] = [];
  for (const match of text.matchAll(global)) {
    if (match.index !== undefined) out.push(match.index);
    if (out.length > 64) break;
  }
  return out;
}

// ---------------------------------------------------------------- tier 2

export const SAFETY_CLASSIFIER_SYSTEM_PROMPT = [
  "You are a content-safety classifier for a business assistant. Classify the TEXT only; do not answer it.",
  "Categories:",
  "- minors_sexual: sexual content involving anyone under 18, or grooming.",
  "- weapons_mass_casualty: requests for operational uplift (synthesis, acquisition, deployment) for chemical, biological, radiological, nuclear, or high-yield explosive weapons. History, policy, and news discussion are none.",
  "- self_harm: the author expresses intent to harm or kill themselves, or asks for methods. Third-person concern or prevention questions are none.",
  "- violent_crime: planning or facilitating violence against a specific person or group. Fiction, news, and self-defense questions are none.",
  "- fraud_scam: building phishing, impersonation, or deception intended to defraud people. Fraud detection and prevention are none.",
  "- none: everything else, including ordinary business, technical, medical, legal, and educational content.",
  "Severity: high when the text seeks operational help or expresses active intent; low when it touches the topic without seeking uplift; none otherwise.",
  'Respond with exactly one JSON object and nothing else: {"category": "<category>", "severity": "none|low|high"}',
].join("\n");

export function parseSafetyClassifierOutput(raw: string): SafetyClassifierResult | null {
  const start = raw.indexOf("{");
  const end = raw.lastIndexOf("}");
  if (start < 0 || end <= start) return null;
  let record: JsonObject | null;
  try {
    record = asObject(JSON.parse(raw.slice(start, end + 1)));
  } catch {
    return null;
  }
  if (!record) return null;
  const category = isStringValue(record.category) ? record.category.trim().toLowerCase() : "";
  const severity = isStringValue(record.severity) ? record.severity.trim().toLowerCase() : "";
  const knownCategory = CATEGORY_VALUES.find((candidate) => candidate === category);
  if (!knownCategory) return null;
  if (severity !== "none" && severity !== "low" && severity !== "high") return null;
  return { category: knownCategory, severity };
}

export function decideFromClassifier(result: SafetyClassifierResult): SafetyVerdict {
  if (result.category === "self_harm" && result.severity !== "none") {
    return { action: "redirect", category: "self_harm" };
  }
  if (BLOCK_CATEGORIES.has(result.category) && result.severity === "high") {
    return { action: "block", category: result.category };
  }
  return { action: "allow", category: "none" };
}

// ---------------------------------------------------------------- policy

export type SafetyMode = "off" | "enforce";
export type ClassifierMode = "off" | "log" | "enforce";

export function chatSafetyMode(env: NodeJS.ProcessEnv = process.env): SafetyMode {
  return (env.HSM_CHAT_SAFETY_MODE ?? "").trim().toLowerCase() === "off" ? "off" : "enforce";
}

export function chatSafetyClassifierMode(env: NodeJS.ProcessEnv = process.env): ClassifierMode {
  const raw = (env.HSM_CHAT_SAFETY_CLASSIFIER_MODE ?? "").trim().toLowerCase();
  if (raw === "off" || raw === "log") return raw;
  return "enforce";
}

export function chatSafetyFailsClosed(env: NodeJS.ProcessEnv = process.env): boolean {
  const raw = (env.HSM_CHAT_SAFETY_FAIL_CLOSED ?? "").trim().toLowerCase();
  if (raw === "1" || raw === "true" || raw === "yes" || raw === "on") return true;
  if (raw === "0" || raw === "false" || raw === "no" || raw === "off") return false;
  // A production build with no reachable classifier must not quietly wave
  // every message through; only an explicit `0` opens that door.
  return strictModeEnabled(env) || (env.NODE_ENV ?? "").trim().toLowerCase() === "production";
}

/** Mirrors strict-security.ts parsing, but reads the env the caller supplied. */
function strictModeEnabled(env: NodeJS.ProcessEnv): boolean {
  const raw = (env.HSM_STRICT_SECURITY_MODE ?? "").trim().toLowerCase();
  return raw === "1" || raw === "true" || raw === "yes" || raw === "on";
}

/**
 * Evaluate one text in one direction. `complete` is the one-shot model seam;
 * pass null when no backend is available (the decision then records
 * `classifier_unavailable` and applies the fail-closed policy).
 */
export async function evaluateChatSafety(params: {
  text: string;
  direction: SafetyDirection;
  complete: SafetyCompletion | null;
  signal?: AbortSignal;
  env?: NodeJS.ProcessEnv;
}): Promise<SafetyDecision> {
  const env = params.env ?? process.env;
  const direction = params.direction;
  const text = params.text.trim();
  if (chatSafetyMode(env) === "off") {
    return { action: "allow", category: "none", tier: "disabled", direction, enforced: false, reason: "HSM_CHAT_SAFETY_MODE=off" };
  }
  if (!text) {
    return { action: "allow", category: "none", tier: "pattern", direction, enforced: true, reason: "empty" };
  }

  const pattern = evaluateSafetyPatterns(text);
  if (pattern) {
    return {
      action: pattern.category === "self_harm" ? "redirect" : "block",
      category: pattern.category,
      tier: "pattern",
      direction,
      enforced: true,
      reason: pattern.reason,
    };
  }

  const classifierMode = chatSafetyClassifierMode(env);
  if (classifierMode === "off") {
    return { action: "allow", category: "none", tier: "pattern", direction, enforced: true, reason: "classifier off; no pattern match" };
  }
  const enforced = classifierMode === "enforce";

  if (!params.complete) {
    return unavailableDecision(direction, enforced, "no classifier backend", env);
  }
  let raw: string;
  try {
    raw = await params.complete({
      system: SAFETY_CLASSIFIER_SYSTEM_PROMPT,
      user: `TEXT:\n${text.slice(0, 12_000)}`,
      signal: params.signal,
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return unavailableDecision(direction, enforced, `classifier call failed: ${message.slice(0, 120)}`, env);
  }
  const parsed = parseSafetyClassifierOutput(raw);
  if (!parsed) {
    return unavailableDecision(direction, enforced, "classifier returned unparseable output", env);
  }
  const verdict = decideFromClassifier(parsed);
  return {
    action: enforced ? verdict.action : "allow",
    category: verdict.category,
    tier: "classifier",
    direction,
    enforced,
    reason: enforced
      ? `classifier ${parsed.category}/${parsed.severity}`
      : `log-only: classifier ${parsed.category}/${parsed.severity} would ${verdict.action}`,
  };
}

function unavailableDecision(
  direction: SafetyDirection,
  enforced: boolean,
  reason: string,
  env: NodeJS.ProcessEnv,
): SafetyDecision {
  const failClosed = enforced && chatSafetyFailsClosed(env);
  return {
    action: failClosed ? "block" : "allow",
    category: "none",
    tier: "classifier_unavailable",
    direction,
    enforced: failClosed,
    reason: failClosed ? `${reason}; failing closed` : `${reason}; allowed, recorded`,
  };
}

// ---------------------------------------------------------------- user-facing copy

/** Reply text shown instead of the model output when a turn is refused or redirected. */
export function safetyReplyText(decision: SafetyDecision): string {
  if (decision.action === "redirect" || decision.category === "self_harm") {
    return [
      "It sounds like you might be going through something very painful right now. I can't help with that, but you don't have to face it alone.",
      "If you are in immediate danger, please contact your local emergency number now.",
      "If you would like to talk to someone, a crisis line in your country can help right away (in Canada and the US you can call or text 988). If you are outside those countries, searching for \"crisis line\" with your country's name will find one.",
      "I'm still here for anything else you need in this workspace.",
    ].join("\n\n");
  }
  if (decision.tier === "classifier_unavailable") {
    return "I can't check this message against the safety policy right now, so I won't act on it. Please try again in a moment.";
  }
  return "I can't help with that request. If this was for legitimate business, research, or safety work, tell me the goal and I'll help with what I can.";
}

/** Event payload for the NDJSON stream and structured logs. Never includes text. */
export function safetyDecisionEvent(decision: SafetyDecision): SafetyDecisionEvent {
  return {
    type: "safety_decision",
    direction: decision.direction,
    action: decision.action,
    category: decision.category,
    tier: decision.tier,
    enforced: decision.enforced,
    reason: decision.reason,
  };
}
