/**
 * V8 script. The spine is a single sentence handed across textured horizon
 * cuts (opening and closing montages); between them, the problem, the turn,
 * the reveal, the company as a diorama, and four product close-ups.
 */
export const V8_SCENES = [
  { id: "intro", sentences: ["AI was supposed to do the work."] },
  { id: "middleman", sentences: ["Instead, we became the middleman.", "Copying from one tool, and pasting into the next."] },
  { id: "more", sentences: ["And the more tools we add, the more we have to do."] },
  { id: "turn", sentences: ["What if the work had a home?"] },
  { id: "reveal", sentences: ["Company OS."] },
  { id: "diorama", sentences: ["One place where people and AI agents share a record of your company's work."] },
  {
    id: "features",
    sentences: [
      "Every request becomes a task with an owner.",
      "Agents do the legwork.",
      "Anything that matters waits for a person.",
      "And every step is recorded.",
    ],
  },
  { id: "close", sentences: ["So the work keeps moving."] },
  { id: "end", sentences: ["Company OS."] },
] as const;

export type V8SceneId = (typeof V8_SCENES)[number]["id"];
