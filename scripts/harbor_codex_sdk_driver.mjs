import { Codex } from "/opt/codex-sdk/node_modules/@openai/codex-sdk/dist/index.js";

const instruction = process.argv[2];
if (!instruction) {
  throw new Error("Codex SDK driver requires the task instruction as its first argument");
}

const codex = new Codex({
  baseUrl: process.env.OPENAI_BASE_URL,
  env: process.env,
});
const thread = codex.startThread({
  model: process.env.HARBOR_CODEX_MODEL,
  workingDirectory: process.cwd(),
  skipGitRepoCheck: true,
  // The task instruction and world tools are untrusted. Keep execution in the
  // task workspace; side effects need the host's explicit approval path.
  sandboxMode: "workspace-write",
  approvalPolicy: "on-request",
  webSearchMode: "disabled",
});
const { events } = await thread.runStreamed(instruction);
for await (const event of events) {
  process.stdout.write(`${JSON.stringify(event)}\n`);
}
