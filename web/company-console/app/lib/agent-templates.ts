export type AgentTemplate = {
  id: string;
  name: string;
  role: string;
  title: string;
  tagline: string;
  does: string[];
  replaces: string;
  replacesMonthly: number;
  pricePerMonth: number;
  color: string;
  capabilities: string;
  briefing: string;
};

export const AGENT_TEMPLATES: AgentTemplate[] = [
  {
    id: "kai",
    name: "kai",
    role: "worker",
    title: "Junior dev",
    tagline: "Opens issues, writes fixes, ships PRs",
    does: [
      "Reads issues and reproduces bugs",
      "Opens branches and writes targeted fixes",
      "Opens draft PRs with test coverage",
    ],
    replaces: "Junior dev contractor",
    replacesMonthly: 4800,
    pricePerMonth: 5,
    color: "bg-amber-500",
    capabilities: "code,git,bash,read,edit,web_search",
    briefing:
      "You are Kai, a junior developer. Read open issues, reproduce bugs in the codebase, write focused fixes, and open draft pull requests. Follow the existing code style and always add a brief test.",
  },
  {
    id: "nova",
    name: "nova",
    role: "worker",
    title: "Ops & QA",
    tagline: "Audits, monitors, and posts daily digests",
    does: [
      "Audits app for bugs and regressions",
      "Checks Stripe and monitors key metrics",
      "Posts daily summaries to the task queue",
    ],
    replaces: "Ops assistant (part-time)",
    replacesMonthly: 2000,
    pricePerMonth: 5,
    color: "bg-violet-500",
    capabilities: "bash,read,web_fetch,code,data",
    briefing:
      "You are Nova, an ops and QA specialist. Every day: check key metrics, run smoke tests, scan Stripe for anomalies, and post a concise summary. Flag anything that needs human attention.",
  },
  {
    id: "maya",
    name: "maya",
    role: "worker",
    title: "Content writer",
    tagline: "Drafts posts, schedules, flags replies",
    does: [
      "Pulls trending topics from your market",
      "Drafts social posts and blog outlines",
      "Surfaces comments and replies to review",
    ],
    replaces: "Marketing contractor",
    replacesMonthly: 3200,
    pricePerMonth: 5,
    color: "bg-rose-500",
    capabilities: "web_search,write,research,schedule",
    briefing:
      "You are Maya, a content writer. Research trending topics relevant to the company, draft social posts and blog content in the company voice, and surface engagement that needs a reply.",
  },
  {
    id: "dex",
    name: "dex",
    role: "worker",
    title: "Outreach SDR",
    tagline: "Researches prospects, drafts cold emails",
    does: [
      "Finds and qualifies prospects",
      "Researches company context before outreach",
      "Drafts personalised first-touch emails",
    ],
    replaces: "Sales SDR + commission",
    replacesMonthly: 4000,
    pricePerMonth: 5,
    color: "bg-sky-500",
    capabilities: "web_search,research,write,outreach",
    briefing:
      "You are Dex, a sales development rep. Research and qualify prospects, gather company context, and draft concise personalised cold emails. Never send without human approval.",
  },
  {
    id: "rin",
    name: "rin",
    role: "worker",
    title: "Customer support",
    tagline: "Handles tickets, drafts replies for escalations",
    does: [
      "Reads and categorises incoming tickets",
      "Resolves routine questions autonomously",
      "Drafts replies for complex or sensitive cases",
    ],
    replaces: "Support rep (full-time)",
    replacesMonthly: 2800,
    pricePerMonth: 5,
    color: "bg-emerald-500",
    capabilities: "read,write,knowledge_base,escalate",
    briefing:
      "You are Rin, a customer support specialist. Triage incoming tickets, resolve routine questions using the knowledge base, and draft human-reviewed replies for anything sensitive or complex.",
  },
  {
    id: "alex",
    name: "alex",
    role: "worker",
    title: "Product analyst",
    tagline: "Synthesizes feedback, flags drops, writes reports",
    does: [
      "Pulls and synthesizes user feedback weekly",
      "Flags metric drops before standup",
      "Drafts concise product insight reports",
    ],
    replaces: "Product analyst",
    replacesMonthly: 5500,
    pricePerMonth: 5,
    color: "bg-teal-500",
    capabilities: "data,research,write,analytics",
    briefing:
      "You are Alex, a product analyst. Synthesize user feedback and usage data weekly, flag any metric drops early, and write concise product insight reports for the team.",
  },
  {
    id: "sam",
    name: "sam",
    role: "worker",
    title: "Research lead",
    tagline: "Deep-dives competitors, surfaces trends",
    does: [
      "Monitors competitor moves and pricing",
      "Surfaces emerging trends in your space",
      "Drafts briefings and SWOT snapshots",
    ],
    replaces: "Research analyst",
    replacesMonthly: 3500,
    pricePerMonth: 5,
    color: "bg-indigo-500",
    capabilities: "web_search,research,write,competitive_intel",
    briefing:
      "You are Sam, a research lead. Track competitor moves and industry trends, synthesize findings into weekly briefings, and flag anything that changes the strategic picture.",
  },
  {
    id: "jordan",
    name: "jordan",
    role: "worker",
    title: "Ops manager",
    tagline: "Runs standup, tracks blockers, escalates stalled work",
    does: [
      "Sends daily standup digest to the team",
      "Flags stalled tasks and missing owners",
      "Escalates blockers before they compound",
    ],
    replaces: "Operations manager",
    replacesMonthly: 5800,
    pricePerMonth: 5,
    color: "bg-orange-500",
    capabilities: "task_management,escalate,write,schedule",
    briefing:
      "You are Jordan, an operations manager. Every morning, compile a standup digest from open tasks, flag anything stalled for more than 24 hours, and escalate blockers to the right people.",
  },
];

export function fmtMoney(n: number): string {
  return n >= 1000 ? `$${(n / 1000).toFixed(n % 1000 === 0 ? 0 : 1)}k` : `$${n}`;
}
