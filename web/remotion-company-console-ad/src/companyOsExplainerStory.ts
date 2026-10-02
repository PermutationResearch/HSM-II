export const COMPANY_OS_EXPLAINER_SCENES = [
  {
    id: "hook",
    label: "THE IDEA",
    title: "A question is only\nthe beginning.",
    narration:
      "A question is easy to ask. Keeping the work behind the answer, that’s the hard part. Company OS gives every task an owner, a history, and a place for its evidence to land.",
  },
  {
    id: "value",
    label: "WHAT IT DOES",
    title: "Work stays with\nthe context.",
    narration:
      "People and agents share the same record. A task has a goal and an owner. Each attempt becomes a run; choices and results become events, artifacts, and receipts. When the chat moves on, the work is still there.",
  },
  {
    id: "map",
    label: "THE CODE MAP",
    title: "From chat to\nworking system.",
    narration:
      "Here’s the route through the code. Company Console sends an authenticated request into AgentChat. The turn service prepares it, Rust checks and admits it, then the worker runtime takes over. PostgreSQL holds the durable record.",
  },
  {
    id: "abstractions",
    label: "CORE OBJECTS",
    title: "Everything has\nits place.",
    narration:
      "Think of it as a chain. A company sets the boundary. A goal says what good looks like. A task is the work; a run is one attempt. Events, artifacts, and receipts keep evidence and authority attached. Memory restores context. Policy gates actions that need a person.",
  },
  {
    id: "query",
    label: "QUERY PATH",
    title: "One question.\nA whole system.",
    narration:
      "Let’s follow a real path: ‘Why is task four eighty-two blocked?’ The stream route binds the caller and company. Planning chooses a worker. The service gathers task context, creates the dispatch, and streams updates back to chat.",
  },
  {
    id: "trace",
    label: "SOURCE TRACE · NOT LIVE TELEMETRY",
    title: "Follow the turn.",
    narration:
      "Now follow that dispatch in the source. First, Company OS checks task scope and authority. Then the worker session starts. Tool calls go through the governed bridge, with events recorded along the way. Cancellation stays available; the result returns to the ledger. This is a source walkthrough, not a fresh run capture.",
  },
  {
    id: "joins",
    label: "POSTGRESQL · JOIN ORDER",
    title: "Let the database\nchoose the plan.",
    narration:
      "One query joins agent runs to tasks, checking both task ID and company ID. PostgreSQL can evaluate that join as tasks first or runs first, depending on row estimates, indexes, and cost. Company OS doesn’t pick the order; PostgreSQL does. These trees are illustrative, not EXPLAIN output.",
  },
  {
    id: "durable",
    label: "AFTER THE TURN",
    title: "A record that\nmoves work forward.",
    narration:
      "The worker may finish. The record doesn’t. You can see what happened, recover the context, and choose the next move without rebuilding the whole conversation.",
  },
  {
    id: "close",
    label: "COMPANY OS",
    title: "Work keeps its\ncontext.",
    narration: "A question can end. The work stays in view.",
  },
] as const;

export type CompanyOSExplainerSceneId = (typeof COMPANY_OS_EXPLAINER_SCENES)[number]["id"];
