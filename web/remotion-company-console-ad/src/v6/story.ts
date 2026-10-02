/**
 * V6 launch script, structured like an agency SaaS launch video:
 * hook, problem, reveal, features, close. Each sentence is voiced separately
 * so the picture keys off exact speech timings.
 */
export const V6_SCENES = [
  { id: "hook", statement: "Hundreds of small requests.", sentences: ["Your company runs on hundreds of small requests."] },
  {
    id: "problem",
    statement: "Some slip through the cracks.",
    sentences: ["They arrive by email, in chat, and in meetings.", "And some of them slip through the cracks."],
  },
  {
    id: "reveal",
    statement: "Every request, a task.",
    sentences: ["Company OS turns every request into a task.", "One owner. One clear next step."],
  },
  {
    id: "agents",
    statement: "Agents inside the tools you already use.",
    sentences: ["AI agents pick up the legwork, inside the tools your team already uses."],
  },
  {
    id: "control",
    statement: "People approve what matters.",
    sentences: ["When something matters, like a payment or a promise, a person approves it."],
  },
  {
    id: "record",
    statement: "Every step, with its reason.",
    sentences: ["Every step is recorded, with its reason and its evidence."],
  },
  {
    id: "ask",
    statement: "Ask. Check the answer.",
    sentences: ["Ask anything in plain words.", "Get an answer you can check."],
  },
  {
    id: "close",
    statement: "Company OS",
    sentences: ["Company OS.", "Your company's work, in one place, with people in charge."],
  },
] as const;

export type V6SceneId = (typeof V6_SCENES)[number]["id"];
