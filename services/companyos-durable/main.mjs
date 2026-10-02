// companyos — durable terminal chat on Pi Durable.
//
// One conversation lives in a SQLite file. Close the process and reopen it and
// you get the same conversation back, mid-work, because every step checkpoints
// through the harness. The model runs wherever the provider key is; no key is
// ever stored by this file.
//
//   COMPANYOS_PROVIDER  openrouter | deepseek | openai   (default: openrouter)
//   COMPANYOS_MODEL     model id; falls back to DEFAULT_LLM_MODEL
//   COMPANYOS_STORAGE   sqlite path                        (default: ./companyos.sqlite)
//   COMPANYOS_CWD       tool working directory             (default: $PWD)
//
//   node main.mjs            # chat loop
//   echo "fix the test" | node main.mjs   # one-shot from stdin

import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { contentText } from "@earendil-works/pi-ai";
import { createModels } from "@earendil-works/pi-ai/models";
import { openrouterProvider } from "@earendil-works/pi-ai/providers/openrouter";
import { deepseekProvider } from "@earendil-works/pi-ai/providers/deepseek";
import { openaiProvider } from "@earendil-works/pi-ai/providers/openai";
import { createRegistry, Harness, watchEvents } from "@earendil-works/pi-durable";
import { NodeExecutionEnv } from "@earendil-works/pi-durable/env/node";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { CodingTools } from "@earendil-works/pi-durable/tools";
import { createInterface } from "node:readline/promises";

const ctx = BACKGROUND_CONTEXT;

const providerName = process.env.COMPANYOS_PROVIDER ?? "openrouter";
const model =
  process.env.COMPANYOS_MODEL ?? process.env.DEFAULT_LLM_MODEL ?? "openai/gpt-oss-120b:free";
const storagePath = process.env.COMPANYOS_STORAGE ?? "./companyos.sqlite";
const cwd = process.env.COMPANYOS_CWD ?? process.cwd();

const providers = {
  openrouter: openrouterProvider,
  deepseek: deepseekProvider,
  openai: openaiProvider,
};
const makeProvider = providers[providerName];
if (!makeProvider) {
  console.error(`companyos: unknown COMPANYOS_PROVIDER "${providerName}" (openrouter | deepseek | openai)`);
  process.exit(1);
}

const models = createModels();
models.setProvider(makeProvider());

const registry = createRegistry();
registry.install(CodingTools); // read, write, edit, bash — durable, replay-safe tool calls

const env = () => new NodeExecutionEnv({ cwd });
const harness = await Harness.open(await openNodeSqliteStorage(storagePath), { models, registry, env }, ctx);
harness.resume(); // continue any run the last process left unfinished

const root = await harness.root(ctx, {
  agent: { model: { provider: providerName, modelId: model }, cwd },
});

console.log(`companyos · durable chat`);
console.log(`  storage      ${storagePath}`);
console.log(`  model        ${providerName}/${model}`);
console.log(`  conversation ${root.id}  (same session every restart)`);
console.log(`  /exit to quit, /help for commands`);

// Accumulate the assistant's answer text for the current turn.
let text = "";
const stream = await watchEvents(harness, root.id, ctx);
stream.start(async (events) => {
  for (const ev of events) {
    if (ev.type === "message_end") {
      let out = "";
      for (const m of ev.entry.model ?? []) {
        if (m.role === "assistant") out += contentText(m.content);
      }
      text = out; // authoritative final text (also covers non-streaming providers)
    }
  }
});

const submit = async (content) => {
  text = "";
  const sub = await root.submit({ type: "input", content }, ctx);
  const settled = await sub.wait(ctx);
  // ponytail: small flush window so the last streamed deltas land before print
  await new Promise((r) => setTimeout(r, 50));
  return settled;
};

const oneShot = async (content) => {
  const settled = await submit(content);
  if (settled.status === "done") process.stdout.write(text.trim() + "\n");
  else process.stdout.write(`(unanswered: ${settled.reason})\n`);
};

if (!process.stdin.isTTY) {
  // piped input: run each non-empty line as a turn, then exit
  const lines = [];
  for await (const line of createInterface({ input: process.stdin })) {
    if (line.trim()) lines.push(line.trim());
  }
  for (const line of lines) await oneShot(line);
  process.exit(0);
}

const rl = createInterface({ input: process.stdin, output: process.stdout });
for (;;) {
  const line = await rl.question("\n› ");
  const t = line.trim();
  if (t === "") continue;
  if (t === "/exit" || t === "/quit") break;
  if (t === "/help") {
    console.log("/exit  quit · /help  this · anything else goes to the agent");
    continue;
  }
  const settled = await submit(t);
  if (settled.status === "done") process.stdout.write("\n" + (text.trim() || "(no text answer)") + "\n");
  else process.stdout.write("\n(unanswered: " + settled.reason + ")\n");
}
rl.close();
