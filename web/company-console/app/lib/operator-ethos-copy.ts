/**
 * Operator-facing copy — bridges product moat (intelligence layer, edge humans) with operations
 * (agents, Issues, Approvals, Sentinel, DRIs). Companies run one seamless spine: ledger + composition + guardrails.
 */
export const OPERATOR_ETHOS = {
  sidebarBrand: "Your company console",

  sidebarEyebrow: "Yours to run",

  sidebarOwnershipLine:
    "Standing coordination runs through agents and Company OS—your people stay at the edge with DRIs, approvals, and coaches, not relay chains.",

  companySelectTitle: "Switch the business you are operating in this session",

  stackSectionLabel: "Your stack link",

  stackSectionHint:
    "Public SDK demos and hosted examples require hosted Company OS API access (HSM_COMPANY_API_URL + HSM_COMPANY_API_TOKEN). This console talks to your Company OS API; keys, database, and process live in your environment.",

  railTagline:
    "Governed runs of agents, tools, and tasks, recorded with evidence—you stay at the edge with Approvals, DRIs, and Sentinel.",

  railChatReminder:
    "Same spine everywhere: chat steers work; the ledger records truth; edge humans only where policy or Sentinel requires it.",

  quickStartTitle: "Choose a goal. Move it forward. Review the result.",

  /** Strategic moat — short; dashboard hero under title */
  strategicMoatBlurb:
    "Our goal: reduce permanent middle-management relay. Governed runs of agents, tools, and tasks carry work forward with evidence and approvals your people can inspect. People shift to the edge: contributors, DRIs, player-coaches, closer to customers and the actual work.",

  /** Hands-on bridge — how the console delivers that without extra layers */
  quickStartLead:
    "Start with a result that matters to you. Your brief, priorities, and decisions guide the work; tasks and evidence show what happened and what still needs your judgment.",

  step1Title: "Choose what matters",
  step1Body:
    "Define the outcome, why it matters, and what would make the work useful.",

  step2Title: "Move the work forward",
  step2Body:
    "Create work, choose an owner, and adjust priorities. Your choices stay connected to the task.",

  step3Title: "Review what changed",
  step3Body:
    "Inspect results and evidence before deciding your next step. Handle required approvals as work progresses.",

  rosterFooterHint:
    "You choose the agent; chat ties back to your tasks. No duplicate coordination layer above the ledger.",

  legacyCompanyOsSubtitle:
    "Governed agent runs + edge operators in one stack—agents, Issues, Approvals, Sentinel on your deploy.",
} as const;
