export type BrowserLabEventKind =
  | "intent_captured"
  | "policy_checked"
  | "workspace_created"
  | "checkpoint_created"
  | "tool_started"
  | "tool_finished"
  | "evidence_attached"
  | "bead_created"
  | "learning_saved"
  | "run_completed";

export type BrowserLabFile = {
  path: string;
  content: string;
};

export type BrowserLabCheckpoint = {
  id: string;
  label: string;
  createdAt: string;
  files: BrowserLabFile[];
};

export type BrowserLabEvent = {
  seq: number;
  kind: BrowserLabEventKind;
  label: string;
  detail: string;
  receipt: string;
  at: string;
};

export type BrowserLabReceipt = {
  id:
    | "browser_workspace"
    | "resumable_stream"
    | "checkpoint"
    | "policy_boundary"
    | "reputation_boundary"
    | "beads_task"
    | "evidence"
    | "learning";
  label: string;
  status: "captured" | "lab_only" | "missing";
  detail: string;
};

export type BrowserLabRun = {
  id: string;
  prompt: string;
  status: "idle" | "running" | "complete";
  createdAt: string;
  files: BrowserLabFile[];
  checkpoints: BrowserLabCheckpoint[];
  events: BrowserLabEvent[];
  receipts: BrowserLabReceipt[];
};

export type BrowserAgentCapability = {
  id: "chrome_devtools" | "modern_web_guidance" | "verified_web_loop";
  layer: "Runtime" | "Guidance" | "Evidence";
  label: string;
  status: "catalogued" | "available" | "required";
  detail: string;
};

export const BROWSER_AGENT_CAPABILITIES: BrowserAgentCapability[] = [
  {
    id: "chrome_devtools",
    layer: "Runtime",
    label: "Chrome DevTools for agents",
    status: "catalogued",
    detail:
      "Official MCP runtime for isolated Chrome inspection, interaction, emulation, console/network debugging, Lighthouse, and performance traces. Tools still require company promotion.",
  },
  {
    id: "modern_web_guidance",
    layer: "Guidance",
    label: "Modern Web Guidance",
    status: "available",
    detail:
      "Baseline-aware Chrome guidance is available through the Company OS skill catalog before implementation and during review.",
  },
  {
    id: "verified_web_loop",
    layer: "Evidence",
    label: "Guidance → browser → receipt",
    status: "required",
    detail:
      "A recommendation becomes trusted only after semantic browser state and rendered evidence are attached to the run story.",
  },
];

export const BROWSER_AGENT_LAB_STORAGE_KEY = "company-os-browser-agent-lab-runs";

function iso(now: Date): string {
  return now.toISOString();
}

function runId(now: Date): string {
  return `browser-lab-${now.getTime().toString(36)}`;
}

function event(
  seq: number,
  kind: BrowserLabEventKind,
  label: string,
  detail: string,
  receipt: string,
  at: string,
): BrowserLabEvent {
  return { seq, kind, label, detail, receipt, at };
}

export function buildBrowserLabReceipts(run: Pick<BrowserLabRun, "events" | "checkpoints">): BrowserLabReceipt[] {
  const has = (kind: BrowserLabEventKind) => run.events.some((item) => item.kind === kind);
  return [
    {
      id: "browser_workspace",
      label: "Browser workspace",
      status: has("workspace_created") ? "captured" : "missing",
      detail: "Files are created inside the browser lab surface before any server-side mutation exists.",
    },
    {
      id: "resumable_stream",
      label: "Resumable event log",
      status: run.events.length > 0 ? "captured" : "missing",
      detail: "Events are ordered by sequence and stored locally so reloads can resume the visible run.",
    },
    {
      id: "checkpoint",
      label: "Checkpoint",
      status: run.checkpoints.length > 0 ? "captured" : "missing",
      detail: "The lab records a restore point before file mutations, mirroring the sandbox checkpoint pattern.",
    },
    {
      id: "policy_boundary",
      label: "Policy boundary",
      status: has("policy_checked") ? "lab_only" : "missing",
      detail: "This lane is read/write only inside the browser lab. Company writes still require Company OS gates.",
    },
    {
      id: "reputation_boundary",
      label: "Reputation boundary",
      status: has("policy_checked") ? "lab_only" : "missing",
      detail: "Browser-local actions do not raise trust. Promotion to Company OS must pass reputation checks.",
    },
    {
      id: "beads_task",
      label: "Beads task",
      status: has("bead_created") ? "captured" : "missing",
      detail: "The lab creates a local task receipt that can become a real Beads task in the next server slice.",
    },
    {
      id: "evidence",
      label: "Evidence",
      status: has("evidence_attached") ? "captured" : "missing",
      detail: "The generated artifact and event log are visible before the operator trusts the result.",
    },
    {
      id: "learning",
      label: "Learning",
      status: has("learning_saved") ? "captured" : "missing",
      detail: "The run records what should be saved later to memory, policy, or context after approval.",
    },
  ];
}

export function createBrowserAgentLabRun(prompt: string, date = new Date()): BrowserLabRun {
  const cleanPrompt = prompt.trim() || "Draft a customer follow-up plan from a safe browser workspace.";
  const at = iso(date);
  const files: BrowserLabFile[] = [
    {
      path: "/work/README.md",
      content: `# Browser Agent Lab\n\nIntent:\n${cleanPrompt}\n\nBoundary: browser-local only. Promote through Company OS before touching real company data.\n`,
    },
    {
      path: "/work/src/agent-output.md",
      content: `## Agent output\n\n- Captured operator intent.\n- Created a local task receipt.\n- Attached evidence from the browser workspace.\n- Paused before any Company OS mutation.\n`,
    },
  ];
  const checkpoint: BrowserLabCheckpoint = {
    id: `checkpoint-${date.getTime().toString(36)}`,
    label: "Before browser lab write",
    createdAt: at,
    files: [
      {
        path: "/work/README.md",
        content: "# Browser Agent Lab\n\nWorkspace opened. No task-specific files written yet.\n",
      },
    ],
  };
  const events: BrowserLabEvent[] = [
    event(0, "intent_captured", "Intent captured", cleanPrompt, "context_used", at),
    event(1, "policy_checked", "Policy checked", "Allowed only inside browser-local lab storage.", "policy_decision", at),
    event(2, "workspace_created", "Workspace created", "Mounted an isolated /work tree with memory or OPFS-style semantics.", "browser_workspace", at),
    event(3, "checkpoint_created", "Checkpoint created", checkpoint.label, "checkpoint", at),
    event(4, "tool_started", "Tool started", "workspace_write_file /work/src/agent-output.md", "tools_called", at),
    event(5, "tool_finished", "Tool finished", "Wrote agent-output.md and README.md in the lab workspace.", "tools_called", at),
    event(6, "evidence_attached", "Evidence attached", "Artifact, file list, and event sequence are visible in the UI.", "evidence_produced", at),
    event(7, "bead_created", "Local bead created", "Created a browser-only task receipt for later Company OS promotion.", "beads_tasks_created", at),
    event(8, "learning_saved", "Learning staged", "Save the safe-lab pattern after operator approval.", "learning_saved", at),
    event(9, "run_completed", "Run completed", "Browser Agent Lab finished without touching server-side company state.", "final_summary", at),
  ];
  const partialRun = {
    id: runId(date),
    prompt: cleanPrompt,
    status: "complete" as const,
    createdAt: at,
    files,
    checkpoints: [checkpoint],
    events,
  };
  return {
    ...partialRun,
    receipts: buildBrowserLabReceipts(partialRun),
  };
}

export function restoreBrowserLabCheckpoint(run: BrowserLabRun, checkpointId: string): BrowserLabRun {
  const checkpoint = run.checkpoints.find((item) => item.id === checkpointId);
  if (!checkpoint) return run;
  const at = iso(new Date());
  const nextEvents = [
    ...run.events,
    event(
      run.events.length,
      "tool_finished",
      "Checkpoint restored",
      `Restored ${checkpoint.label} in browser-local workspace.`,
      "checkpoint",
      at,
    ),
  ];
  const partialRun = {
    ...run,
    files: checkpoint.files.map((file) => ({ ...file })),
    events: nextEvents,
  };
  return {
    ...partialRun,
    receipts: buildBrowserLabReceipts(partialRun),
  };
}
