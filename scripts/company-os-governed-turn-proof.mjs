#!/usr/bin/env node
// One governed `companyos chat` turn, proven from host records: a model turn,
// a governed tool call that the host settled or explicitly denied, and a
// settled finish receipt naming the harness and the admitted model.
// Runbook: docs/company-os/GOVERNED_TURN_PROOF.md
import { spawn } from "node:child_process";
import { realpathSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const HARNESS = "omp";
export const DEFAULT_PROMPT =
  "Use your read tool to open README.md in the current directory and reply with its first heading only. Do not modify any files.";

const same = (a, b) => typeof a === "string" && typeof b === "string" && a.toLowerCase() === b.toLowerCase();
const isUuid = (value) => typeof value === "string" && UUID.test(value);

/** Family-qualified ids the host serves at GET …/receipts/:receipt_id. */
export const governanceReceiptId = (id) => `governance:${String(id).toLowerCase()}`;

/** Tool events that count as "host effect or explicit deny", with their receipts named. */
function governedToolEvents(events) {
  return events.filter((event) => {
    const payload = event.payload ?? {};
    if (event.event_type === "terminal_tool_completed") {
      return isUuid(payload.action_id) && isUuid(payload.authorization_receipt_id)
        && isUuid(payload.settlement_receipt_id);
    }
    if (event.event_type === "terminal_tool_denied") {
      return isUuid(payload.action_id) && isUuid(payload.authorization_receipt_id);
    }
    return false;
  });
}

/** Receipts the evaluator needs, given the run's events and the finish receipt the launcher printed. */
export function receiptIdsToFetch(events, finishReceiptId) {
  const ids = new Set();
  if (isUuid(finishReceiptId)) ids.add(governanceReceiptId(finishReceiptId));
  const [tool] = governedToolEvents(events);
  if (tool) {
    ids.add(governanceReceiptId(tool.payload.authorization_receipt_id));
    if (tool.payload.settlement_receipt_id) ids.add(governanceReceiptId(tool.payload.settlement_receipt_id));
  }
  return [...ids];
}

/**
 * Pure verdict over host records. `receipts` maps family-qualified receipt ids
 * to the host's receipt body, or null when the host did not return one.
 */
export function evaluateGovernedTurn({ runId, events, receipts = {}, finishReceiptId, expectedModel, chatExitCode }) {
  const checks = [];
  const check = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  if (chatExitCode !== undefined) {
    check("chat_exit", chatExitCode === 0, `companyos chat exited ${chatExitCode}`);
  }

  const finishes = events.filter((event) => event.event_type === "terminal_run_finished");
  const finish = finishes.length === 1 ? finishes[0] : null;
  check(
    "run_finished",
    finish && finish.phase === "success",
    finish
      ? `terminal_run_finished phase=${finish.phase}`
      : `expected one terminal_run_finished event, found ${finishes.length}`,
  );

  const receipt = finish?.payload?.receipt ?? {};
  const binding = receipt.host_model_binding ?? {};
  check(
    "harness",
    finish && finish.backend === HARNESS && receipt.provider === HARNESS && binding.provider === HARNESS,
    `backend=${finish?.backend} receipt.provider=${receipt.provider} binding.provider=${binding.provider}`,
  );

  const model = finish?.model;
  check(
    "model",
    typeof model === "string" && model.length > 0
      && (expectedModel === undefined || model === expectedModel)
      && receipt.requested_model === model && receipt.effective_model === model
      && !receipt.fallback_reason,
    `model=${model} requested=${receipt.requested_model} effective=${receipt.effective_model}`
      + (expectedModel === undefined ? "" : ` expected=${expectedModel}`)
      + (receipt.fallback_reason ? ` fallback=${receipt.fallback_reason}` : ""),
  );

  const modelTurns = events.filter((event) => event.event_type === "terminal_model_completed");
  check(
    "model_turn",
    modelTurns.length > 0 && modelTurns.every((event) => event.model === model),
    `${modelTurns.length} terminal_model_completed event(s)`
      + (modelTurns.some((event) => event.model !== model) ? " with a model other than the admitted one" : ""),
  );

  const tools = governedToolEvents(events);
  const [tool] = tools;
  check(
    "governed_tool",
    tool && tools.every((event) => event.backend === HARNESS && event.model === model),
    tool
      ? `${tool.event_type} ${tool.tool_name} (action ${tool.payload.action_id})`
      : "no terminal_tool_completed or terminal_tool_denied event carrying host receipts",
  );

  if (tool) {
    const denied = tool.event_type === "terminal_tool_denied";
    const auth = receipts[governanceReceiptId(tool.payload.authorization_receipt_id)];
    const settled = denied ? null : receipts[governanceReceiptId(tool.payload.settlement_receipt_id)];
    const linked = (body, kind) => body && body.kind === kind && same(body.subject_id, tool.payload.action_id)
      && same(body.payload?.run_id, runId);
    const authKind = denied ? "run_capability_action_denied" : "run_capability_action_allowed";
    check(
      "tool_receipts",
      linked(auth, authKind) && (denied || linked(settled, "run_capability_action_settled")),
      `authorization=${auth?.kind ?? "missing"}` + (denied ? "" : ` settlement=${settled?.kind ?? "missing"}`),
    );
  } else {
    check("tool_receipts", false, "no governed tool event to check");
  }

  const finishReceipt = isUuid(finishReceiptId) ? receipts[governanceReceiptId(finishReceiptId)] : null;
  check(
    "finish_receipt",
    finish && finishReceipt && finishReceipt.kind === "terminal_run_finished"
      && same(finishReceipt.subject_id, runId)
      && same(finishReceipt.payload?.execution_event_id, finish.id)
      && finishReceipt.payload?.status === "success",
    !isUuid(finishReceiptId)
      ? "no finish receipt id (the launcher prints `Company OS run receipt <id>`)"
      : finishReceipt
        ? `kind=${finishReceipt.kind} status=${finishReceipt.payload?.status}`
        : "host returned no receipt for that id",
  );

  return { pass: checks.every((item) => item.ok), runId, model, checks };
}

function options(argv) {
  const opts = { prompt: DEFAULT_PROMPT, json: false };
  for (let i = 0; i < argv.length; i++) {
    const item = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) throw new Error(`${item} needs a value`);
      return argv[++i];
    };
    if (item === "--run-id") opts.runId = next();
    else if (item === "--receipt") opts.receipt = next();
    else if (item === "--model") opts.model = next();
    else if (item === "--company") opts.company = next();
    else if (item === "--prompt") opts.prompt = next();
    else if (item === "--json") opts.json = true;
    else if (item === "--help" || item === "-h") {
      console.log(`Usage:
  company-os-governed-turn-proof.mjs [--prompt TEXT] [--model MODEL] [--company ID] [--json]
      Runs one noninteractive \`companyos chat --prompt\` turn, then checks its host records.
  company-os-governed-turn-proof.mjs --run-id RUN_ID --receipt RECEIPT_ID [--model MODEL] [--json]
      Checks a run you already finished (for example an interactive turn in Tern).
Exit 0 only when every check passes.`);
      process.exit(0);
    } else throw new Error(`Unknown option: ${item}`);
  }
  if (opts.runId && !isUuid(opts.runId)) throw new Error("--run-id must be a UUID");
  if (opts.runId && !isUuid(opts.receipt ?? "")) throw new Error("--run-id needs --receipt RECEIPT_ID (a UUID)");
  if (!opts.runId && opts.receipt) throw new Error("--receipt is only used with --run-id");
  return opts;
}

/** Run the governed turn, echoing stderr while reading the run and receipt ids from it. */
async function runChatTurn(root, opts) {
  const args = [join(root, "scripts", "company-os-chat.mjs"), "--prompt", opts.prompt];
  if (opts.model) args.push("--model", opts.model);
  if (opts.company) args.push("--company", opts.company);
  const child = spawn(process.execPath, args, { stdio: ["inherit", "inherit", "pipe"] });
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    process.stderr.write(chunk);
    stderr += chunk.toString("utf8");
  });
  const code = await new Promise((done, fail) => {
    child.once("error", fail);
    child.once("close", (exitCode) => done(exitCode ?? 1));
  });
  const runId = stderr.match(/governed OMP run ([0-9a-f-]{36})/i)?.[1];
  const receipt = stderr.match(/Company OS run receipt ([0-9a-f-]{36})/i)?.[1];
  return { code, runId, receipt };
}

async function hostClient() {
  const dist = (name) => new URL(`../services/company-os-mcp-server/dist/${name}`, import.meta.url).href;
  let cli;
  let terminal;
  try {
    cli = await import(dist("cli-client.js"));
    terminal = await import(dist("terminal-chat-client.js"));
  } catch (error) {
    throw new Error(`Company OS CLI client is not built (npm --prefix services/company-os-mcp-server run build): ${error.message}`);
  }
  const env = {
    ...process.env,
    HSM_COMPANY_OS_AUTH_HOME: resolve(process.env.HSM_COMPANY_OS_AUTH_HOME ?? process.env.HSMII_HOME ?? join(homedir(), ".hsmii")),
  };
  return terminal.resolveTerminalChatClient(cli.defaultCliAuth(false), env, {
    requireCliSession: true,
    requireLocal: true,
  });
}

async function runEvents(client, companyId, runId) {
  const events = [];
  let after = 0;
  for (;;) {
    const page = await client.get(
      `/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/execution-events`,
      { query: { after_seq: after, limit: 2000 }, principalCompanyId: companyId },
    );
    const batch = Array.isArray(page?.events) ? page.events : [];
    events.push(...batch);
    if (batch.length < 2000 || typeof page.last_seq !== "number") return events;
    after = page.last_seq;
  }
}

async function fetchReceipts(client, companyId, ids) {
  const receipts = {};
  for (const id of ids) {
    try {
      receipts[id] = await client.get(
        `/api/company/companies/${encodeURIComponent(companyId)}/receipts/${encodeURIComponent(id)}`,
        { principalCompanyId: companyId },
      );
    } catch (error) {
      if (error?.status !== 404) throw error;
      receipts[id] = null;
    }
  }
  return receipts;
}

async function main() {
  const opts = options(process.argv.slice(2));
  const root = realpathSync(join(dirname(fileURLToPath(import.meta.url)), ".."));
  let chatExitCode;
  let runId = opts.runId;
  let finishReceiptId = opts.receipt;
  if (!runId) {
    const turn = await runChatTurn(root, opts);
    chatExitCode = turn.code;
    runId = turn.runId;
    finishReceiptId = turn.receipt;
    if (!runId) {
      console.error(`proof: FAIL admission — companyos chat exited ${turn.code} without announcing a governed run id.`);
      process.exitCode = 1;
      return;
    }
  }
  const { client, companyId } = await hostClient();
  if (opts.company && companyId !== opts.company) throw new Error(`CLI is signed into ${companyId}, not ${opts.company}.`);
  const events = await runEvents(client, companyId, runId);
  const receipts = await fetchReceipts(client, companyId, receiptIdsToFetch(events, finishReceiptId));
  const verdict = evaluateGovernedTurn({
    runId, events, receipts, finishReceiptId, expectedModel: opts.model, chatExitCode,
  });
  if (opts.json) {
    console.log(JSON.stringify({ ...verdict, company_id: companyId, finish_receipt_id: finishReceiptId ?? null }, null, 2));
  } else {
    console.log(`Governed turn proof · company ${companyId} · run ${runId}`);
    for (const item of verdict.checks) console.log(`  ${item.ok ? "PASS" : "FAIL"}  ${item.name.padEnd(15)} ${item.detail}`);
    console.log(verdict.pass ? "proof: PASS" : "proof: FAIL");
  }
  if (!verdict.pass) process.exitCode = 1;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(`proof: ${error.message}`);
    process.exitCode = 1;
  });
}
