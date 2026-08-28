/**
 * agent-orchestrator.ts
 *
 * Commander-led multi-agent orchestration following FM 6-0 Mission Command doctrine.
 *
 *   Commander — issues mission orders, delegates, synthesizes, never implements
 *     ├─ Planner   — expands intent → spec + sprint breakdown (no code, no tests)
 *     ├─ Generator — implements one sprint at a time (tools: Read/Grep/Glob/Edit/Write/Bash)
 *     └─ Evaluator — skeptical QA via Playwright (score + actionable critique, no code)
 *
 * Shoulder-tap pattern:
 *   Sub-agents write SHOULDER_TAP signals to COMMANDER_LOG.md in the workspace.
 *   Commander reads the log and routes (approve / request revision / pivot / escalate).
 *   Real-time: each delegation emits { type: "delegate" } + { type: "shoulder_tap" } NDJSON.
 *
 * Commander tools (OpenRouter function calls):
 *   delegate_planner   — spawn Planner → returns spec + sprint list
 *   delegate_generator — spawn Generator for one sprint → returns implementation report
 *   delegate_evaluator — spawn Evaluator for one sprint → returns score + critique
 *   update_commander_log — persist mission status to COMMANDER_LOG.md
 */

import {
  AGENT_TOOL_DEFINITIONS,
  fetchWorkspaceFile,
  executeAgentTool,
  type AgentToolResult,
} from "./agent-chat-server";
import {
  streamOpenRouterChatTurn,
  type NdjsonLineWriter,
  type AssembledToolCall,
} from "./agent-chat-stream-server";
import { asObject } from "./runtime-contract";

// ── Types ────────────────────────────────────────────────────────────────────

export interface MissionOrder {
  purpose: string;
  keyTasks: string[];
  endState: string;
  constraints?: string[];
}

export interface SprintContract {
  sprintNumber: number;
  title: string;
  deliverables: string[];
  acceptanceCriteria: string[];
}

interface SubAgentResult {
  output: string;
  sprintContracts?: SprintContract[];
  evaluatorScore?: number;
  evaluatorPassed?: boolean;
}

// ── Commander's Log ───────────────────────────────────────────────────────────

const COMMANDER_LOG_PATH = "COMMANDER_LOG.md";

function serializeCommanderLog(
  missionId: string,
  order: MissionOrder,
  sprints: Array<{
    number: number;
    status: string;
    score?: number;
    iterations: number;
  }>,
  phase: string,
  finalSummary?: string,
): string {
  const lines = [
    `# Commander's Log`,
    ``,
    `**Mission ID:** ${missionId}`,
    `**Phase:** ${phase}`,
    `**Started:** ${new Date().toISOString()}`,
    ``,
    `## Mission Order`,
    `**Purpose:** ${order.purpose}`,
    `**End State:** ${order.endState}`,
    `**Key Tasks:**`,
    ...order.keyTasks.map((t) => `- ${t}`),
  ];
  if (order.constraints?.length) {
    lines.push(`**Constraints:**`, ...order.constraints.map((c) => `- ${c}`));
  }
  if (sprints.length) {
    lines.push(``, `## Sprint Status`);
    for (const s of sprints) {
      const score = s.score !== undefined ? ` | score: ${s.score.toFixed(2)}` : "";
      lines.push(`- Sprint ${s.number}: **${s.status}**${score} (iterations: ${s.iterations})`);
    }
  }
  if (finalSummary) {
    lines.push(``, `## Final Summary`, finalSummary);
  }
  return lines.join("\n");
}

// ── Sub-agent system prompts ──────────────────────────────────────────────────

function plannerSystemPrompt(missionOrder: MissionOrder): string {
  return `You are the Planner. Your sole responsibility: expand the mission order into an ambitious spec and a sprint breakdown.

## Mission Order
Purpose: ${missionOrder.purpose}
End State: ${missionOrder.endState}
Key Tasks:
${missionOrder.keyTasks.map((t) => `- ${t}`).join("\n")}
${missionOrder.constraints?.length ? `Constraints:\n${missionOrder.constraints.map((c) => `- ${c}`).join("\n")}` : ""}

## Your Responsibility Set
- Focus exclusively on: product vision, UX, architecture, and AI-feature opportunities.
- Be ambitious — push beyond minimal; identify every high-value feature.
- Never write code. Never run tests. Never evaluate.

## Your Output
1. A concise product spec (purpose, users, key features, technical architecture).
2. A sprint breakdown in this exact JSON block:
\`\`\`json
{
  "sprints": [
    {
      "sprintNumber": 1,
      "title": "short title",
      "deliverables": ["...", "..."],
      "acceptanceCriteria": ["...", "..."]
    }
  ]
}
\`\`\`
3. End your response with exactly this line:
SHOULDER_TAP: Planning complete, {N} sprints defined

Use the workspace tools (Read/Grep/Glob) to explore existing files before planning if relevant.`;
}

function generatorSystemPrompt(
  missionOrder: MissionOrder,
  sprint: SprintContract,
  previousCritique?: string,
): string {
  const critiqueSection = previousCritique
    ? `\n## Previous Evaluator Critique (fix these before re-submitting)\n${previousCritique}\n`
    : "";

  return `You are the Generator. Your sole responsibility: implement Sprint ${sprint.sprintNumber} as specified.

## Mission Intent
${missionOrder.purpose}

## Sprint ${sprint.sprintNumber}: ${sprint.title}

### Deliverables
${sprint.deliverables.map((d) => `- ${d}`).join("\n")}

### Acceptance Criteria
${sprint.acceptanceCriteria.map((c) => `- ${c}`).join("\n")}
${critiqueSection}
## Your Responsibility Set
- Implement all deliverables completely. No stubs, no TODOs.
- Use Read/Grep/Glob/Edit/Write for all file operations. Bash only for build/test commands.
- Read before Edit. Surgical edits — change only what needs changing.
- After every Edit or Write, your next tool call must be Read on the same file to verify.
- Never plan high-level. Never do final QA. Never evaluate your own output.

## Agentic Loop Contract
- One tool per turn. Observe result. Decide next step. Never fabricate tool output.
- The full history (all prior tool results) is in your conversation — you never need to remember.

## Completion Signal
When all deliverables are implemented and verified, end your response with exactly:
SHOULDER_TAP: Sprint ${sprint.sprintNumber} complete — {one-line summary of what was built}`;
}

function evaluatorSystemPrompt(
  missionOrder: MissionOrder,
  sprint: SprintContract,
): string {
  return `You are the Evaluator. Your sole responsibility: skeptical QA of Sprint ${sprint.sprintNumber}.

## Mission Intent
${missionOrder.purpose}

## Sprint ${sprint.sprintNumber}: ${sprint.title}

### Acceptance Criteria (your test targets)
${sprint.acceptanceCriteria.map((c, i) => `${i + 1}. ${c}`).join("\n")}

## Your Responsibility Set
- Test the live app using Playwright. Verify each acceptance criterion.
- Read the implementation files. Look for real issues, not surface-level cosmetics.
- Be skeptical — assume it's broken until proven otherwise.
- Provide actionable critique only: specific, falsifiable, testable issues with file+line references where possible.
- Score 0.0–1.0 (0.8 = pass threshold).
- Never generate code. Never plan high-level. Never fix things yourself.

## Agentic Loop Contract
- One tool per turn. Observe result. Decide next step.
- Use Read/Grep/Glob to inspect implementation. Use Bash for running tests.

## Completion Signal
End your response with exactly:
SHOULDER_TAP: Evaluation complete — score {0.00} — {pass|fail}
Then list your critique as numbered items (or "No issues found." if score ≥ 0.8 and all criteria pass).`;
}

function commanderSystemPrompt(missionOrder: MissionOrder): string {
  return `You are the Commander. You operate at mission level only — you never implement code, write tests, or evaluate output.

## FM 6-0 Mission Command Doctrine
- You own unity of command. All execution flows through your intent.
- You issue mission orders: Purpose + Key Tasks + End State.
- You delegate every execution action to a subordinate via your delegation tools.
- You intervene only on: escalations, pivots, prudent-risk decisions, strategic misalignment.
- You maintain the Commander's Log — single source of truth for mission status.

## Your Three Subordinates
- **Planner**: Expands intent → spec + sprint breakdown. Never codes or tests.
- **Generator**: Implements one sprint at a time. Never plans or evaluates.
- **Evaluator**: Skeptical QA via Playwright. Never generates or plans.

## Mission Order
Purpose: ${missionOrder.purpose}
End State: ${missionOrder.endState}
Key Tasks:
${missionOrder.keyTasks.map((t) => `- ${t}`).join("\n")}

## Standard Mission Flow
1. Call \`delegate_planner\` → receive spec + sprint list
2. For each sprint (in order):
   a. Call \`delegate_generator\` → receive implementation report
   b. Call \`delegate_evaluator\` → receive score + critique
   c. If score ≥ 0.8 and pass: approve, move to next sprint
   d. If score < 0.8 or fail: call \`delegate_generator\` again with critique (max 3 iterations per sprint)
   e. If still failing after 3 iterations: escalate via \`update_commander_log\` and halt
3. Call \`update_commander_log\` at each major milestone
4. When all sprints approved: write final summary and mission complete

## Shoulder-Tap Recognition
Sub-agents signal completion with a SHOULDER_TAP line. You will see it in their output.
Read it, update your mental model, then decide the next delegation.

## Boundaries
- Never write code directly. Never call Read/Edit/Write yourself — that is Generator's role.
- Keep your reasoning concise. Operators read your log.`;
}

// ── Commander delegation tools ────────────────────────────────────────────────

const COMMANDER_TOOL_DEFINITIONS = [
  {
    type: "function",
    function: {
      name: "delegate_planner",
      description:
        "Spawn the Planner sub-agent. It expands the mission order into a spec and a numbered sprint breakdown. Returns the spec text and a JSON sprint list. Call this first.",
      parameters: {
        type: "object",
        properties: {
          additional_context: {
            type: "string",
            description:
              "Any clarification or constraints beyond the mission order that Planner should know.",
          },
        },
        required: [],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "delegate_generator",
      description:
        "Spawn the Generator sub-agent to implement a specific sprint. Returns an implementation report with SHOULDER_TAP completion signal.",
      parameters: {
        type: "object",
        properties: {
          sprint_number: {
            type: "number",
            description: "Which sprint to implement (1-indexed).",
          },
          sprint_title: { type: "string", description: "Sprint title." },
          deliverables: {
            type: "array",
            items: { type: "string" },
            description: "List of deliverables for this sprint.",
          },
          acceptance_criteria: {
            type: "array",
            items: { type: "string" },
            description: "Acceptance criteria Generator must satisfy.",
          },
          evaluator_critique: {
            type: "string",
            description:
              "Paste the Evaluator critique from the previous iteration, if revising. Omit on first attempt.",
          },
        },
        required: ["sprint_number", "sprint_title", "deliverables", "acceptance_criteria"],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "delegate_evaluator",
      description:
        "Spawn the Evaluator sub-agent to QA a specific sprint. Returns score (0.0–1.0), pass/fail, and actionable critique. Pass threshold is 0.8.",
      parameters: {
        type: "object",
        properties: {
          sprint_number: {
            type: "number",
            description: "Which sprint to evaluate.",
          },
          sprint_title: { type: "string", description: "Sprint title." },
          acceptance_criteria: {
            type: "array",
            items: { type: "string" },
            description: "Acceptance criteria to test against.",
          },
        },
        required: ["sprint_number", "sprint_title", "acceptance_criteria"],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "update_commander_log",
      description:
        "Write a milestone entry to COMMANDER_LOG.md in the workspace. Call at: planning complete, each sprint approval, escalations, mission complete.",
      parameters: {
        type: "object",
        properties: {
          phase: {
            type: "string",
            enum: ["planning", "sprint_approved", "sprint_failed", "escalation", "complete"],
            description: "Current mission phase.",
          },
          sprint_number: {
            type: "number",
            description: "Sprint number this entry relates to (omit for planning/complete).",
          },
          entry: {
            type: "string",
            description: "Log entry text — concise, factual, decision-oriented.",
          },
          score: {
            type: "number",
            description: "Evaluator score for this sprint (0.0–1.0).",
          },
        },
        required: ["phase", "entry"],
      },
    },
  },
];

// ── Sub-agent loop ────────────────────────────────────────────────────────────

/** Run a sub-agent (Planner / Generator / Evaluator) to completion. */
async function runSubAgentLoop(params: {
  apiKey: string;
  systemPrompt: string;
  userMessage: string;
  subAgentRole: "planner" | "generator" | "evaluator";
  companyId: string;
  write: NdjsonLineWriter;
  maxIterations?: number;
}): Promise<string> {
  const { apiKey, systemPrompt, userMessage, subAgentRole, companyId, write, maxIterations = 24 } =
    params;

  // Wrap the NDJSON writer to tag events with the sub-agent identity
  const subWrite: NdjsonLineWriter = async (event) => {
    await write({ ...event, sub_agent: subAgentRole });
  };

  const messages: Record<string, unknown>[] = [
    { role: "system", content: systemPrompt },
    { role: "user", content: userMessage },
  ];
  let fullText = "";
  let blockOffset = 0;

  for (let iter = 0; iter < maxIterations; iter++) {
    if (iter > 0) {
      await subWrite({ type: "phase", phase: "agent_iteration", iteration: iter + 1, max: maxIterations });
    }

    const turn = await streamOpenRouterChatTurn({
      apiKey,
      messages,
      maxTokens: 4096,
      temperature: subAgentRole === "planner" ? 0.6 : subAgentRole === "evaluator" ? 0.3 : 0.45,
      tools: AGENT_TOOL_DEFINITIONS,
      write: subWrite,
      blockOffset,
    });

    fullText += turn.text;

    if (turn.toolCalls.length === 0 || turn.finishReason !== "tool_calls") break;

    // Record assistant turn with tool calls
    messages.push({
      role: "assistant",
      content: turn.text || null,
      tool_calls: turn.toolCalls.map((tc) => ({
        id: tc.id,
        type: "function",
        function: { name: tc.name, arguments: JSON.stringify(tc.arguments) },
      })),
    });

    await subWrite({
      type: "phase",
      phase: "tool_execution",
      iteration: iter + 1,
      tools: turn.toolCalls.map((tc) => ({ name: tc.name, id: tc.id })),
    });

    for (const tc of turn.toolCalls) {
      await subWrite({ type: "tool_start", tool_name: tc.name, call_id: tc.id, input: tc.arguments });
    }

    const results: AgentToolResult[] = await Promise.all(
      turn.toolCalls.map((tc) => executeAgentTool(companyId, tc.name, tc.arguments)),
    );

    for (let i = 0; i < turn.toolCalls.length; i++) {
      const tc = turn.toolCalls[i];
      const r = results[i];
      await subWrite({
        type: "tool_result",
        tool_name: tc.name,
        call_id: tc.id,
        output: r.output,
        is_error: r.isError,
      });
      messages.push({
        role: "tool",
        tool_call_id: tc.id,
        content: r.output,
      });
    }

    blockOffset += 1 + turn.toolCalls.length;
  }

  return fullText;
}

// ── Commander orchestration ───────────────────────────────────────────────────

/** Parse the sprint JSON block from Planner output. */
function parsePlannerSprints(plannerOutput: string): SprintContract[] {
  const match = plannerOutput.match(/```json\s*([\s\S]*?)```/);
  if (!match) return [];
  try {
    const parsed = JSON.parse(match[1].trim()) as { sprints?: unknown[] };
    if (!Array.isArray(parsed.sprints)) return [];
    return parsed.sprints
      .map((s) => asObject(s))
      .filter((s): s is Record<string, unknown> => s !== null)
      .map((s, i) => ({
        sprintNumber: typeof s.sprintNumber === "number" ? s.sprintNumber : i + 1,
        title: typeof s.title === "string" ? s.title : `Sprint ${i + 1}`,
        deliverables: Array.isArray(s.deliverables)
          ? (s.deliverables as string[]).filter((d) => typeof d === "string")
          : [],
        acceptanceCriteria: Array.isArray(s.acceptanceCriteria)
          ? (s.acceptanceCriteria as string[]).filter((c) => typeof c === "string")
          : [],
      }));
  } catch {
    return [];
  }
}

/** Parse Evaluator score from SHOULDER_TAP line. */
function parseEvaluatorResult(evalOutput: string): { score: number; passed: boolean; critique: string } {
  // Match: SHOULDER_TAP: Evaluation complete — score 0.87 — pass
  const tap = evalOutput.match(/SHOULDER_TAP:\s*Evaluation complete\s*[—–-]\s*score\s*([\d.]+)\s*[—–-]\s*(pass|fail)/i);
  const score = tap ? parseFloat(tap[1]) : 0;
  const passed = tap ? tap[2].toLowerCase() === "pass" : false;
  // Critique: everything after the SHOULDER_TAP line
  const tapIdx = evalOutput.lastIndexOf("SHOULDER_TAP:");
  const critique = tapIdx >= 0 ? evalOutput.slice(tapIdx + "SHOULDER_TAP:".length).replace(/.*\n/, "").trim() : evalOutput;
  return { score: isNaN(score) ? 0 : score, passed, critique };
}

/**
 * Run the full Commander-led orchestration pipeline.
 *
 * Commander delegates to Planner → Generator → Evaluator in a loop.
 * Shoulder-tap signals route back through Commander for approve/revise/escalate.
 */
export async function runCommanderOrchestration(params: {
  apiKey: string;
  missionOrder: MissionOrder;
  companyId: string;
  write: NdjsonLineWriter;
  maxSprintIterations?: number;
}): Promise<string> {
  const { apiKey, missionOrder, companyId, write, maxSprintIterations = 3 } = params;
  const missionId = `mission_${Date.now()}`;

  const sprintLog: Array<{
    number: number;
    status: string;
    score?: number;
    iterations: number;
  }> = [];

  // Write initial Commander's Log entry
  async function persistLog(phase: string, entry: string, sprintNum?: number, score?: number) {
    const existing = (await fetchWorkspaceFile(companyId, COMMANDER_LOG_PATH)) ?? "";
    const timestamp = new Date().toISOString();
    const scoreStr = score !== undefined ? ` | score: ${score.toFixed(2)}` : "";
    const sprintStr = sprintNum !== undefined ? ` Sprint ${sprintNum}` : "";
    const appendLine = `\n- [${timestamp}]${sprintStr} ${phase}${scoreStr}: ${entry}`;
    const updated = existing
      ? existing + appendLine
      : serializeCommanderLog(missionId, missionOrder, sprintLog, phase) + appendLine;
    // Write via workspace API
    await fetch(
      `${process.env.HSM_UPSTREAM_URL ?? "http://127.0.0.1:3847"}/api/company/companies/${companyId}/workspace/file`,
      {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: COMMANDER_LOG_PATH, content: updated }),
      },
    ).catch(() => {});
  }

  // Commander's own loop uses the delegation tools
  const commanderMessages: Record<string, unknown>[] = [
    { role: "system", content: commanderSystemPrompt(missionOrder) },
    {
      role: "user",
      content: `Execute the mission. Start by delegating to Planner, then orchestrate Generator/Evaluator sprints to completion.`,
    },
  ];

  let plannerSprints: SprintContract[] = [];
  let lastFinalText = "";

  const PASS_THRESHOLD = 0.8;
  const MAX_COMMANDER_TURNS = 60; // safety ceiling

  for (let turn = 0; turn < MAX_COMMANDER_TURNS; turn++) {
    const cmdTurn = await streamOpenRouterChatTurn({
      apiKey,
      messages: commanderMessages,
      maxTokens: 1024,
      temperature: 0.3,
      tools: COMMANDER_TOOL_DEFINITIONS,
      write,
    });

    lastFinalText = cmdTurn.text || lastFinalText;

    if (cmdTurn.toolCalls.length === 0 || cmdTurn.finishReason !== "tool_calls") break;

    // Attach Commander assistant turn
    commanderMessages.push({
      role: "assistant",
      content: cmdTurn.text || null,
      tool_calls: cmdTurn.toolCalls.map((tc) => ({
        id: tc.id,
        type: "function",
        function: { name: tc.name, arguments: JSON.stringify(tc.arguments) },
      })),
    });

    // Execute each delegation (Commander only calls one tool per turn via parallel_tool_calls: false)
    const toolResults: string[] = [];
    for (const tc of cmdTurn.toolCalls) {
      const args = tc.arguments as Record<string, unknown>;
      let result = "";

      if (tc.name === "delegate_planner") {
        await write({ type: "delegate", to: "planner", mission_id: missionId });
        const ctx =
          typeof args.additional_context === "string"
            ? `\nAdditional context: ${args.additional_context}`
            : "";
        const plannerOutput = await runSubAgentLoop({
          apiKey,
          systemPrompt: plannerSystemPrompt(missionOrder),
          userMessage: `Create the spec and sprint breakdown for this mission.${ctx}`,
          subAgentRole: "planner",
          companyId,
          write,
        });
        plannerSprints = parsePlannerSprints(plannerOutput);
        await persistLog("planning_complete", `Planner produced ${plannerSprints.length} sprints`);
        await write({
          type: "shoulder_tap",
          from: "planner",
          mission_id: missionId,
          sprints_defined: plannerSprints.length,
        });
        result = plannerOutput;

      } else if (tc.name === "delegate_generator") {
        const sprintNum = typeof args.sprint_number === "number" ? args.sprint_number : 1;
        const sprint: SprintContract = {
          sprintNumber: sprintNum,
          title: typeof args.sprint_title === "string" ? args.sprint_title : `Sprint ${sprintNum}`,
          deliverables: Array.isArray(args.deliverables)
            ? (args.deliverables as string[])
            : [],
          acceptanceCriteria: Array.isArray(args.acceptance_criteria)
            ? (args.acceptance_criteria as string[])
            : [],
        };
        const critique =
          typeof args.evaluator_critique === "string" ? args.evaluator_critique : undefined;

        // Find or create sprint log entry
        let logEntry = sprintLog.find((s) => s.number === sprintNum);
        if (!logEntry) {
          logEntry = { number: sprintNum, status: "generating", iterations: 0 };
          sprintLog.push(logEntry);
        }
        logEntry.status = "generating";
        logEntry.iterations += 1;

        await write({
          type: "delegate",
          to: "generator",
          sprint_number: sprintNum,
          iteration: logEntry.iterations,
          mission_id: missionId,
        });

        const genOutput = await runSubAgentLoop({
          apiKey,
          systemPrompt: generatorSystemPrompt(missionOrder, sprint, critique),
          userMessage: `Implement Sprint ${sprintNum}: ${sprint.title}. All deliverables must be complete before signaling.`,
          subAgentRole: "generator",
          companyId,
          write,
        });
        await persistLog("generator_complete", `Sprint ${sprintNum} generated (iteration ${logEntry.iterations})`, sprintNum);
        await write({
          type: "shoulder_tap",
          from: "generator",
          sprint_number: sprintNum,
          iteration: logEntry.iterations,
          mission_id: missionId,
        });
        result = genOutput;

      } else if (tc.name === "delegate_evaluator") {
        const sprintNum = typeof args.sprint_number === "number" ? args.sprint_number : 1;
        const sprint: SprintContract = {
          sprintNumber: sprintNum,
          title: typeof args.sprint_title === "string" ? args.sprint_title : `Sprint ${sprintNum}`,
          deliverables: [],
          acceptanceCriteria: Array.isArray(args.acceptance_criteria)
            ? (args.acceptance_criteria as string[])
            : [],
        };

        const logEntry = sprintLog.find((s) => s.number === sprintNum);
        if (logEntry) logEntry.status = "evaluating";

        await write({
          type: "delegate",
          to: "evaluator",
          sprint_number: sprintNum,
          mission_id: missionId,
        });

        const evalOutput = await runSubAgentLoop({
          apiKey,
          systemPrompt: evaluatorSystemPrompt(missionOrder, sprint),
          userMessage: `Evaluate Sprint ${sprintNum}: ${sprint.title}. Test every acceptance criterion.`,
          subAgentRole: "evaluator",
          companyId,
          write,
        });

        const { score, passed, critique } = parseEvaluatorResult(evalOutput);
        if (logEntry) {
          logEntry.score = score;
          logEntry.status = passed ? "approved" : "failed";
        }
        await persistLog(
          passed ? "sprint_approved" : "sprint_failed",
          `Sprint ${sprintNum} score: ${score.toFixed(2)} — ${passed ? "APPROVED" : "FAILED"}`,
          sprintNum,
          score,
        );
        await write({
          type: "shoulder_tap",
          from: "evaluator",
          sprint_number: sprintNum,
          score,
          passed,
          mission_id: missionId,
        });
        result = evalOutput;

      } else if (tc.name === "update_commander_log") {
        const phase = typeof args.phase === "string" ? args.phase : "unknown";
        const entry = typeof args.entry === "string" ? args.entry : "";
        const sprintNum = typeof args.sprint_number === "number" ? args.sprint_number : undefined;
        const score = typeof args.score === "number" ? args.score : undefined;
        await persistLog(phase, entry, sprintNum, score);
        result = `Commander's Log updated: ${phase}`;
      }

      toolResults.push(result);
    }

    // Feed all tool results back to Commander
    for (let i = 0; i < cmdTurn.toolCalls.length; i++) {
      commanderMessages.push({
        role: "tool",
        tool_call_id: cmdTurn.toolCalls[i].id,
        content: toolResults[i],
      });
    }

    // Check if all sprints are approved — Commander will naturally stop, but guard here too
    if (plannerSprints.length > 0 && sprintLog.length === plannerSprints.length) {
      const allApproved = sprintLog.every((s) => s.status === "approved");
      if (allApproved) {
        await persistLog("complete", "All sprints approved. Mission complete.");
        await write({ type: "phase", phase: "commander_mission_complete", mission_id: missionId });
        break;
      }
    }
  }

  return lastFinalText;
}

/**
 * Parse a natural-language request into a MissionOrder.
 * Used when the operator types a high-level request rather than a structured order.
 */
export function deriveMissionOrder(request: string): MissionOrder {
  return {
    purpose: request.slice(0, 300),
    keyTasks: ["Complete the requested implementation to a deployable, tested state"],
    endState: "All sprints pass Evaluator QA at score ≥ 0.8. App is functional end-to-end.",
    constraints: [
      "No stubs or placeholders — production-ready code only",
      "Each sprint must pass Evaluator before proceeding to the next",
    ],
  };
}
