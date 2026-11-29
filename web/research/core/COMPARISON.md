# Embed model comparison

`research-core/comparison` has no runtime dependencies. The host chooses the models and supplies the question and context; the module does not retrieve sources, store conversations, send data anywhere on its own, or provide tools to models. Each supplied model call decides where its input is sent.

```js
import { compareModels } from 'research-core/comparison';

const comparison = await compareModels({
  question: 'What does this evidence suggest?',
  context: 'The source material the user chose to share.',
  models: [
    { id: 'first', call: firstModelCall },
    { id: 'second', call: secondModelCall },
  ],
  onResult: result => console.log(result),
});
```

Each `call` receives `{ messages, tools: [] }` and `{ signal }`, and returns an object with a text `content` field. Two or three distinct IDs are required. Results retain input order; `onResult` runs as each finishes. A failed model has `status: 'error'`; other answers remain available. An abort rejects the comparison. The host owns persistence and presentation and must identify the answers as unverified model output. Source citations and numerical claims are not validated by this module. Do not send private source material to a provider without the user's selection and an appropriate disclosure.

## Research Chat and Hearth

In Research Chat, select a primary provider and a different provider in **Compare**. Submit a question, optionally with a PDF. Each selected provider receives the question and extracted PDF text. The first provider also receives both opinions to synthesize their agreement, disagreement and missing evidence. These are model opinions, not independently verified research. The comparison does not fetch sources, and unsupported numeric claims are removed. A completed comparison is saved in the conversation with an evidence handle.

For a local Ollama model alongside the signed-in Codex CLI, start Ollama and launch the workspace with the model name configured, for example:

```sh
RESEARCH_OLLAMA_MODEL=qwen2.5:1.5b node web/market-desk/research/local-workspace-server.mjs
```

Open the private URL printed by the process. Select Codex as the primary provider and Ollama in **Compare**. The model must already be installed in Ollama; the workspace does not download it. This command does not start or configure Sentinel.

The Hearth research MCP server exposes `compare_model_perspectives` when started normally. Supply `question`, two or three distinct provider IDs in `providers`, and optionally `context` and `inspect`. The service returns individual opinions and a synthesis. The caller owns its result and persistence. Codex and Claude use their local CLI sessions; the API providers use the settings described in `providers.mjs`. Provider availability is configuration, not a live health check.

Hearth's current primary control plane does not have a general MCP client. The separate `feat/research-mcp-client` prototype has a narrow research bridge with approval, but it has not been integrated into the primary checkout and does not expose model comparison. It uses a long-lived bearer configuration; Hearth's current architecture calls for scoped, expiring grants and spending controls. This server can be called by a compatible external MCP client, but those facts do not establish a qualified built-in Hearth integration.

To offer optional Sentinel inspection of supplied PDF text or Hearth context, set `RESEARCH_SENTINEL_URL` and `RESEARCH_SENTINEL_API_KEY` in the host process. Select **Inspect PDF with Sentinel** in Research Chat, or pass `inspect: true` to Hearth. Sentinel receives that text and records an observe-mode decision. If it is unavailable or cannot confirm observe mode, the comparison reports that explicitly and continues. Its result is advisory and does not certify the text as safe. `research-core/sentinel` exports the dependency-free `createSentinelInspector` for other hosts.

The optional **Sentinel subject** field, or Hearth's `reputationSubject` argument, looks up an explicitly supplied stable agent or tool identity. For example, `tool:publisher:name:version` distinguishes versions. Sentinel receives the subject and may charge for a read. The display keeps the native −100 to 100 score, evidence maturity and confidence separate; the result is not a verdict on model answers. An unavailable or invalid response is reported as unavailable. Other hosts can use `createSentinelReputation` from `research-core/sentinel`.

Neither this integration nor an available local model establishes encrypted inference. Verify each configured provider's data handling before sending sensitive content.
