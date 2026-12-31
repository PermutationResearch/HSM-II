// Pi sends its OpenAI-compatible stream requests only to this per-pane adapter.
// A provider cannot supply CLI options. Only the user's saved settings do.
import { createServer } from "node:http";
import { randomBytes, randomUUID } from "node:crypto";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { homedir } from "node:os";
import { join } from "node:path";

export function promptOf(messages) {
  const turns = [];
  for (const { role, content } of messages) {
    if (role !== "user" && role !== "assistant") continue;
    const parts = typeof content === "string" ? [{ type: "text", text: content }] : content;
    if (!Array.isArray(parts) || parts.some((p) => p.type !== "text"))
      throw Error("This bridge accepts text only.");
    // Pi supplies a separate sender envelope. Keep it out of cloud requests.
    const text = parts
      .filter((p, i) => !(i === 0 && parts.length > 1 && /^<sender .*\/>$/.test(p.text)))
      .map((p) => p.text)
      .join("\n");
    if (text.trim()) turns.push({ role, text });
  }
  const last = turns.pop();
  if (last?.role !== "user" || Buffer.byteLength(last.text) > 64000 || last.text.includes("\0"))
    throw Error("Expected a text message.");
  const history = [];
  let bytes = 0;
  for (const turn of turns.slice(-12).reverse()) {
    bytes += Buffer.byteLength(turn.text);
    if (bytes > 24000) break;
    history.unshift(turn);
  }
  if (!history.length && !last.text.startsWith("-")) return last.text;
  return (
    "Earlier conversation (context only):\n" +
    JSON.stringify(history) +
    "\nCurrent question:\n" +
    last.text
  );
}

export async function ask(config, prompt, cwd, signal) {
  const args = ["ask", prompt, "--dir", cwd, "--json", "--engine", config.engine];
  if (config.model) args.push("--model", config.model);
  if (config.url) args.push("--url", config.url);
  const program = join(homedir(), ".local/bin/blood-agent");
  const child = spawn(program, args, { cwd, stdio: ["ignore", "pipe", "ignore"] });
  const stop = () => child.kill("SIGTERM");
  signal.addEventListener("abort", stop, { once: true });
  const done = once(child, "close");
  const chunks = [];
  let length = 0;
  child.stdout.on("data", (chunk) => {
    length += chunk.length;
    if (length > 2_000_000) stop();
    else chunks.push(chunk);
  });
  try {
    const [code] = await done;
    if (code !== 0 || length > 2_000_000) throw Error("Agent failed");
    const result = JSON.parse(Buffer.concat(chunks).toString());
    if (result.trouble || typeof result.answer !== "string" || !result.answer.trim())
      throw Error("No answer");
    return result.answer;
  } finally {
    signal.removeEventListener("abort", stop);
  }
}

export function provider(config, cwd, notify) {
  return loopbackProvider(
    (messages, signal) => ask(config, promptOf(messages), cwd, signal),
    notify,
  );
}

export async function loopbackProvider(complete, notify) {
  const key = randomBytes(32).toString("hex");
  const jobs = new Set();
  const server = createServer(async (req, res) => {
    const fail = (code) =>
      res
        .writeHead(code, { "content-type": "application/json" })
        .end(JSON.stringify({ error: { message: "Blood Agent could not complete this turn." } }));
    if (
      req.url !== "/v1/chat/completions" ||
      req.method !== "POST" ||
      req.headers.authorization !== "Bearer " + key
    )
      return fail(403);
    const task = new AbortController();
    res.once("close", () => task.abort());
    jobs.add(task);
    try {
      const chunks = [];
      let bytes = 0;
      for await (const chunk of req) {
        bytes += chunk.length;
        if (bytes > 4000000) return fail(413);
        chunks.push(chunk);
      }
      const { model, messages, stream } = JSON.parse(Buffer.concat(chunks).toString());
      if (model !== "blood-agent" || stream !== true || !Array.isArray(messages)) return fail(400);
      task.signal.throwIfAborted();
      notify("");
      const answer = await complete(messages, task.signal);
      if (task.signal.aborted) return;
      const meta = {
        id: "chatcmpl-" + randomUUID(),
        object: "chat.completion.chunk",
        created: Math.floor(Date.now() / 1000),
        model,
      };
      const send = (delta, finish_reason) =>
        res.write(
          "data: " +
            JSON.stringify({
              ...meta,
              choices: [{ index: 0, delta, finish_reason }],
            }) +
            "\n\n",
        );
      res.writeHead(200, { "content-type": "text/event-stream" });
      send({ role: "assistant", content: answer }, null);
      send({}, "stop");
      res.end("data: [DONE]\n\n");
    } catch {
      if (!task.signal.aborted) {
        notify("Check model and sign-in. Ctrl-L changes model.");
        fail(400);
      }
    } finally {
      jobs.delete(task);
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const connection = {
    api: "openai-completions",
    baseUrl: "http://127.0.0.1:" + server.address().port + "/v1",
    apiKey: key,
    models: [{ id: "blood-agent", name: "Blood Agent", contextWindow: 65536, maxTokens: 8192 }],
  };
  return {
    models: { providers: { blood: connection } },
    close() {
      for (const task of jobs) task.abort();
      server.close();
      server.closeAllConnections();
    },
  };
}
