import { UsageDoc } from "@earendil-works/pi-durable";

export function createFleetService({ harness, root, subagents, context }) {
  async function records() {
    return (await subagents.fleet(root.id, context)).map(agent => ({
      ...agent, parentId: agent.parentId ?? root.id, depth: agent.depth ?? 1,
    }));
  }
  async function resolve(id) {
    const agents = await records();
    const exact = agents.find(agent => String(agent.id) === String(id));
    if (exact) return exact;
    const named = agents.filter(agent => agent.name === id);
    if (named.length > 1) throw new Error(`Ambiguous agent name: ${id}; use its ID`);
    if (!named.length) throw new Error(`Unknown agent: ${id}`);
    return named[0];
  }
  async function fleet() {
    const agents = await records();
    const inspection = await harness.inspect(context);
    const rows = [{ id: root.id, name: "main", main: true, depth: 0,
      status: inspection.tasks.some(task => task.record.conversationId === root.id) ? "running" : "idle" }, ...agents];
    for (const row of rows) {
      const conversation = await harness.conversation(row.conversationId ?? row.id, context);
      if (!conversation) continue;
      const page = await conversation.entries({}, 12, undefined, context);
      const last = page.items.find(entry => entry.kind === "pi.assistant");
      const tool = last?.model?.[0]?.content?.findLast(block => block.type === "toolCall");
      if (row.status === "running" && tool) row.activity = tool.name;
      const agent = await conversation.agent(context);
      row.model = agent.model;
      row.cwd = agent.cwd;
      const usage = await harness.snapshot(UsageDoc, conversation.id, context);
      const buckets = [...Object.values(usage?.models ?? {}), ...Object.values(usage?.tools ?? {})];
      row.ownTokens = buckets.reduce((sum, value) => sum + (value.totalTokens ?? 0), 0);
      row.ownCost = buckets.reduce((sum, value) => sum + (value.cost?.total ?? 0), 0);
    }
    function aggregate(row, visited = new Set()) {
      if (visited.has(row.id)) return { tokens: 0, cost: 0 };
      visited.add(row.id);
      const total = { tokens: row.ownTokens ?? 0, cost: row.ownCost ?? 0 };
      for (const child of rows.filter(child => !child.main && child.parentId === row.id)) {
        const usage = aggregate(child, visited); total.tokens += usage.tokens; total.cost += usage.cost;
      }
      return total;
    }
    return rows.map(row => ({ ...row, ...aggregate(row) }));
  }
  async function agentTranscript(id) {
    const conversationId = String(id) === String(root.id) ? root.id : (await resolve(id)).conversationId;
    const conversation = await harness.conversation(conversationId, context);
    const page = await conversation.entries({}, 200, undefined, context);
    return page.items.toSorted((a, b) => a.id - b.id).flatMap(entry => (entry.model ?? []).map(message => ({
      id: entry.id, role: message.role,
      text: typeof message.content === "string" ? message.content : (message.content ?? []).map(block =>
        block.type === "text" ? block.text : block.type === "toolCall" ? `${block.name} ${JSON.stringify(block.arguments)}` : "").join(""),
    })));
  }
  async function controlAgent({ id, action, message, requestId }) {
    const agent = await resolve(id);
    if (action === "steer") return subagents.steer(agent.parentId, agent.id, message, context, { requestId });
    if (action === "stop") return subagents.stop(agent.parentId, agent.id, context);
    throw new Error(`Unsupported agent action: ${action}`);
  }
  return { fleet, agentTranscript, controlAgent };
}
