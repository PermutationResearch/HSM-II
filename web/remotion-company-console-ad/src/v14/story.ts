/**
 * Version XIV: "The glue." A human story, not a product tour. It is 11:48 PM and
 * Maya is still the glue between her company's tools; her AI can write the email
 * but knows nothing about her company. Then morning: the agents did the legwork
 * overnight, inside her limits, and one decision waits for her yes. It closes on
 * the pull of the next step of AI, with no invented statistics and no claim that
 * anyone already works this way.
 *
 * Grammar carried from V3-V13: ink and grey type (italic serif for emphasis,
 * colour only on status dots and light), no grids, no cartoon props, no empty
 * frames, phrases held long enough to read, no sentence changes background.
 * `lead` / `hold` = frames of picture before the first word / after the last.
 */
export const V14_SCENES = [
  { id: "night", dark: true, lead: 30, hold: 14, sentences: ["It's 11:48 PM."] },
  { id: "maya", dark: true, sentences: ["Maya runs a twelve-person company.", "She has AI. Everyone does."] },
  { id: "blind", dark: true, hold: 16, sentences: ["It can write the email.", "It just doesn't know who approved the invoice, or what she promised a customer last Tuesday."] },
  { id: "glue", dark: true, hold: 18, sentences: ["So Maya becomes the glue."] },
  { id: "chores", dark: true, hold: 14, sentences: ["Copying. Pasting. Chasing. Remembering."] },
  { id: "turn", dark: true, lead: 36, hold: 22, sentences: ["What if your AI actually worked for your company?"] },
  { id: "morning", dark: false, lead: 44, hold: 12, sentences: ["Good morning, Maya.", "One thing needs you today."] },
  { id: "overnight", dark: false, hold: 16, sentences: ["Overnight, the agents did the legwork, inside the limits she set."] },
  { id: "yes", dark: false, hold: 18, sentences: ["A payment waits for her yes.", "Everything else is handled, and remembered."] },
  { id: "next", dark: false, hold: 14, sentences: ["The next great companies will work this way.", "Not with more people. Without the glue work."] },
  { id: "question", dark: true, lead: 16, hold: 20, sentences: ["The only question is whether yours is one of them."] },
  { id: "end", dark: true, lead: 10, sentences: ["Company OS.", "AI that works for your company."] },
] as const;

export type V14SceneId = (typeof V14_SCENES)[number]["id"];
