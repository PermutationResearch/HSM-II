# Shared project references in the HSM agent

Use this option for a group of workers that may all read the same reviewed excerpt.
The headless OpenAI-compatible Chat path accepts `--project-reference FILE`.
It reads a nonempty regular UTF-8 file of at most 8192 bytes, rejects symlinks
at the file and refuses isolated jobs. Review any output from `code-agent knowledge
/guide/example` locally before selecting a passage. The CLI sends the supplied
text verbatim inside JSON quoting. It does not scan arbitrary files for secrets.

Keep the existing verified host-model binding, provider configuration and
access permissions. Supply each worker a unique session ID and a distinct task.
For example, from the same project directory, after selecting the excerpt and
configuring the normal host environment, run the following for each worker.

```sh
hsm_agent --provider-base-url "$PROVIDER_BASE_URL" --model "$MODEL" \
  --api-key-env HSM_PROVIDER_KEY --session-id "$WORKER_SESSION" \
  --project-reference "$REVIEWED_EXCERPT" --prompt "$TASK"
```

Add `--project-cache-key` only for a provider that accepts `prompt_cache_key`.
This sends an opaque hint derived from the working directory, host binding
provider and attestation, key variable name, endpoint, wire format, model,
reasoning settings, instructions, tool definitions and reference. It never
includes key contents. Use separate host attestations or key variable names
for different accounts. The provider controls actual reuse.

The [HTTP adapter](../hsm-agent-provider-http/src/project_prefix.rs) adds the
quoted passage as user data before the first task. A retry of that same request
uses the same prefix. Tool continuations and existing histories are left alone.
No answer is replayed. A model may repeat the reference in its output.
Headless replay, local HTTP, Anthropic and ACP sessions do not gain implicit
access. Embedders using the OpenAI Chat or Responses adapter can set the
configuration's `project_prefix` to a reviewed `ProjectPrefix` directly.

Use independent worker processes for measurement. Compare first requests
including the first cold worker. Keep the selected content, system prompt,
model and tool definitions fixed. Move the task before the passage for the
control. Keep same-process warm-up requests out of both samples. Report
provider cache reads separately from cost estimates and wall-clock duration.
