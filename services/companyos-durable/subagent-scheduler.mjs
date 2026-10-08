import { randomUUID } from "node:crypto";
import { Type } from "@earendil-works/pi-ai";
import { defineDoc, defineExtension, defineTool } from "@earendil-works/pi-durable";

export const SubagentSchedulesDoc = defineDoc({
  kind: "companyos.subagent-schedules", version: 1, scope: "conversation", history: "latest", fork: "initial",
  initial: () => ({ jobs: {}, requests: {} }),
});
const duration = value => {
  const match = typeof value === "string" && /^\+?(\d+(?:\.\d+)?)(ms|s|m|h|d)$/.exec(value);
  const milliseconds = match && Number(match[1]) * ({ ms: 1, s: 1000, m: 60000, h: 3600000, d: 86400000 })[match[2]];
  if (!Number.isSafeInteger(milliseconds) || milliseconds < 1000) throw new Error("Duration must be at least one second, with ms, s, m, h or d units");
  return milliseconds;
};

function cronField(text, min, max) {
  const values = new Set();
  for (const part of text.split(",")) {
    const match = /^(\*|\d+(?:-\d+)?)(?:\/(\d+))?$/.exec(part);
    if (!match) throw new Error(`Invalid cron field: ${text}`);
    const step = match[2] === undefined ? 1 : Number(match[2]);
    if (!Number.isSafeInteger(step) || step < 1 || step > max - min + 1) throw new Error(`Invalid cron step: ${text}`);
    const range = match[1] === "*" ? [min, max] : match[1].split("-").map(Number);
    const [start, finish = match[2] ? max : start] = range;
    if (start < min || finish > max || start > finish) throw new Error(`Cron field out of range: ${text}`);
    for (let value = start; value <= finish; value += step) values.add(value);
  }
  return { values, wildcard: text === "*" };
}
export function parseCron(expression) {
  const fields = typeof expression === "string" ? expression.trim().split(/\s+/) : [];
  if (fields.length !== 6) throw new Error("Cron requires six fields: second minute hour day month weekday (UTC)");
  return fields.map((field, index) => cronField(field, [0, 0, 0, 1, 1, 0][index], [59, 59, 23, 31, 12, 7][index]));
}
export function nextCron(expression, after) {
  const [second, minute, hour, day, month, weekday] = parseCron(expression);
  const date = new Date(Math.floor(after / 1000) * 1000 + 1000);
  const limit = after + 5 * 366 * 86400000;
  while (date.getTime() <= limit) {
    const dom = day.values.has(date.getUTCDate());
    const dow = weekday.values.has(date.getUTCDay()) || (date.getUTCDay() === 0 && weekday.values.has(7));
    const dayMatches = day.wildcard ? dow : weekday.wildcard ? dom : dom || dow;
    if (!month.values.has(date.getUTCMonth() + 1) || !dayMatches) { date.setUTCDate(date.getUTCDate() + 1); date.setUTCHours(0, 0, 0, 0); continue; }
    if (!hour.values.has(date.getUTCHours())) { date.setUTCHours(date.getUTCHours() + 1, 0, 0, 0); continue; }
    if (!minute.values.has(date.getUTCMinutes())) { date.setUTCMinutes(date.getUTCMinutes() + 1, 0, 0); continue; }
    if (!second.values.has(date.getUTCSeconds())) { date.setUTCSeconds(date.getUTCSeconds() + 1, 0); continue; }
    return date.getTime();
  }
  throw new Error("Cron has no occurrence within five years");
}
export function parseSchedule(value, now) {
  if (typeof value === "string") value = value.startsWith("+") ? { at: value } : /^\d+(?:\.\d+)?(?:ms|s|m|h|d)$/.test(value) ? { every: value } : value.trim().split(/\s+/).length === 6 ? { cron: value } : { at: value };
  if (!value || typeof value !== "object" || Array.isArray(value) || Object.keys(value).length !== 1) throw new Error("Schedule requires exactly one of at, every or cron");
  if (Object.hasOwn(value, "every")) { const intervalMs = duration(value.every); return { kind: "interval", intervalMs, nextAt: now + intervalMs }; }
  if (Object.hasOwn(value, "cron")) return { kind: "cron", cron: value.cron, nextAt: nextCron(value.cron, now) };
  if (!Object.hasOwn(value, "at") || typeof value.at !== "string") throw new Error("Schedule requires at, every or cron");
  const at = value.at;
  const calendar = /^(\d{4})-(\d\d)-(\d\d)T/.exec(at);
  if (calendar) {
    const [, year, month, day] = calendar.map(Number);
    const check = new Date(Date.UTC(year, month - 1, day));
    if (check.getUTCFullYear() !== year || check.getUTCMonth() !== month - 1 || check.getUTCDate() !== day) throw new Error("Invalid ISO calendar date");
  }
  // Require an explicit timezone: local timestamps are not durable across hosts.
  const nextAt = at.startsWith("+") ? now + duration(at) : /^\d{4}-\d\d-\d\dT\d\d:\d\d(?::\d\d(?:\.\d+)?)?(?:Z|[+-]\d\d:\d\d)$/.test(at) ? Date.parse(at) : NaN;
  if (!Number.isFinite(nextAt) || nextAt <= now) throw new Error("One-shot schedule must be a future ISO timestamp with timezone or +duration");
  return { kind: "once", nextAt };
}

/** Session-scoped clock driver. Durable pending admissions replay the same Agent request. */
export function createScheduler({ harness, subagents, parentId, clock = Date.now, pollMs = 1000, onError = () => {} } = {}) {
  if (!harness || !subagents || !parentId) throw new Error("Scheduler requires harness, subagents and parentId");
  if (!Number.isInteger(pollMs) || pollMs < 10) throw new Error("pollMs must be at least ten milliseconds");
  let timer, closed = false, active;
  const now = () => { const value = clock(); if (!Number.isFinite(value)) throw new Error("Invalid scheduler clock"); return value; };
  async function owner(id, ctx) {
    if (id !== parentId) throw new Error("Schedules belong to the session root conversation");
    return harness.conversation(parentId, ctx);
  }
  async function list(id, ctx) { await owner(id, ctx); return Object.values((await harness.snapshot(SubagentSchedulesDoc, parentId, ctx))?.jobs ?? {}); }
  async function create(id, args, ctx) {
    if (closed) throw new Error("Scheduler is closed");
    const parent = await owner(id, ctx);
    const { schedule, requestId, ...agent } = args;
    if (typeof agent.prompt !== "string" || !agent.prompt.trim()) throw new Error("Scheduled agent requires a nonempty prompt");
    if (agent.run_in_background === false) throw new Error("Scheduled agents run in the background");
    if (agent.resume) throw new Error("Scheduled agents cannot resume an existing child");
    const allowed = new Set(["prompt", "name", "description", "model", "tools", "run_in_background", "notify", "subagent_type", "isolation"]);
    for (const key of Object.keys(agent)) if (!allowed.has(key)) throw new Error(`Unsupported scheduled Agent option: ${key}`);
    for (const key of ["name", "description", "subagent_type"]) if (agent[key] !== undefined && (typeof agent[key] !== "string" || !agent[key].trim())) throw new Error(`${key} requires a nonempty string`);
    if (agent.tools !== undefined && (!Array.isArray(agent.tools) || agent.tools.some(tool => typeof tool !== "string" || !tool.trim()))) throw new Error("tools requires an array of tool names");
    if (agent.model !== undefined && (!agent.model || typeof agent.model.provider !== "string" || !agent.model.provider || typeof agent.model.modelId !== "string" || !agent.model.modelId)) throw new Error("model requires {provider, modelId}");
    if (agent.isolation !== undefined && agent.isolation !== "worktree") throw new Error("Unsupported isolation");
    for (const key of ["notify", "run_in_background"]) if (agent[key] !== undefined && typeof agent[key] !== "boolean") throw new Error(`${key} requires a boolean`);
    return parent.commit(async tx => {
      const state = await tx.doc(SubagentSchedulesDoc, parentId);
      if (requestId && Object.hasOwn(state.requests, requestId)) return JSON.parse(JSON.stringify(state.jobs[state.requests[requestId]]));
      const timing = parseSchedule(schedule, now());
      const job = { id: randomUUID(), agent, ...timing, status: "scheduled", fires: 0, createdAt: now() };
      state.jobs[job.id] = job;
      if (requestId) state.requests[requestId] = job.id;
      return JSON.parse(JSON.stringify(job));
    }, ctx);
  }
  async function cancel(id, jobId, ctx) {
    // A tick claims its due fires in a committed transaction before spawning.
    // Join that admission batch before cancellation; cancellation stops future
    // claims, while children already admitted by that batch keep running.
    await active;
    const parent = await owner(id, ctx);
    return parent.commit(async tx => {
      const state = await tx.doc(SubagentSchedulesDoc, parentId);
      const job = state.jobs[jobId];
      if (!job) throw new Error(`Unknown schedule: ${jobId}`);
      job.status = "cancelled";
      delete job.pending;
      return JSON.parse(JSON.stringify(job));
    }, ctx);
  }
  async function runTick(ctx) {
    const parent = await owner(parentId, ctx);
    const due = await parent.commit(async tx => {
      const state = await tx.doc(SubagentSchedulesDoc, parentId);
      const admitted = [];
      const time = now();
      for (const job of Object.values(state.jobs)) {
        if (job.status !== "scheduled" || (!job.pending && job.nextAt > time)) continue;
        job.pending ??= { at: job.nextAt, requestId: `schedule:${job.id}:${job.nextAt}` };
        admitted.push(JSON.parse(JSON.stringify(job)));
      }
      return admitted;
    }, ctx);
    for (const job of due) {
      try {
        // Each occurrence is a fresh Agent. The persisted request identifies the
        // occurrence across replay; named occurrences receive a unique alias.
        const agent = { ...job.agent, run_in_background: true, requestId: job.pending.requestId };
        if (job.kind !== "once" && agent.name) agent.name = `${agent.name}@${job.pending.at}:${job.id}`;
        const child = await subagents.spawn(parentId, agent, ctx);
        await parent.commit(async tx => {
          const state = await tx.doc(SubagentSchedulesDoc, parentId);
          const current = state.jobs[job.id];
          if (current.status !== "scheduled" || current.pending?.requestId !== job.pending.requestId) return;
          current.lastAgentId = child.id; current.lastFiredAt = job.pending.at; current.fires++;
          delete current.pending; delete current.error;
          if (current.kind === "once") current.status = "completed";
          else current.nextAt = current.kind === "interval" ? job.pending.at + (Math.floor(Math.max(0, now() - job.pending.at) / current.intervalMs) + 1) * current.intervalMs : nextCron(current.cron, now());
        }, ctx);
      } catch (error) {
        await parent.commit(async tx => {
          const state = await tx.doc(SubagentSchedulesDoc, parentId);
          if (state.jobs[job.id].status === "scheduled") state.jobs[job.id].error = String(error.message ?? error);
        }, ctx);
      }
    }
    return list(parentId, ctx);
  }
  function tick(ctx) {
    if (closed) return Promise.resolve([]);
    if (active) return active;
    active = runTick(ctx).finally(() => { active = undefined; });
    return active;
  }
  function start(ctx) {
    if (closed) throw new Error("Scheduler is closed");
    if (!timer) { timer = setInterval(() => { tick(ctx).catch(onError); }, pollMs); timer.unref?.(); }
  }
  async function close() { closed = true; clearInterval(timer); timer = undefined; await active; }
  const scheduleSchema = Type.Union([Type.String(), Type.Object({ at: Type.String() }), Type.Object({ every: Type.String() }), Type.Object({ cron: Type.String() })]);
  const reply = value => ({ content: [{ type: "text", text: JSON.stringify(value) }], details: value });
  const extension = defineExtension({ name: "companyos-subagent-scheduler", tools: [
    defineTool({ name: "schedule_subagent", description: "Schedule a durable background Agent in this session. at uses ISO timezone or +duration; every uses a duration; cron uses six UTC fields. Fires while this session is running and catches up once after reopening.",
      parameters: Type.Object({ prompt: Type.String(), name: Type.Optional(Type.String()), description: Type.Optional(Type.String()), schedule: scheduleSchema, notify: Type.Optional(Type.Boolean()), tools: Type.Optional(Type.Array(Type.String())), subagent_type: Type.Optional(Type.String()), isolation: Type.Optional(Type.Literal("worktree")), model: Type.Optional(Type.Object({ provider: Type.String(), modelId: Type.String() })) }, { additionalProperties: false }), replay: "safe",
      execute: async (args, api, ctx) => reply(await create(api.conversationId, { ...args, requestId: `schedule-tool:${api.taskId}` }, ctx)) }),
    defineTool({ name: "list_subagent_schedules", description: "List persistent session schedules and their next fire or admission error.", parameters: Type.Object({}), replay: "safe", execute: async (_args, api, ctx) => reply(await list(api.conversationId, ctx)) }),
    defineTool({ name: "cancel_subagent_schedule", description: "Cancel future fires of a session schedule. Waits for the current claimed admission batch; its admitted children continue running.", parameters: Type.Object({ id: Type.String() }), replay: "safe", execute: async (args, api, ctx) => reply(await cancel(api.conversationId, args.id, ctx)) }),
  ] });
  return { extension, create, list, cancel, tick, start, close };
}
