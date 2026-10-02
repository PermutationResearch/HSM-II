/**
 * Version X: V7 remade. Same script, voice, and scenes as V7; the "hundreds"
 * line is split at its comma so each phrase gets its own held shot.
 */
export const V10_SCENES = [
  { id: "signals", dark: true, sentences: ["Every day, your company produces thousands of small signals."] },
  { id: "channels", dark: true, sentences: ["Emails. Messages. Invoices. Calls."] },
  { id: "sense", dark: true, sentences: ["The hard part isn't collecting them.", "It's making sense of all of it."] },
  {
    id: "sifting",
    dark: false,
    sentences: ["So your team ends up sifting through inboxes, threads, and spreadsheets, trying to work out who owns what."],
  },
  { id: "hundreds", dark: false, sentences: ["Across dozens of tools,", "and hundreds of conversations."] },
  {
    id: "fragments",
    dark: false,
    sentences: ["Connecting the pieces, and deciding what should happen next, quickly overwhelms even the best teams."],
  },
  { id: "changes", dark: false, sentences: ["Company OS changes that."] },
  {
    id: "platform",
    dark: false,
    sentences: ["A platform of AI agents and people, working from one shared record of your company's work."],
  },
  {
    id: "monitor",
    dark: false,
    sentences: ["Every request becomes a task, with an owner, a history, and the evidence attached."],
  },
  {
    id: "approve",
    dark: false,
    sentences: ["Agents do the legwork.", "Anything that matters waits for a person to approve it."],
  },
  {
    id: "connectors",
    dark: false,
    sentences: ["Company OS connects to the tools you already use, like email, calendars, files, and your CRM."],
  },
  { id: "steps", dark: false, sentences: ["Connect your tools, set your rules, and review the first tasks together."] },
  { id: "end", dark: false, sentences: ["Company OS.", "Focus on the work that matters."] },
] as const;

export type V10SceneId = (typeof V10_SCENES)[number]["id"];
