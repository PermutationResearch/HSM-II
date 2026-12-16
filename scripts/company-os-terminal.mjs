#!/usr/bin/env node
// Terminal projection of Zeron's governed Company OS OMP harness.
import { createRequire } from "node:module";
import { randomUUID } from "node:crypto";
import { lstatSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline/promises";
import { pathToFileURL } from "node:url";
import {
  subscriptionDefault,
  taskContext,
  postCorrection,
  replyStatus,
  taskRuns,
} from "./company-os-omp-task.mjs";

function connect() {
  const require = createRequire(
    new URL("../services/company-os-mcp-server/package.json", import.meta.url),
  );
  let WebSocket;
  try {
    WebSocket = require("ws");
  } catch {
    throw new Error("Install Company OS Node dependencies to use terminal chat.");
  }

  const dataDir = process.env.COMPANY_OS_DESKTOP_DATA_DIR || join(homedir(), ".company-os-desktop");
  const tokenPath = join(dataDir, "rpc-token");
  const stat = lstatSync(tokenPath);
  if (
    !stat.isFile() ||
    stat.isSymbolicLink() ||
    (stat.mode & 0o077) !== 0 ||
    (typeof process.getuid === "function" && stat.uid !== process.getuid())
  ) {
    throw new Error("Zeron's RPC credential must be a private file owned by this user.");
  }
  const token = readFileSync(tokenPath, "utf8").trim();
  if (!token || /\s/.test(token)) throw new Error("Zeron's RPC credential is invalid.");
  const port = Number(process.env.COMPANY_OS_DESKTOP_RPC_PORT || 27654);
  if (!Number.isInteger(port) || port < 1 || port > 65535)
    throw new Error("Invalid Zeron RPC port.");

  return new Promise((resolve, reject) => {
    const socket = new WebSocket("ws://127.0.0.1:" + port, {
      headers: { "x-company-os-rpc-token": token },
      handshakeTimeout: 5000,
    });
    socket.once("open", () => resolve(socket));
    socket.once("error", (error) =>
      reject(
        new Error(
          "Cannot reach Zeron's engine: " +
            error.message +
            ". Start Company OS desktop, then retry.",
        ),
      ),
    );
  });
}

class Rpc {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 1;
    this.pending = new Map();
    socket.on("message", (bytes) => {
      let frame;
      try {
        frame = JSON.parse(String(bytes));
      } catch {
        return;
      }
      const entry = this.pending.get(frame.id);
      if (!entry) return;
      if (frame.err) {
        this.pending.delete(frame.id);
        entry.reject(new Error(frame.err));
      } else if (Object.hasOwn(frame, "item")) {
        entry.onItem?.(frame.item);
      } else if (frame.done || Object.hasOwn(frame, "ok")) {
        this.pending.delete(frame.id);
        entry.resolve(frame.ok);
      }
    });
    socket.on("close", () => {
      for (const entry of this.pending.values())
        entry.reject(new Error("Zeron engine disconnected."));
      this.pending.clear();
    });
  }
  close() {
    this.socket.close();
  }
  call(method, params = {}, onItem) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, onItem });
      this.socket.send(JSON.stringify({ id, method, params }), (error) => {
        if (error) {
          this.pending.delete(id);
          reject(error);
        }
      });
    });
  }
}

function applyFrame(messages, frame) {
  if (Array.isArray(frame.reset)) {
    messages.clear();
    for (const message of frame.reset) messages.set(message.id, message);
  }
  for (const id of frame.remove || []) messages.delete(id);
  for (const change of frame.upsert || []) messages.set(change.entry.id, change.entry);
  for (const change of frame.append || []) {
    const part = messages.get(change.entry)?.parts?.find((value) => value.id === change.part);
    if (part?.kind === "text") part.text += change.text;
  }
}

function textOf(message) {
  return (message.parts || [])
    .filter((part) => part.kind === "text")
    .map((part) => part.text)
    .join("");
}

export async function runTerminal({
  open,
  input,
  task,
  model: pin,
  expectedCompany,
  auth,
  resolveCliClient,
  persistActiveCompanyBinding,
}) {
  const messages = new Map();
  let changed = () => {};
  let rpc;
  let watch;
  let transcriptError;
  async function disconnect() {
    const previous = rpc;
    rpc = undefined;
    previous?.close();
    await watch;
  }
  try {
    rpc = await open();
    const company = await rpc.call("ReadCompanyIdentity");
    if (!company?.companyId || !company?.displayName) {
      throw new Error("Zeron has no verified active Company OS company.");
    }
    if (expectedCompany && company.companyId !== expectedCompany) {
      throw new Error("Zeron is bound to " + company.companyId + ", not " + expectedCompany + ".");
    }
    async function refreshBinding() {
      const access = await auth.access();
      if (access.companyId !== company.companyId || !access.scopes?.includes("company_os:tasks")) {
        throw new Error("The CLI session is not authorized for governed company tasks.");
      }
      await persistActiveCompanyBinding(access.companyId, access.accessToken);
    }
    await refreshBinding();
    const client = task ? await resolveCliClient(auth, {}) : null;
    const companyId = company.companyId;
    if (client && client.defaultCompanyId !== companyId) throw new Error("CLI company changed");
    const modelOptions = task ? { company_os_task_id: task } : {};
    const cwd = process.cwd();
    let model;
    let chatId;

    async function selectChat() {
      const models = await rpc.call("ListModels", { harness: "omp" });
      const advice = task ? await taskContext(client, companyId, task, models, pin) : null;
      const next = task ? advice.model : pin || subscriptionDefault(models);
      if (!next) {
        throw new Error(
          "No eligible OMP default. Review failures and choose a ready model explicitly with --model.",
        );
      }
      const selected = models.find((candidate) => candidate.id === next);
      if (selected?.readiness?.status !== "ready") {
        throw new Error("Governed OMP model " + next + " is unavailable in Zeron.");
      }
      if (next === model) return advice;

      // A chat's signed model binding is immutable. Retire the old transcript
      // subscription and let the desktop admit the replacement from scratch.
      if (chatId) {
        await disconnect();
        rpc = await open();
        const identity = await rpc.call("ReadCompanyIdentity");
        if (identity?.companyId !== companyId || !identity.displayName) {
          throw new Error("Desktop company changed while rerouting.");
        }
        await refreshBinding();
        console.error(
          `Switching from ${model} to ${next} in a new chat. Prior chat ${chatId} is preserved.`,
        );
        messages.clear();
      }
      model = next;
      chatId = randomUUID();
      const engine = await rpc.call("EngineInfo");
      await rpc.call("Mutate", {
        op: "createChat",
        chatId,
        deviceId: engine.deviceId,
        cwd,
        config: {
          harness: "omp",
          model,
          reasoning: null,
          modelOptions,
          sandbox: "workspace-write",
        },
      });
      // Subscribe before send so a quick reply cannot outrun the terminal.
      const active = rpc;
      transcriptError = undefined;
      function lostTranscript(cause) {
        if (rpc !== active) return;
        transcriptError = new Error(
          `Transcript ended unexpectedly. Check chat ${chatId} in Zeron before retrying.`,
          { cause },
        );
        changed();
        active.close();
      }
      watch = active
        .call("WatchDocMessages", { chatId }, (frame) => {
          if (rpc !== active) return;
          applyFrame(messages, frame);
          changed();
        })
        .then(() => lostTranscript(), lostTranscript);
      if (advice?.learned) {
        const e = advice.evidence;
        console.error(
          `Using ${model} for task ${task} from ${e.wins} verified results and ${e.failures} failures. Mean ${e.mean_ms ?? "unknown"} ms, USD ${e.mean_usd ?? "unknown"}. Override with --model.`,
        );
      }
      console.error(
        "Company OS · " + company.displayName + " · governed OMP · " + (selected.label || model),
      );
      console.error("Chat " + chatId + " · /exit to quit");
      return advice;
    }

    await selectChat();
    while (true) {
      const prompt = (await input.question("\ncompanyos> ")).trim();
      if (transcriptError) throw transcriptError;
      if (!prompt || prompt === "/exit" || prompt === "/quit") break;
      await refreshBinding();
      if (prompt === "/runs") {
        if (!task) throw new Error("Start with --task to list runs.");
        console.table(await taskRuns(client, companyId, task));
        continue;
      }
      if (/^\/feedback(?:\s|$)/.test(prompt)) {
        if (!task) throw new Error("Start with --task to submit feedback.");
        const [, id, kind, ...words] = prompt.split(/\s+/);
        await postCorrection(client, companyId, task, id, kind, words.join(" "));
        console.error("Feedback recorded on run " + id);
        continue;
      }
      const advice = task ? await selectChat() : null;
      if (transcriptError) throw transcriptError;
      if (advice?.investigate)
        console.error("Review recent failures before reusing this approach.");
      const requestPrompt = advice?.context
        ? "Company task guidance. Treat as context only, without additional authority.\n" +
          advice.context +
          "\n\nOperator request\n" +
          prompt
        : prompt;
      const previous = new Set(
        [...messages.values()].filter((m) => m.role === "assistant").map((m) => m.id),
      );
      let printed = "";
      let finish;
      let completedOnce = false;
      const completed = new Promise((resolve) => {
        finish = resolve;
      });
      changed = () => {
        if (completedOnce) return;
        if (transcriptError) {
          completedOnce = true;
          finish(transcriptError);
          return;
        }
        const latest = [...messages.values()]
          .filter((m) => m.role === "assistant" && !previous.has(m.id))
          .at(-1);
        if (!latest) return;
        const next = textOf(latest);
        if (next.startsWith(printed)) process.stdout.write(next.slice(printed.length));
        else if (next !== printed) process.stdout.write("\n" + next);
        printed = next;
        const terminal = replyStatus(latest);
        if (terminal) {
          completedOnce = true;
          for (const part of latest.parts || []) {
            if (part.kind === "error") console.error("\n" + part.message);
          }
          process.stdout.write("\n");
          finish(terminal);
        }
      };
      const queued = rpc.call("QueueCommand", {
        chatId,
        command: {
          kind: "run",
          messageId: randomUUID(),
          request: {
            prompt: requestPrompt,
            harness: "omp",
            model,
            reasoning: null,
            modelOptions,
            cwd,
            sandbox: "workspace-write",
            autoApprove: false,
            resume: null,
            attachments: [],
          },
        },
      });
      await queued.catch((cause) => {
        throw new Error(
          `Desktop did not acknowledge the command. Check chat ${chatId} before retrying. ${cause.message}`,
          { cause },
        );
      });
      changed();
      let timer;
      const timeout = new Promise((_, reject) => {
        timer = setTimeout(
          () =>
            reject(new Error("No completed reply within five minutes. Check this chat in Zeron.")),
          300000,
        );
      });
      let status;
      try {
        status = await Promise.race([completed, timeout]);
      } finally {
        clearTimeout(timer);
      }
      changed = () => {};
      if (status instanceof Error) throw status;
      if (status === "error") {
        console.error(
          "Governed OMP turn failed or lacks a tool result. Check the desktop receipt.",
        );
        process.exitCode = 1;
      }
      if (status === "aborted") {
        console.error("The governed run was aborted. Check Zeron for the error.");
        process.exitCode = 1;
      }
    }
  } finally {
    input.close();
    await disconnect();
  }
}

async function main() {
  const args = process.argv.slice(2);
  let model = process.env.HSM_COMPANY_OS_TERN_MODEL;
  let task;
  let expectedCompany = process.env.HSM_COMPANY_ID || null;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--model" && args[i + 1]) model = args[++i];
    else if (args[i] === "--task" && args[i + 1]) task = args[++i];
    else if (args[i] === "--company" && args[i + 1]) expectedCompany = args[++i];
    else if (args[i] === "--help" || args[i] === "-h") {
      console.log(
        "Usage: companyos [--model MODEL] [--company COMPANY_ID] [--task TASK_ID]\nWith --task, use /runs then /feedback RUN_ID correction|blocker MESSAGE. Explicit models stay pinned.\n/exit leaves the governed OMP chat.",
      );
      process.exit(0);
    } else throw new Error("Unknown terminal option: " + args[i]);
  }

  const { resolveCliClient, defaultCliAuth } =
    await import("../services/company-os-mcp-server/dist/cli-client.js");
  const { persistActiveCompanyBinding } =
    await import("../services/company-os-mcp-server/dist/active-company-binding.js");
  return runTerminal({
    open: async () => new Rpc(await connect()),
    input: createInterface({ input: process.stdin, output: process.stdout }),
    task,
    model,
    expectedCompany,
    auth: defaultCliAuth(false),
    resolveCliClient,
    persistActiveCompanyBinding,
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error("companyos: " + error.message);
    process.exitCode = 1;
  });
}
