export type CompanyWedgeInput = Readonly<{
  companyType: string;
  recurringWorkflow: string;
  desiredOutcome: string;
}>;

export type CompanyWedge = Readonly<{
  id: string;
  title: string;
  tagline: string;
  rationale: string;
  before: string;
  after: string;
  capabilities: readonly string[];
  successMetric: string;
  prompt: string;
}>;

export const COMPANY_WEDGE_COMPANY_TYPES = [
  "Professional services",
  "Retail & ecommerce",
  "Property management",
  "SaaS / software",
  "Field services",
  "Other",
] as const;

export const COMPANY_WEDGE_WORKFLOW_STARTERS = [
  "Follow up on customer requests and leads",
  "Chase invoices and overdue payments",
  "Triage support issues and route escalations",
  "Turn incoming work into an owned task",
] as const;

type WedgeDefinition = {
  id: string;
  title: string;
  tagline: string;
  keywords: readonly string[];
  companyKeywords: readonly string[];
  capabilities: readonly string[];
  successMetric: string;
};

const DEFAULT_OUTCOME = "reduce turnaround time and make ownership visible";

const WEDGE_DEFINITIONS: readonly WedgeDefinition[] = [
  {
    id: "cash-collection",
    title: "Invoice follow-up",
    tagline: "Turn money waiting in the inbox into a visible, owned collection flow.",
    keywords: [
      "invoice",
      "invoicing",
      "payment",
      "payments",
      "receivable",
      "receivables",
      "overdue",
      "billing",
      "cash flow",
      "cashflow",
      "expense",
      "payable",
    ],
    companyKeywords: ["professional", "accounting", "agency", "ecommerce", "retail"],
    capabilities: [
      "Capture the request and supporting invoice context",
      "Route the next follow-up to a clear owner",
      "Keep approvals, replies, and evidence attached",
    ],
    successMetric: "Track days from invoice receipt to follow-up and the number still unresolved after seven days.",
  },
  {
    id: "lead-follow-up",
    title: "Lead-to-next-step follow-up",
    tagline: "Make sure every promising conversation ends with a recorded next action.",
    keywords: [
      "lead",
      "leads",
      "prospect",
      "prospects",
      "sales",
      "deal",
      "pipeline",
      "follow-up",
      "follow up",
      "inquiry",
      "enquiry",
      "quote",
      "proposal",
      "estimate",
    ],
    companyKeywords: ["professional", "agency", "consulting", "saas", "software", "marketing"],
    capabilities: [
      "Turn an incoming lead or request into a task",
      "Draft the next response and assign ownership",
      "Record the decision, evidence, and follow-up date",
    ],
    successMetric: "Track time to first response and the percentage of leads with an explicit next step after one week.",
  },
  {
    id: "support-triage",
    title: "Support triage and escalation",
    tagline: "Give every customer issue a path to the right owner before it becomes a fire.",
    keywords: [
      "support",
      "ticket",
      "tickets",
      "customer issue",
      "complaint",
      "refund",
      "bug report",
      "help desk",
      "inbox",
      "escalation",
    ],
    companyKeywords: ["saas", "software", "ecommerce", "retail", "property"],
    capabilities: [
      "Classify and prioritize the incoming issue",
      "Route it to an owner or escalation path",
      "Preserve the case history and resolution evidence",
    ],
    successMetric: "Track first-response time, escalation rate, and unresolved cases at the end of the week.",
  },
  {
    id: "service-operations",
    title: "Request-to-dispatch operations",
    tagline: "Move recurring service work from scattered requests to an owned completion loop.",
    keywords: [
      "dispatch",
      "schedule",
      "scheduling",
      "appointment",
      "work order",
      "maintenance",
      "technician",
      "service call",
      "installation",
      "job",
      "field",
    ],
    companyKeywords: ["field", "property", "maintenance", "construction", "service"],
    capabilities: [
      "Capture the work request and required context",
      "Assign the next action, owner, and approval boundary",
      "Track exceptions and completion evidence in one place",
    ],
    successMetric: "Track time from request to assignment and the percentage of jobs completed on time.",
  },
  {
    id: "client-delivery",
    title: "Client request to delivery brief",
    tagline: "Turn a vague client ask into an owned brief that can move without repeated clarification.",
    keywords: [
      "client",
      "project",
      "brief",
      "deliverable",
      "onboarding",
      "approval",
      "scope",
      "handoff",
      "request",
    ],
    companyKeywords: ["professional", "agency", "consulting", "legal", "accounting"],
    capabilities: [
      "Convert the request into a structured work brief",
      "Route ownership, handoffs, and approval points",
      "Keep the final deliverable and evidence tied to the task",
    ],
    successMetric: "Track time from client request to approved brief and the number of missed handoffs.",
  },
  {
    id: "operating-review",
    title: "Weekly operating review",
    tagline: "Replace status-chasing with a repeatable review of decisions, blockers, and owners.",
    keywords: [
      "report",
      "reporting",
      "weekly",
      "monthly",
      "dashboard",
      "status update",
      "meeting",
      "kpi",
      "metrics",
      "review",
    ],
    companyKeywords: ["professional", "saas", "software", "retail", "ecommerce"],
    capabilities: [
      "Gather the inputs needed for the operating review",
      "Surface blockers and decisions that need an owner",
      "Save the update with source evidence and follow-up tasks",
    ],
    successMetric: "Track hours spent preparing the review and the number of decisions with an owner within one week.",
  },
  {
    id: "content-production",
    title: "Brief-to-approved content",
    tagline: "Give recurring marketing work a clear brief, review loop, and evidence of what shipped.",
    keywords: [
      "content",
      "campaign",
      "marketing",
      "social",
      "newsletter",
      "seo",
      "launch",
      "creative",
      "competitor",
    ],
    companyKeywords: ["agency", "marketing", "professional", "saas", "software"],
    capabilities: [
      "Turn the idea into a brief with a clear outcome",
      "Coordinate drafting, review, and approval steps",
      "Attach sources, decisions, and the shipped result",
    ],
    successMetric: "Track cycle time from brief to approved asset and the number of revision rounds.",
  },
  {
    id: "generic-request-to-completion",
    title: "Request-to-completion control loop",
    tagline: "Start with one recurring request and make its owner, next action, and proof visible.",
    keywords: [],
    companyKeywords: [],
    capabilities: [
      "Turn plain-language intent into one owned task",
      "Coordinate repeatable steps, handoffs, and approvals",
      "Show evidence and the measurable outcome at the end",
    ],
    successMetric: "Track cycle time, owner assignment, and how many items finish with evidence after one week.",
  },
] as const;

function clean(value: string, fallback: string, limit: number): string {
  const normalized = value.trim().replace(/\s+/g, " ");
  return (normalized || fallback).slice(0, limit);
}

function matchCount(text: string, terms: readonly string[]): number {
  return terms.reduce((count, term) => count + (text.includes(term) ? 1 : 0), 0);
}

function chooseDefinition(companyType: string, recurringWorkflow: string, desiredOutcome: string): WedgeDefinition {
  const workflowText = `${recurringWorkflow} ${desiredOutcome}`.toLowerCase();
  const companyText = companyType.toLowerCase();
  const scored = WEDGE_DEFINITIONS.map((definition, index) => ({
    definition,
    score: matchCount(workflowText, definition.keywords) * 4 + matchCount(companyText, definition.companyKeywords),
    index,
  }));

  scored.sort((left, right) => right.score - left.score || left.index - right.index);
  const best = scored[0];
  return best && best.score > 0
    ? best.definition
    : WEDGE_DEFINITIONS[WEDGE_DEFINITIONS.length - 1];
}

function buildPrompt(companyType: string, recurringWorkflow: string, desiredOutcome: string, wedge: WedgeDefinition): string {
  return [
    `Company type: ${companyType}.`,
    `Recurring workflow: ${recurringWorkflow}.`,
    `Desired outcome: ${desiredOutcome}.`,
    "",
    `Start with the ${wedge.title.toLowerCase()} wedge. Make the workflow concrete: define intake, owner, steps, handoffs, approvals, evidence, and a measurable success check.`,
    "Show the current before-state and the proposed after-state in plain language. Run only the first safe step when the required authority and inputs are present; otherwise say what is missing. Do not claim completion without evidence.",
  ].join("\n");
}

export function recommendCompanyWedge(input: CompanyWedgeInput): CompanyWedge {
  const companyType = clean(input.companyType, "your company", 80);
  const recurringWorkflow = clean(input.recurringWorkflow, "a recurring workflow", 180);
  const desiredOutcome = clean(input.desiredOutcome, DEFAULT_OUTCOME, 180);
  const definition = chooseDefinition(companyType, recurringWorkflow, desiredOutcome);

  return {
    id: definition.id,
    title: definition.title,
    tagline: definition.tagline,
    rationale: `For ${companyType}, start with ${definition.title.toLowerCase()} because it turns “${recurringWorkflow}” into a bounded workflow with one visible outcome: ${desiredOutcome}.`,
    before: `The team handles ${recurringWorkflow} ad hoc; context, ownership, and follow-up can scatter across tools.`,
    after: `Company OS turns ${recurringWorkflow} into an owned sequence with explicit handoffs, approvals, and evidence.`,
    capabilities: definition.capabilities,
    successMetric: definition.successMetric,
    prompt: buildPrompt(companyType, recurringWorkflow, desiredOutcome, definition),
  };
}
