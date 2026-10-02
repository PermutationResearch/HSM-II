/**
 * Version XIII: V12 (one request, one continuous shot) filmed in the real ZERON desktop app. The camera never cuts away
 * from a single supplier email: lost in the noise, lifted out on the horizon,
 * then turned into owned, evidenced, approved, receipted and remembered work.
 * Mixes V5/V8 (horizon glow, one spine), V7 (spoken typography, dark to warm),
 * V10 (held phrases) and V11 (every capability shown in product).
 *
 * `lead` / `hold` = frames of picture before the first word / after the last.
 */
export const V13_SCENES = [
  { id: "one", dark: true, lead: 20, sentences: ["This is one email."] },
  { id: "supplier", dark: true, hold: 16, sentences: ["A supplier, asking to be paid."] },
  { id: "inbox", dark: true, hold: 22, sentences: ["Today, it lands in an inbox with three hundred others."] },
  { id: "lost", dark: true, hold: 16, sentences: ["It gets forwarded, copied, and forgotten."] },
  { id: "turn", dark: false, lead: 50, hold: 16, sentences: ["With Company OS, it doesn't get lost."] },
  { id: "task", dark: false, hold: 20, sentences: ["It becomes a task, with an owner and a deadline."] },
  { id: "agent", dark: false, hold: 26, sentences: ["An agent gathers the evidence, inside the limits you set."] },
  { id: "decide", dark: false, hold: 26, sentences: ["Then it waits for the one person who should decide."] },
  { id: "receipt", dark: false, hold: 28, sentences: ["Every step leaves a receipt, and the company remembers."] },
  { id: "flow", dark: false, hold: 40, sentences: ["One email. One owner. Nothing lost."] },
  { id: "end", dark: false, sentences: ["Company OS.", "The operating system for human and AI work."] },
] as const;

export type V13SceneId = (typeof V13_SCENES)[number]["id"];
