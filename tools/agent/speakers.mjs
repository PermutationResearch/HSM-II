// Stand-ins for the servers of Anthropic, OpenAI (Responses) and Gemini, which
// refuse what the real ones refuse, and one that speaks as most others do.
export const sse = (events) =>
  events.map((e) => `event: x\ndata: ${JSON.stringify(e)}\n\n`).join("");

/** What each server says to a wrong request, or nothing. */
/** What a message says, in parts; one that is only text may say so. */
const parts = (m) =>
  typeof m.content === "string" ? [{ type: "text", text: m.content }] : m.content;

export const wrong = {
  anthropic(b) {
    const ids = new Set();
    let open = [];
    for (const [k, m] of b.messages.entries()) {
      if (m.role !== (k % 2 ? "assistant" : "user")) return `messages.${k}: roles must alternate`;
      if (!m.content.length) return `messages.${k}: empty`;
      for (const p of m.content) {
        if (p.type === "text" && !p.text.trim()) return "text content blocks must be non-empty";
        if (p.type === "thinking" && p.signature !== `signed:${p.thinking}`)
          return "Invalid signature in thinking block";
        if (p.type !== "tool_use") continue;
        if (ids.has(p.id)) return "tool_use ids must be unique";
        if (!/^[\w-]+$/u.test(p.id)) return "bad tool_use id";
        if (p.input?.constructor !== Object) return "input must be an object";
        ids.add(p.id);
      }
      if (m.role === "user") {
        const got = parts(m)
          .filter((p) => p.type === "tool_result")
          .map((p) => p.tool_use_id);
        if (got.join() !== open.join()) return "tool_use without tool_result";
        if (got.length && m.content[0].type !== "tool_result") return "tool_result must come first";
      }
      open = parts(m)
        .filter((p) => p.type === "tool_use")
        .map((p) => p.id);
    }
    if (!b.max_tokens) return "max_tokens: Field required";
  },
  responses(b) {
    const calls = new Set();
    for (const p of b.input) {
      if (p.type === "function_call") calls.add(p.call_id);
      if (p.type === "function_call_output" && !calls.delete(p.call_id))
        return `No tool call found for function call output with call_id ${p.call_id}`;
    }
    if (calls.size) return "No tool output found for function call";
    if (b.store !== false) return "stored";
  },
  gemini(b) {
    let open = [];
    for (const c of b.contents) {
      const calls = c.parts.filter((p) => p.functionCall);
      if (calls.length && !calls[0].thoughtSignature) return "missing a thought_signature";
      const got = c.parts.filter((p) => p.functionResponse).map((p) => p.functionResponse);
      if (got.map((g) => g.id + g.name).join() !== open.join()) return "function response mismatch";
      open = calls.map((p) => p.functionCall.id + p.functionCall.name);
    }
  },
};

export const speak = {
  anthropic(step, n, live) {
    const blocks = [];
    if (step.think)
      blocks.push({ type: "thinking", thinking: step.think, signature: `signed:${step.think}` });
    for (const x of step.before ?? []) blocks.push(x);
    if (step.say) blocks.push({ type: "text", text: step.say });
    for (const [i, [name, input]] of (step.calls ?? []).entries())
      blocks.push({ type: "tool_use", id: `toolu_${n}_${i}`, name, input });
    const usage = { input_tokens: 40, cache_read_input_tokens: 60, output_tokens: 1 };
    const stop = {
      stop_reason: step.stop ?? (step.calls ? "tool_use" : "end_turn"),
      stop_details: step.details ?? null,
    };
    if (!live) return JSON.stringify({ type: "message", content: blocks, usage, ...stop });
    const out = [{ type: "message_start", message: { usage } }, { type: "ping" }];
    for (const [index, b] of blocks.entries()) {
      const empty = { text: { text: "" }, thinking: { thinking: "", signature: "" } }[b.type];
      out.push({
        type: "content_block_start",
        index,
        content_block: { ...b, ...empty, ...(b.type === "tool_use" && { input: {} }) },
      });
      const add = (delta) => out.push({ type: "content_block_delta", index, delta });
      if (b.type === "text")
        for (const text of b.text.match(/[^]{1,3}/gu)) add({ type: "text_delta", text });
      if (b.type === "thinking") {
        add({ type: "thinking_delta", thinking: b.thinking });
        add({ type: "signature_delta", signature: b.signature });
      }
      if (b.type === "tool_use")
        for (const partial_json of (step.raw ?? JSON.stringify(b.input)).match(/[^]{1,5}/gu))
          add({ type: "input_json_delta", partial_json });
      out.push({ type: "content_block_stop", index });
    }
    out.push({ type: "message_delta", delta: stop, usage: { output_tokens: 7 } });
    if (!step.cut) out.push({ type: "message_stop" });
    return sse(out);
  },
  responses(step, n, live) {
    const items = [];
    if (step.think)
      items.push({
        type: "reasoning",
        id: `rs_${n}`,
        summary: [{ type: "summary_text", text: step.think }],
        encrypted_content: `sealed-${n}`,
      });
    if (step.say)
      items.push({
        type: "message",
        role: "assistant",
        content: [{ type: "output_text", text: step.say }],
      });
    for (const [i, [name, args]] of (step.calls ?? []).entries())
      items.push({
        type: "function_call",
        id: `fc_${n}_${i}`,
        call_id: `call_${n}_${i}`,
        name,
        arguments: JSON.stringify(args),
      });
    const usage = {
      input_tokens: step.input ?? 100,
      output_tokens: 7,
      input_tokens_details: { cached_tokens: 60 },
    };
    if (!live) return JSON.stringify({ status: "completed", output: items, usage });
    const out = [{ type: "response.created", response: {} }];
    for (const item of items) {
      if (item.type === "message")
        for (const delta of step.say.match(/[^]{1,3}/gu))
          out.push({ type: "response.output_text.delta", delta });
      out.push({ type: "response.output_item.done", item });
    }
    out.push({
      type: "response.completed",
      response: { status: "completed", output: items, usage },
    });
    return sse(out);
  },
  gemini(step, n, live) {
    const parts = [];
    if (step.think) parts.push({ text: step.think, thought: true });
    for (const text of step.say?.match(/[^]{1,3}/gu) ?? []) parts.push({ text });
    for (const [i, [name, args]] of (step.calls ?? []).entries())
      parts.push({
        functionCall: { id: `g${n}${i}`, name, args },
        ...(i === 0 && { thoughtSignature: `sig-${n}` }),
      });
    const usageMetadata = {
      promptTokenCount: 100,
      candidatesTokenCount: 4,
      thoughtsTokenCount: 3,
      cachedContentTokenCount: 60,
    };
    const one = (some, more) => ({
      candidates: [{ content: { role: "model", parts: some }, ...more }],
      usageMetadata,
    });
    if (!live) return JSON.stringify(one(parts, { finishReason: "STOP" }));
    return sse([...parts.map((p) => one([p])), one([], { finishReason: "STOP" })]);
  },
};
