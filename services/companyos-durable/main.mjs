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
//
//   node main.mjs            # chat loop
//   echo "fix the test" | node main.mjs   # one-shot from stdin

import { worldCommand } from "./world.mjs";
import { installFleetShortcut } from "./fleet-view.mjs";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { createInterface } from "node:readline/promises";
import { importSessionStorage, resolveSessionStorage } from "./storage.mjs";
import { openNodeRuntime } from "./node-host.mjs";
import { exportSession, importSession, recoverImport } from "./transfer.mjs";

async function runChat(config) {
  const session = await openNodeRuntime(config, BACKGROUND_CONTEXT, process.env, event => {
    if (event.type === "failure") console.error(`companyos: summary failed (attempt ${event.attempt}/${event.attempts}), retrying: ${event.error.message}`);
    if (event.type === "fallback") console.error(`companyos: summary replaced by a bounded cut after repeated failures`);
    if (event.type === "waiting") console.error(`companyos: summarizing ${event.pending} line(s) of memory before answering…`);
  });
  const { root, memory } = session;
  try {
    const memoryStatus = () => {
      const s = memory.status();
      return `${s.messages} messages · ${s.viewLines} view lines (${s.viewBytes} B) · ${s.pending} pending · ${s.running} running · ${s.failing} failing`;
    };
    console.log(`companyos · durable chat`);
    console.log(`  storage      ${config.storagePath}`);
    console.log(`  memory       ${config.memoryPath}`);
    console.log(`               ${memoryStatus()}`);
    console.log(`  session      ${config.sessionId}  (COMPANYOS_SESSION to reopen elsewhere)`);
    const effectiveAgent = await root.agent(BACKGROUND_CONTEXT);
    console.log(`  model        ${effectiveAgent.model.provider}/${effectiveAgent.model.modelId}`);
    console.log(`  conversation ${root.id}  (same session every restart)`);
    console.log(`  /exit to quit, /help for commands`);

    const submit = content => session.submit(content);

    const oneShot = async (content) => {
      const settled = await submit(content);
      if (settled.status === "done") process.stdout.write(settled.text.trim() + "\n");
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
    rl.setPrompt("\n› ");
    let waitingForInput = false;
    const fleet = installFleetShortcut(session, rl, { isReady: () => waitingForInput });
    try {
      for (;;) {
        waitingForInput = true;
        let line;
        try { line = await rl.question("\n› "); } finally { waitingForInput = false; }
        const t = line.trim();
        if (t === "") continue;
        if (t === "/exit" || t === "/quit") break;
        if (t === "/help") {
          console.log("/exit  quit · /agents  live fleet · /schedules  scheduled jobs · /memory  memory status · /view  what the agent sees · /world  accepted living-world definitions (read-only) · /help  this · anything else goes to the agent");
          continue;
        }
        if (t === "/agents") {
          await fleet.show();
          continue;
        }
        if (t === "/schedules") { console.log(JSON.stringify(await session.scheduler.list(root.id, BACKGROUND_CONTEXT), null, 2)); continue; }
        if (t === "/memory") { console.log(memoryStatus()); continue; }
        if (t === "/world") { console.log(await worldCommand({ settings: session.world })); continue; }
        if (t === "/view") { console.log(memory.render()); continue; }
        const settled = await submit(t);
        if (settled.status === "done") process.stdout.write("\n" + (settled.text.trim() || "(no text answer)") + "\n");
        else process.stdout.write("\n(unanswered: " + settled.reason + ")\n");
      }
    } finally { await fleet.close(); rl.close(); }
  } finally { await session.close(); }
}

async function main() {
  process.umask(0o077);
  const args = process.argv.slice(2);
  if (args.length === 1 && ["--help", "-h"].includes(args[0])) {
    console.log("Usage: node main.mjs [--storage-info | --import-storage PATH | --export-session DIR | --import-session DIR | --recover-import]\nHistory defaults to ~/.hsmii/company-os/pi-durable/sessions/<session>/companyos.sqlite.\nStop the session before export/import. Bundles preserve checkpoints and OptChat memory; destinations are never overwritten.");
    return;
  }
  if (args.length && !(args.length === 1 && ["--storage-info", "--recover-import"].includes(args[0]))
      && !(args.length === 2 && ["--import-storage", "--export-session", "--import-session"].includes(args[0]))) {
    throw new Error("Unknown option. Use --help.");
  }
  const config = await resolveSessionStorage();
  if (args[0] === "--storage-info") { console.log(JSON.stringify(config, null, 2)); return; }
  if (args[0] === "--export-session") { console.log(`Exported history to ${await exportSession(config, args[1])}. Source retained.`); return; }
  if (args[0] === "--import-session") { await importSession(config, args[1]); console.log(`Imported complete session: ${config.sessionId}`); return; }
  if (args[0] === "--recover-import") { await recoverImport(config); console.log("History import recovered."); return; }
  if (args[0] === "--import-storage") {
    await importSessionStorage(config, args[1]);
    console.log(`Imported history to ${config.storagePath}. Source retained. Session: ${config.sessionId}`);
    return;
  }
  await runChat(config);
}

main().catch(error => { console.error(`companyos: ${error.message}`); process.exitCode = 1; });
