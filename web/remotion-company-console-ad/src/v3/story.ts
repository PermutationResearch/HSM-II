/**
 * Version III script: plain language for people who have never seen
 * Company OS. One running example (Acme Studio paying a supplier) carries
 * every scene. Each sentence is voiced separately so beats land on speech.
 */
export const V3_SCENES = [
  {
    id: "intro",
    chapter: "What it is",
    headline: ["Where your company's", "*work* lives."],
    sub: "Requests, tasks, and decisions, in one place.",
    sentences: [
      "Every company runs on work.",
      "Requests come in, tasks get done, decisions get made.",
      "Company OS is the place where all of that work lives.",
    ],
  },
  {
    id: "problem",
    chapter: "The problem",
    headline: ["Today, work is", "*scattered*."],
    sub: "Email, chat, spreadsheets, and memory.",
    sentences: [
      "Today, that work is scattered.",
      "A request arrives by email, gets discussed in chat, and ends up in someone's head.",
      "So when someone asks where things stand, nobody really knows.",
    ],
  },
  {
    id: "tasks",
    chapter: "Tasks",
    headline: ["Every request becomes", "a *task*."],
    sub: "A clear goal and one owner.",
    sentences: [
      "In Company OS, every request becomes a task.",
      "Each task has a clear goal and one owner.",
      "Nothing important depends on someone remembering it.",
    ],
  },
  {
    id: "agents",
    chapter: "Agents",
    headline: ["People and agents,", "*together*."],
    sub: "Agents do the legwork with the tools you connect.",
    sentences: [
      "Your team works side by side with AI agents.",
      "Agents do the legwork. They read the email, find the purchase order, and check the invoice.",
      "They work with the tools you connect, like email, calendars, and files.",
    ],
  },
  {
    id: "control",
    chapter: "Control",
    headline: ["You stay", "*in charge*."],
    sub: "Important steps wait for a person.",
    sentences: [
      "But you stay in charge.",
      "When a step matters, like paying a supplier or making a promise, it waits for a person.",
      "Agents prepare the work. People make the call.",
    ],
  },
  {
    id: "record",
    chapter: "Record",
    headline: ["Every step leaves", "a *record*."],
    sub: "Who did what, when, and why.",
    sentences: [
      "Every step leaves a record.",
      "What happened, who did it, and why, with the files and approvals attached.",
      "You never have to piece the story together again.",
    ],
  },
  {
    id: "memory",
    chapter: "Memory",
    headline: ["It", "*remembers*."],
    sub: "What one task learns, the next one knows.",
    sentences: [
      "Company OS also remembers.",
      "What it learns on one task, like a supplier's payment terms, is ready for the next one.",
      "So work starts with context, not from scratch.",
    ],
  },
  {
    id: "ask",
    chapter: "Ask",
    headline: ["Just", "*ask*."],
    sub: "Plain questions, answers with evidence.",
    sentences: [
      "And you can simply ask.",
      "What's holding up the October payroll?",
      "You get a clear answer, with the evidence behind it.",
    ],
  },
  {
    id: "continuity",
    chapter: "Continuity",
    headline: ["The work stays", "in *view*."],
    sub: "Anyone can pick it up.",
    sentences: [
      "People change roles. Conversations end. Agents finish their part.",
      "The work stays in view.",
      "Anyone can see where things stand, and choose the next step.",
    ],
  },
  {
    id: "close",
    chapter: "Company OS",
    headline: ["Company OS"],
    sub: "Your company's work, in one place, with people in charge.",
    sentences: ["Company OS.", "Your company's work, in one place, with people in charge."],
  },
] as const;

export type V3SceneId = (typeof V3_SCENES)[number]["id"];
