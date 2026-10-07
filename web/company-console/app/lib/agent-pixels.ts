import type { HsmCompanyAgentRow, HsmTaskRow } from "@/app/lib/hsm-api-types";
import { ownerDisplayName, type RosterAgentRef } from "@/app/lib/task-owner";

export type AgentPixelLaneId = "ready" | "running" | "waiting_approval" | "blocked" | "learning";

export type AgentPixelLane = {
  id: AgentPixelLaneId;
  label: string;
  plain: string;
  x: number;
  y: number;
  w: number;
  h: number;
};

export type AgentPixelAgent = {
  id: string;
  name: string;
  role: string;
  lane: AgentPixelLaneId;
  initials: string;
  sprite: number;
  x: number;
  y: number;
  status: string;
  security: "clear" | "review" | "halt";
  reputation: "trusted" | "review" | "approval" | "unknown";
  activeTaskCount: number;
  taskLedgerRefs: string[];
};

export type AgentPixelTask = {
  id: string;
  title: string;
  lane: AgentPixelLaneId;
  owner: string;
  priority: number;
  proof: "missing" | "partial" | "attached";
  beadsRef: string;
};

export type AgentPixelReceipt = {
  id:
    | "agent_roster"
    | "task_ledger"
    | "policy_security"
    | "reputation"
    | "proof"
    | "learning";
  label: string;
  status: "live" | "derived" | "empty";
  detail: string;
};

export type AgentPixelScene = {
  lanes: AgentPixelLane[];
  agents: AgentPixelAgent[];
  tasks: AgentPixelTask[];
  receipts: AgentPixelReceipt[];
  summary: {
    agents: number;
    tasks: number;
    waitingApproval: number;
    blocked: number;
    running: number;
  };
};

export const AGENT_PIXEL_LANES: AgentPixelLane[] = [
  {
    id: "ready",
    label: "Ready lounge",
    plain: "Agents with no blocked or approval work.",
    x: 1,
    y: 1,
    w: 5,
    h: 4,
  },
  {
    id: "running",
    label: "Execution desks",
    plain: "Checked-out or actively running work.",
    x: 7,
    y: 1,
    w: 6,
    h: 4,
  },
  {
    id: "waiting_approval",
    label: "Approval table",
    plain: "Human approval lane for risky or policy-gated work.",
    x: 14,
    y: 1,
    w: 6,
    h: 4,
  },
  {
    id: "blocked",
    label: "Blocked bay",
    plain: "Failed, blocked, rejected, or rollback work.",
    x: 1,
    y: 6,
    w: 9,
    h: 4,
  },
  {
    id: "learning",
    label: "Learning archive",
    plain: "Done work that should feed memory, context, and policy.",
    x: 11,
    y: 6,
    w: 9,
    h: 4,
  },
];

const LANE_WEIGHT = {
  blocked: 5,
  waiting_approval: 4,
  running: 3,
  learning: 2,
  ready: 1,
} satisfies Record<AgentPixelLaneId, number>;

function stableHash(value: string): number {
  let hash = 0;
  for (let i = 0; i < value.length; i += 1) {
    hash = (hash * 31 + value.charCodeAt(i)) | 0;
  }
  return Math.abs(hash);
}

function initials(value: string): string {
  const text = value.trim() || "Agent";
  return text
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

function taskId(task: HsmTaskRow, index: number): string {
  return task.display_number ? `#${task.display_number}` : task.id || `task-${index + 1}`;
}

function taskLane(task: HsmTaskRow): AgentPixelLaneId {
  const state = `${task.state ?? ""} ${task.run?.status ?? ""} ${task.decision_mode ?? ""}`.toLowerCase();
  if (task.requires_human || /approval|human|admin_required|review/.test(state)) return "waiting_approval";
  if (/block|fail|error|reject|rollback|timeout|dead/.test(state)) return "blocked";
  if (task.checked_out_by || /running|started|active|in_progress|execut/.test(state)) return "running";
  if (/done|closed|complete|resolved|learn/.test(state)) return "learning";
  return "ready";
}

/** Owner as the roster name (owner_persona may be a roster agent ID), else the stored text. */
function taskOwner(task: HsmTaskRow, agents: readonly RosterAgentRef[]): string {
  return ownerDisplayName(task.owner_persona || task.checked_out_by, agents) ?? "unassigned";
}

function taskProof(task: HsmTaskRow): AgentPixelTask["proof"] {
  if ((task.run?.tool_calls ?? 0) > 0 && task.run?.log_tail) return "attached";
  if (task.run || task.workspace_attachment_paths || task.capability_refs) return "partial";
  return "missing";
}

function securityForLane(lane: AgentPixelLaneId): AgentPixelAgent["security"] {
  if (lane === "blocked") return "halt";
  if (lane === "waiting_approval") return "review";
  return "clear";
}

function reputationForLane(lane: AgentPixelLaneId): AgentPixelAgent["reputation"] {
  if (lane === "waiting_approval") return "approval";
  if (lane === "blocked") return "review";
  if (lane === "running" || lane === "learning") return "trusted";
  return "unknown";
}

function chooseAgentLane(tasks: AgentPixelTask[], status: string): AgentPixelLaneId {
  const fromTasks = tasks.reduce<AgentPixelLaneId | null>((best, task) => {
    if (!best || LANE_WEIGHT[task.lane] > LANE_WEIGHT[best]) return task.lane;
    return best;
  }, null);
  if (fromTasks) return fromTasks;
  if (/paused|review|approval/i.test(status)) return "waiting_approval";
  if (/error|failed|blocked/i.test(status)) return "blocked";
  if (/active|running|busy/i.test(status)) return "running";
  return "ready";
}

function laneSlot(lane: AgentPixelLane, index: number) {
  const innerW = Math.max(1, lane.w - 1);
  return {
    x: lane.x + 0.65 + (index % innerW),
    y: lane.y + 0.65 + Math.floor(index / innerW),
  };
}

export function buildAgentPixelScene(params: {
  agents: HsmCompanyAgentRow[];
  tasks: HsmTaskRow[];
}): AgentPixelScene {
  const tasks = params.tasks.map<AgentPixelTask>((task, index) => {
    const lane = taskLane(task);
    const id = taskId(task, index);
    return {
      id,
      title: task.title || "Untitled task",
      lane,
      owner: taskOwner(task, params.agents),
      priority: task.priority ?? 0,
      proof: taskProof(task),
      beadsRef: `beads:${id}`,
    };
  });

  const taskByOwner = new Map<string, AgentPixelTask[]>();
  for (const task of tasks) {
    const key = task.owner.toLowerCase();
    taskByOwner.set(key, [...(taskByOwner.get(key) ?? []), task]);
  }

  const laneCounts = new Map<AgentPixelLaneId, number>();
  const fallbackAgents: HsmCompanyAgentRow[] =
    params.agents.length > 0
      ? params.agents
      : [
          {
            id: "operator",
            company_id: "demo",
            name: "Operator",
            role: "human supervisor",
            status: "ready",
          },
        ];

  const agents = fallbackAgents.map<AgentPixelAgent>((agent) => {
    const owned = taskByOwner.get(agent.name.toLowerCase()) ?? taskByOwner.get(agent.role.toLowerCase()) ?? [];
    const lane = chooseAgentLane(owned, agent.status ?? "");
    const laneDef = AGENT_PIXEL_LANES.find((item) => item.id === lane) ?? AGENT_PIXEL_LANES[0];
    const slot = laneCounts.get(lane) ?? 0;
    laneCounts.set(lane, slot + 1);
    const pos = laneSlot(laneDef, slot);
    return {
      id: agent.id,
      name: agent.name,
      role: agent.role || agent.title || "agent",
      lane,
      initials: initials(agent.name),
      sprite: stableHash(agent.id || agent.name) % 8,
      x: pos.x,
      y: pos.y,
      status: agent.status || "unknown",
      security: securityForLane(lane),
      reputation: reputationForLane(lane),
      activeTaskCount: owned.length,
      taskLedgerRefs: owned.map((task) => task.beadsRef),
    };
  });

  const summary = {
    agents: agents.length,
    tasks: tasks.length,
    waitingApproval: tasks.filter((task) => task.lane === "waiting_approval").length,
    blocked: tasks.filter((task) => task.lane === "blocked").length,
    running: tasks.filter((task) => task.lane === "running").length,
  };

  const receipts: AgentPixelReceipt[] = [
    {
      id: "agent_roster",
      label: "Agent roster",
      status: params.agents.length > 0 ? "live" : "empty",
      detail: "Company OS agents are placed into a pixel office view with stable characters.",
    },
    {
      id: "task_ledger",
      label: "Beads task ledger",
      status: tasks.length > 0 ? "live" : "empty",
      detail: "Tasks become visible lane badges with beads references, owner, priority, and state.",
    },
    {
      id: "policy_security",
      label: "Policy + security",
      status: summary.waitingApproval + summary.blocked > 0 ? "live" : "derived",
      detail: "Approval and blocked lanes make Company OS security gates obvious to operators.",
    },
    {
      id: "reputation",
      label: "Reputation decision",
      status: agents.some((agent) => agent.reputation !== "unknown") ? "derived" : "empty",
      detail: "Agent badges reserve a reputation route so Sentinel/reputation-api signals can drive routing.",
    },
    {
      id: "proof",
      label: "Proof receipts",
      status: tasks.some((task) => task.proof !== "missing") ? "live" : "derived",
      detail: "Tool calls, workspace attachments, and run tails show whether evidence exists.",
    },
    {
      id: "learning",
      label: "Review loop",
      status: tasks.some((task) => task.lane === "learning") ? "live" : "derived",
      detail: "Tracks where completed work is grouped for review as candidate memory, policy, and context improvements.",
    },
  ];

  return {
    lanes: AGENT_PIXEL_LANES,
    agents,
    tasks,
    receipts,
    summary,
  };
}
