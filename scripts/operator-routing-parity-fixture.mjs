#!/usr/bin/env node
/**
 * Generates the parity fixture for the operator-routing predicates.
 *
 *   node scripts/operator-routing-parity-fixture.mjs
 *
 * These predicates decide whether an operator message dispatches a worker. They
 * live in `web/company-console/app/lib/agent-chat-server.ts` — a Next process
 * outside the governed admission path — and are being moved into the Rust
 * runtime (`src/company_os/operator_turn_routing.rs`).
 *
 * Fifteen regex heuristics do not survive a hand-port without evidence. This
 * script runs the TypeScript definitions as they exist today over a corpus and
 * records their verdicts; the Rust test asserts byte-identical agreement. If
 * the TypeScript changes, regenerate and the Rust must follow or the test fails.
 *
 * The slice is taken by function-name markers, not line numbers, so it survives
 * edits above and below it.
 */
import { readFile, writeFile, mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const REPO = path.resolve(import.meta.dirname, "..");
const FIXTURE = path.join(REPO, "src/company_os/operator_turn_routing_parity.json");
const TYPESCRIPT = process.env.OPERATOR_ROUTING_TYPESCRIPT
  ?? path.join(REPO, "web/company-console/node_modules/typescript/lib/typescript.js");

/**
 * Three slices, concatenated into one module: the predicates, the lane cascade,
 * and the signal builder that joins them. Each is cut at function-name markers
 * chosen so the slice excludes the file's imports — every cross-reference then
 * resolves inside the combined module, and nothing has to be stubbed.
 */
const SLICES = [
  {
    file: "web/company-console/app/lib/receipt-only-routing.mjs",
    from: "export function isReceiptOnlyNoToolReport",
    to: null,
  },
  {
    file: "web/company-console/app/lib/company-email-turn-policy.mjs",
    from: "const EMAIL_NOUN",
    to: "function optionalText",
  },
  {
    file: "web/company-console/app/lib/agent-chat-server.ts",
    from: "export function looksLikeExecutionIntent",
    to: "export function operatorChatShouldRouteWorker",
  },
  {
    file: "web/company-console/app/lib/turn-plan.ts",
    from: "export const TURN_PLAN_SCHEMA_VERSION",
    to: "export function operatorFacingPhase",
  },
  {
    file: "web/company-console/app/lib/build-turn-plan.ts",
    from: "export function buildTurnSignals",
    to: "export function buildOperatorTurnPlan",
  },
];

/** Parameter shapes that reach every branch of the lane cascade. */
const PLAN_COMBOS = [
  { name: "baseline", hasChatBackend: true, forceWorkerDispatch: false, workerFirst: "", forceEnv: "", provider: "company_os" },
  { name: "worker_first", hasChatBackend: true, forceWorkerDispatch: false, workerFirst: "1", forceEnv: "", provider: "company_os" },
  { name: "worker_first_ollama", hasChatBackend: true, forceWorkerDispatch: false, workerFirst: "1", forceEnv: "", provider: "ollama" },
  { name: "no_chat_backend", hasChatBackend: false, forceWorkerDispatch: false, workerFirst: "", forceEnv: "", provider: "company_os" },
  { name: "no_chat_backend_worker_first", hasChatBackend: false, forceWorkerDispatch: false, workerFirst: "1", forceEnv: "", provider: "company_os" },
  { name: "request_force", hasChatBackend: true, forceWorkerDispatch: true, workerFirst: "", forceEnv: "", provider: "company_os" },
  { name: "env_force", hasChatBackend: true, forceWorkerDispatch: false, workerFirst: "", forceEnv: "1", provider: "company_os" },
  { name: "ollama_no_worker_first", hasChatBackend: true, forceWorkerDispatch: false, workerFirst: "", forceEnv: "", provider: "ollama" },
];

/** The predicates being ported. `normalizePureAnswerRequestPrompt` returns a
 *  string; every other entry returns a boolean. */
const BOOLEAN_PREDICATES = [
  "looksLikeExecutionIntent",
  "looksLikeCodingToolIntentBody",
  "looksLikeCodingToolIntent",
  "looksPurelyConversationalChitChat",
  "looksLikePureAnswerRequest",
  "looksLikeQuickToolIntent",
  "looksLikeSkillsOrCatalogQuestion",
  "looksLikeImplicitWorkspacePointer",
  "looksLikeOperatorCollaborativePlanning",
  "looksLikeOperatorMetaQuestion",
  "looksLikeCapabilityQuestion",
  "looksLikeRepoInfoQuestion",
  "looksLikeTechnicalQuestion",
  "looksLikeActionableWorkTurn",
  "isReceiptOnlyNoToolReport",
  "looksLikeCompanyEmailOperationalIntent",
];
const STRING_PREDICATES = ["normalizePureAnswerRequestPrompt"];

/**
 * Operator messages spanning every branch, plus the near-misses that separate
 * them. Adversarial pairs matter more than volume here: "ok" vs "ok, please fix
 * the bug" is exactly where a hand-port drifts.
 */
const CORPUS = [
  // — chitchat, and things that look like it but are not —
  "hi", "hello", "hey there", "thanks", "thank you", "ok", "okay", "okkk", "yes", "no", "bye",
  "good morning", "good night", "ok, please fix the bug", "thanks — now run the tests",
  "hi!", "  hey  ", "", "   ", "yo",
  // — pure answer requests —
  "say hello in two bullets", "answer in one sentence", "please summarize this",
  "explain recursion", "tell me a joke", "respond with exactly two bullets",
  "hi, please answer briefly", "summarise the idea",
  "explain the file layout", // has a work object → not a pure answer request
  // — execution intent (imperative) —
  "run the tests", "please run cargo build", "fix the failing test", "implement the parser",
  "deploy to staging", "check the logs", "verify the migration applied", "list the routes",
  "refactor this module", "investigate the panic", "delete the stale branch",
  // — execution intent (verb + object, non-imperative) —
  "can you check whether the tests pass", "I need you to verify the build output",
  "could you look into the migration error", "show me the endpoint result",
  "find all the places we call the worker",
  // — coding tool intent body —
  "```rust\nfn main() {}\n```", "look at `src/company_os/mod.rs`", "src/main.rs is broken",
  "the error is in web/company-console/app/lib/auth.ts", "cargo test -p hsm-hashline fails",
  "npm run build is broken", "check Cargo.toml", "package.json has the wrong version",
  "TypeError: undefined is not a function", "there is a failing test in the suite",
  "stack trace shows a panic",
  // — quick tool intent (path-like + read/edit phrasing) —
  "can you read src/lib.rs", "please open `Cargo.toml`", "show me what's in migrations/",
  "what's in package.json", "head src/main.rs", "grep for TODO in src",
  "can you update `src/company_os/mod.rs`", "please change the value in config/app.json",
  "read ./notes.md", "contents of docs/QUICKSTART.md",
  "show me the file", // no path → not quick tool
  // — skills / catalog —
  "what skills does the company have", "list the skills", "show me SKILL.md",
  "which skills are integrated", "can you describe the skill catalog",
  "skills", "tell me about the skills on disk",
  // — implicit workspace pointer —
  "it's in the files", "it's in the repo already", "look in the workspace",
  "the config is on disk", "what files does the company have",
  "which files are in the workspace", "list all the folders in the repo",
  "run it in the files", // starts with run → excluded
  // — collaborative planning —
  "help me plan the week", "what should we focus on", "weekly plan please",
  "plan with me", "anything else we can plan", "priorities for this week",
  "help me plan the week and create a task", // task filing → excluded
  // — operator meta —
  "who are you", "what can you do", "what do you do", "what are you capable of",
  "can you manage the company", "what is company os",
  // — capability questions —
  "can you read files", "do you have access to the repository",
  "are you able to edit the codebase", "do you read internal files",
  "can you read `src/main.rs` please", // concrete execution → not a capability question
  // — repo info —
  "what files are in the repo", "which directories are here",
  "show the workspace tree", "where is the internal config",
  "what skills are in the company",
  // — technical questions —
  "what does the SFT module do?", "how does the execute-worker path work?",
  "why is the routing split into two files?", "explain the Hermes tool loop",
  "walk me through the agent loop", "how does the runtime dispatch a task?",
  "what time is it?", // question, no code object → excluded
  "how are you?", // ditto
  // — unicode, whitespace, length edges —
  "héllo — peux-tu lire src/main.rs", "研究 the repo files", "\tcheck the tests\n",
  "a".repeat(300), "run ".repeat(200), "?".repeat(30),
  "read " + "a/".repeat(60) + "file.ts",
  // — explicit receipt-only requests and operational company email —
  "use only this receipt and do not use tools: the worker said run cargo test",
  "from this exact CI receipt only, without calling any tools, explain the failure",
  "use this receipt only and don't run tools", // near-miss: no supported no-tool phrase
  "Search my inbox for the latest invoice thread",
  "Draft a reply to the customer email about the renewal",
  "What can Company OS do with email?", // capability question, not mailbox work
  "connect Outlook and find today's messages", // setup intent must not become mailbox work
  // — the two traps a Rust port falls into, isolated —
  //
  // `\b` in JS is ASCII-only, so it sees a boundary between "check" and "é"
  // and matches the tool verb. Rust's default `\b` is Unicode-aware, treats "é"
  // as a word character, and does not. Without these the parity test passes
  // while proving nothing about the boundary choice.
  "checké the tests file", "the file is résumé.md", "grepé the repo",
  // JS string length counts UTF-16 code units: three astral chars are length 6,
  // which fails the `length <= 4` chitchat clause. Counting Rust `chars()`
  // gives 3, which passes it. Opposite verdicts from the same input.
  "🙂🙂🙂", "🙂🙂", "🙂".repeat(61),
];

async function sliceOf({ file, from, to }) {
  const source = await readFile(path.join(REPO, file), "utf8");
  const start = source.indexOf(from);
  const end = to === null ? source.length : source.indexOf(to);
  if (start < 0 || end < 0 || end <= start) {
    throw new Error(
      `could not slice ${from} .. ${to} out of ${file} — the definitions moved; ` +
        "update the markers before regenerating",
    );
  }
  return source.slice(start, end);
}

async function main() {
  const tsModule = await import(pathToFileURL(TYPESCRIPT).href);
  const ts = tsModule.default ?? tsModule;
  const slices = await Promise.all(SLICES.map(sliceOf));

  // Type-strip only. No type checking: the goal is to execute the definitions
  // exactly as written, not to re-validate the console's types.
  const js = ts.transpileModule(slices.join("\n\n"), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  }).outputText;

  const dir = await mkdtemp(path.join(tmpdir(), "operator-routing-"));
  const modulePath = path.join(dir, "predicates.mjs");
  await writeFile(modulePath, js, "utf8");
  const predicates = await import(pathToFileURL(modulePath).href);

  const missing = [
    ...BOOLEAN_PREDICATES,
    ...STRING_PREDICATES,
    "buildTurnSignals",
    "isReceiptOnlyNoToolReport",
    "receiptOnlyNoToolGenerationOptions",
    "looksLikeCompanyEmailOperationalIntent",
    "planOperatorTurn",
    "turnPlanToLegacyRoute",
  ].filter((name) => typeof predicates[name] !== "function");
  if (missing.length > 0) {
    throw new Error(`slice did not export: ${missing.join(", ")}`);
  }

  const cases = CORPUS.map((text) => {
    const verdicts = {};
    for (const name of BOOLEAN_PREDICATES) verdicts[name] = predicates[name](text);
    for (const name of STRING_PREDICATES) verdicts[name] = predicates[name](text);
    return { text, verdicts };
  });

  // Signals are a pure function of the text; the lane depends on the text and
  // the request/env shape, so it is recorded once per combination.
  const signalCases = CORPUS.map((text) => ({
    text,
    signals: predicates.buildTurnSignals(text),
  }));

  const planCases = [];
  for (const [comboIndex, combo] of PLAN_COMBOS.entries()) {
    process.env.HSM_OPERATOR_CHAT_WORKER_FIRST = combo.workerFirst;
    process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH = combo.forceEnv;
    for (const [textIndex, text] of CORPUS.entries()) {
      const plan = predicates.planOperatorTurn({
        signals: predicates.buildTurnSignals(text),
        hasChatBackend: combo.hasChatBackend,
        forceWorkerDispatch: combo.forceWorkerDispatch,
        provider: combo.provider,
        model: "runtime_session",
        workerBackend: "hsm_native_worker",
        workMode: "direct_answer",
        contextBudget: {},
        artifactSchema: {},
        cheapGrader: {},
        promotionGate: {},
        harnessCanonicalPreferred: true,
      });
      const legacy = predicates.turnPlanToLegacyRoute(plan);
      planCases.push({
        text_index: textIndex,
        combo_index: comboIndex,
        lane: plan.lane,
        reason: plan.reason,
        operator_intent: plan.operator_intent,
        stream_mode: plan.stream_mode,
        route_debug: plan.route_debug,
        route_worker: legacy.routeWorker,
        execution_intent: legacy.executionIntent,
        coding_intent: legacy.codingIntent,
        quick_tool_intent: legacy.quickToolIntent,
      });
    }
  }
  delete process.env.HSM_OPERATOR_CHAT_WORKER_FIRST;
  delete process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH;

  const fixture = {
    // Regenerate with: node scripts/operator-routing-parity-fixture.mjs
    source: SLICES.map((slice) => slice.file),
    boolean_predicates: BOOLEAN_PREDICATES,
    string_predicates: STRING_PREDICATES,
    cases,
    signal_cases: signalCases,
    plan_combos: PLAN_COMBOS,
    plan_cases: planCases,
  };
  await writeFile(FIXTURE, `${JSON.stringify(fixture, null, 2)}\n`, "utf8");

  const trueCounts = BOOLEAN_PREDICATES.map((name) => {
    const hits = cases.filter((entry) => entry.verdicts[name]).length;
    return `  ${String(hits).padStart(3)}/${cases.length}  ${name}`;
  });
  console.log(`operator-routing parity fixture: ${cases.length} cases`);
  console.log(trueCounts.join("\n"));

  const laneCounts = new Map();
  for (const plan of planCases) {
    laneCounts.set(plan.route_debug, (laneCounts.get(plan.route_debug) ?? 0) + 1);
  }
  console.log(`\nturn plans: ${planCases.length} (${CORPUS.length} texts × ${PLAN_COMBOS.length} combos)`);
  for (const [routeDebug, count] of [...laneCounts].sort((a, b) => b[1] - a[1])) {
    console.log(`  ${String(count).padStart(4)}  ${routeDebug}`);
  }
  console.log(`\nwritten to ${path.relative(REPO, FIXTURE)}`);
}

main().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
