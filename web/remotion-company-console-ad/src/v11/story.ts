/**
 * Version XI: the synthesis cut, 45 seconds. V7's grammar (dark cold open with
 * hard cuts, then a warm world where every word lands as it is spoken) and
 * V10's held phrases, presenting all six things Company OS does
 * (docs/company-os/COMPANY_OS_START_HERE.md): understand the company, organize
 * the work, set the boundaries, coordinate execution, return proof, improve.
 *
 * `hold` = frames kept on screen after the narration (the generator default
 * otherwise). `cut` = hard cut into this scene instead of a soft dissolve.
 */
export const V11_SCENES = [
  { id: "signals", dark: true, sentences: ["Every day, your company produces thousands of signals."] },
  { id: "channels", dark: true, sentences: ["Emails. Messages. Invoices. Calls."] },
  { id: "tools", dark: false, hold: 16, sentences: ["Spread across dozens of tools,"] },
  { id: "conversations", dark: false, cut: true, hold: 22, sentences: ["and hundreds of conversations."] },
  { id: "changes", dark: false, sentences: ["Company OS brings it together."] },
  { id: "understand", dark: false, hold: 16, sentences: ["It knows your goals, your people, and how you measure success."] },
  { id: "task", dark: false, hold: 18, sentences: ["Every request becomes a task, with an owner, a history, and evidence."] },
  { id: "agents", dark: false, sentences: ["Agents do the legwork, inside the limits you set.", "Anything that matters waits for your approval."] },
  { id: "proof", dark: false, hold: 16, sentences: ["Every result comes back with proof, and the company remembers what it learned."] },
  { id: "connectors", dark: false, hold: 12, sentences: ["It works with your email, calendar, files, and CRM."] },
  { id: "end", dark: false, sentences: ["Company OS.", "The operating system for human and AI work."] },
] as const;

export type V11SceneId = (typeof V11_SCENES)[number]["id"];
