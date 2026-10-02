/**
 * Version XVI: "Company OS in 60 seconds." A voiced product explainer after the
 * Boxd.sh one-minute film (hero object, captions bottom-left with marked key
 * words, exploded diagram, time scrub, logo end card), warmed with the editorial
 * collage and rotating end-card phrases of the Claude Opus 4.6 film. No invented
 * testimonials: example requests stand in for customer quotes.
 *
 * `keys` = words that get a clay marker behind them in the caption (text stays ink/ivory).
 */
export const V16_SCENES = [
  { id: "this", dark: true, lead: 24, keys: ["company", "os"], sentences: ["This is Company OS."] },
  { id: "system", dark: false, keys: ["goals", "people", "rules"], sentences: ["An operating system for your company.", "Your goals, your people, and your rules, in one place."] },
  { id: "requests", dark: false, keys: ["task"], sentences: ["Every request that comes in, an email, a call, a message, becomes a task."] },
  { id: "owned", dark: false, keys: ["owner", "deadline", "evidence"], sentences: ["Each one has an owner, a deadline, and the evidence attached."] },
  { id: "agents", dark: true, keys: ["agents", "limits"], sentences: ["Then AI agents pick up the work, inside the limits you set."] },
  { id: "fence", dark: true, keys: ["read", "draft", "match", "without"], sentences: ["They can read, draft, and match.", "They can't spend money or promise anything without you."] },
  { id: "waits", dark: true, keys: ["person"], sentences: ["Anything that matters waits for a person."] },
  { id: "approve", dark: false, keys: ["tap", "receipt"], sentences: ["You approve it in one tap, and the receipt is saved."] },
  { id: "replay", dark: true, keys: ["recorded", "who", "why"], sentences: ["Every step is recorded, so you can always see who did what, and why."] },
  { id: "memory", dark: false, keys: ["remembers"], sentences: ["And what it learns, it remembers for next time."] },
  { id: "connect", dark: true, keys: ["email", "calendar", "files", "crm"], sentences: ["It works with the tools you already use: email, calendar, files, and your CRM."] },
  { id: "end", dark: false, lead: 12, keys: [], sentences: ["Company OS.", "AI that works for your company."] },
] as const;

export type V16SceneId = (typeof V16_SCENES)[number]["id"];
