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
    "Intelligence composes agents, tools, and tasks into runs from your live signal—you stay at the edge with Approvals, DRIs, and Sentinel.",

  railChatReminder:
    "Same spine everywhere: chat steers work; the ledger records truth; edge humans only where policy or Sentinel requires it.",

  quickStartTitle: "One seamless operating loop",

  /** Strategic moat — short; dashboard hero under title */
  strategicMoatBlurb:
    "Our lane: AI replaces permanent middle-management relay. An intelligence layer composes capabilities—patterns in data, workflow, skills—into solutions your agents execute. People shift to the edge: contributors, DRIs, player-coaches, closer to customers and the actual work.",

  /** Hands-on bridge — how the console delivers that without extra layers */
  quickStartLead:
    "No separate “AI silo”: pick your company, run Issues and agents from one workspace, and enforce human judgment only where you wire Approvals and Sentinel. Guardrails and roster live under your control.",

  step1Title: "Pick the company you’re running",
  step1Body:
    "The header selector is the boundary: agents, tasks, and memory you see are the live record for that business only.",

  step2Title: "Composition through Issues",
  step2Body:
    "create and move work here — status, assignees, and DRIs stay on the record; agents pull from the same graph.",

  step3Title: "Humans at the edge",
  step3Body:
    "where required sign-offs land before agents continue. Sentinel highlights runs to review for security or policy.",

  rosterFooterHint:
    "You choose the agent; chat ties back to your tasks. No duplicate coordination layer above the ledger.",

  legacyCompanyOsSubtitle:
    "Intelligence layer + edge operators in one stack—agents, Issues, Approvals, Sentinel on your deploy.",
} as const;
