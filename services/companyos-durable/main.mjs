// companyos — durable terminal chat on Pi Durable.
//
// One conversation lives in a SQLite file. Close the process and reopen it and
// you get the same conversation back, mid-work, because every step checkpoints
// through the harness. The model runs wherever the provider key is; no key is
// ever stored by this file.
//
//   COMPANYOS_PROVIDER  openrouter | deepseek | openai   (default: openrouter)
//   COMPANYOS_MODEL     model id; falls back to DEFAULT_LLM_MODEL
//   COMPANYOS_COMPACT_MODEL  memory compressor model id, same provider (default: COMPANYOS_MODEL)
//   COMPANYOS_STORAGE   explicit sqlite path (default: per-user session store)
//   COMPANYOS_SESSION   stable session name (default: repository identity)
//   COMPANYOS_CWD       tool working directory             (default: $PWD)
//   COMPANYOS_WORLD_SYNC=1  copy recent Company OS living-world events into the memory
//                       before each run; needs HSM_COMPANY_ID, HSM_PRINCIPAL_TOKEN and
//                       HSM_COMPANY_API_BEARER_TOKEN (HSM_COMPANY_API_BASE defaults to
//                       http://127.0.0.1:3847). Read-only; /world lists accepted definitions.
//
//   node main.mjs            # chat loop
//   echo "fix the test" | node main.mjs   # one-shot from stdin

import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { contentText } from "@earendil-works/pi-ai";
import { createModels } from "@earendil-works/pi-ai/models";
import { openrouterProvider } from "@earendil-works/pi-ai/providers/openrouter";
import { deepseekProvider } from "@earendil-works/pi-ai/providers/deepseek";
import { openaiProvider } from "@earendil-works/pi-ai/providers/openai";
import { createRegistry, watchEvents } from "@earendil-works/pi-durable";
import { CodingTools } from "@earendil-works/pi-durable/tools";
import { createInterface } from "node:readline/promises";
import { importSessionStorage, resolveSessionStorage } from "./storage.mjs";
import { openChatSession } from "./session.mjs";
import { Memory } from "./memory.mjs";
import { createMemoryLink, MEMORY_SETTINGS } from "./memory-extension.mjs";
import { worldCommand, worldFromEnv } from "./world.mjs";

const ctx = BACKGROUND_CONTEXT;

const providerName = process.env.COMPANYOS_PROVIDER ?? "openrouter";
const model =
  process.env.COMPANYOS_MODEL ?? process.env.DEFAULT_LLM_MODEL ?? "openai/gpt-oss-120b:free";
// The memory compressor: cheap but competent, on the same provider.
const compactModel = process.env.COMPANYOS_COMPACT_MODEL ?? model;

const providers = {
  openrouter: openrouterProvider,
  deepseek: deepseekProvider,
  openai: openaiProvider,
};
async function runChat(config) {
  const makeProvider = providers[providerName];
  if (!makeProvider) throw new Error(`Unknown COMPANYOS_PROVIDER "${providerName}" (openrouter | deepseek | openai)`);
  const { storagePath, sessionId } = config;
  const models = createModels();
  models.setProvider(makeProvider());

  const registry = createRegistry();
  registry.install(CodingTools); // tool-specific replay policy belongs to Pi Durable

  let compressor;
  const summarize = async (request) => {
    compressor ??= models.getModel(providerName, compactModel);
    if (!compressor) {
      await models.refresh({ providers: [providerName] });
      compressor = models.getModel(providerName, compactModel);
    }
    if (!compressor) throw new Error(`Unknown compressor model ${providerName}/${compactModel} (COMPANYOS_COMPACT_MODEL)`);
    const reply = await models.completeSimple(compressor, request);
    if (reply.stopReason === "error" || reply.stopReason === "aborted") throw new Error(reply.errorMessage ?? reply.stopReason);
    return reply;
  };
  const onEvent = (event) => {
    if (event.type === "failure") {
      const node = `${event.i * 2 ** event.l}+${2 ** event.l}`;
      console.error(`companyos: summary ${node} failed (attempt ${event.attempt}/${event.attempts}): ${event.error.message}`);
    } else if (event.type === "fallback") {
      console.error(`companyos: summary ${event.i * 2 ** event.l}+${2 ** event.l} replaced by a cut of its input after repeated failures`);
    } else if (event.type === "waiting") {
      const failing = event.failing ? ` (${event.failing} failing, retrying)` : "";
      console.error(`companyos: summarizing ${event.pending} line(s) of memory before answering${failing}…`);
    }
  };

  const session = await openChatSession(config, {
    models, registry, agent: { model: { provider: providerName, modelId: model } },
    settings: MEMORY_SETTINGS,
    openMemory: (path) => Memory.open(path, { summarize, onEvent }),
  }, ctx);
  const { harness, root, memory } = session;
  try {
    const { settings: world, sync: worldSync } = worldFromEnv({ memory });
    const link = createMemoryLink({ memory, harness, conversation: root, beforeView: worldSync });
    registry.install(link.extension); // before resume(): interrupted runs also start from the view
    if (!(await harness.inspect(ctx)).tasks.length) await link.project(ctx);

    const memoryStatus = () => {
      const s = memory.status();
      return `${s.messages} messages · ${s.viewLines} view lines (${s.viewBytes} B) · ${s.pending} pending · ${s.running} running · ${s.failing} failing`;
    };
    console.log(`companyos · durable chat`);
    console.log(`  storage      ${storagePath}`);
    console.log(`  memory       ${config.memoryPath}`);
    console.log(`               ${memoryStatus()} · compressor ${providerName}/${compactModel}`);
    if (worldSync) console.log(`  world sync   on (${world.config.apiBase}, company ${world.config.companyId})`);
    console.log(`  session      ${sessionId}  (COMPANYOS_SESSION to reopen elsewhere)`);
    const effectiveAgent = await root.agent(ctx);
    console.log(`  model        ${effectiveAgent.model.provider}/${effectiveAgent.model.modelId}`);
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
    harness.resume(); // watch is attached before interrupted work resumes

    const submit = async (content) => {
      text = "";
      const sub = await root.submit({ type: "input", content }, ctx);
      const settled = await sub.wait(ctx);
      // Start summarizing the answer now, so the next turn waits less.
      if (settled.status === "done") await link.project(ctx, settled.answer);
      // Allow the final watched event to arrive before printing.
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
      return;
    }

    const rl = createInterface({ input: process.stdin, output: process.stdout });
    try {
      for (;;) {
        const line = await rl.question("\n› ");
        const t = line.trim();
        if (t === "") continue;
        if (t === "/exit" || t === "/quit") break;
        if (t === "/help") {
          console.log("/exit  quit · /memory  memory status · /view  what the agent sees · /world  accepted living-world definitions (read-only) · /help  this · anything else goes to the agent");
          continue;
        }
        if (t === "/memory") { console.log(memoryStatus()); continue; }
        if (t === "/view") { console.log(memory.render()); continue; }
        if (t === "/world") { console.log(await worldCommand({ settings: world })); continue; }
        const settled = await submit(t);
        if (settled.status === "done") process.stdout.write("\n" + (text.trim() || "(no text answer)") + "\n");
        else process.stdout.write("\n(unanswered: " + settled.reason + ")\n");
      }
    } finally { rl.close(); }
  } finally { await session.close(); }
}

async function main() {
  process.umask(0o077);
  const args = process.argv.slice(2);
  if (args.length === 1 && ["--help", "-h"].includes(args[0])) {
    console.log("Usage: node main.mjs [--storage-info | --import-storage PATH]\nHistory defaults to ~/.hsmii/company-os/pi-durable/sessions/<session>/companyos.sqlite.\nSet COMPANYOS_SESSION to reopen a named session across worktrees; COMPANYOS_STORAGE explicitly overrides the file.");
    return;
  }
  if (args.length && !(args.length === 1 && args[0] === "--storage-info")
      && !(args.length === 2 && args[0] === "--import-storage")) {
    throw new Error("Unknown option. Use --help, --storage-info, or --import-storage PATH.");
  }
  const config = await resolveSessionStorage();
  if (args[0] === "--storage-info") { console.log(JSON.stringify(config, null, 2)); return; }
  if (args[0] === "--import-storage") {
    await importSessionStorage(config, args[1]);
    console.log(`Imported history to ${config.storagePath}. Source retained. Session: ${config.sessionId}`);
    return;
  }
  await runChat(config);
}

main().catch(error => { console.error(`companyos: ${error.message}`); process.exitCode = 1; });
