# Project reference in the OMP composer

[project-prefix.js](project-prefix.js) is a local OMP extension for an interactive OMP session, including OMP running inside Tern. It uses the OMP 19.8 extension API. A session that loads the extension can send an ordinary first message from the composer. There is no slash command to repeat. The extension does not modify Tern, global OMP settings or existing sessions.

## Optimize a new chat

For a new session with the installed composer extension or Blood adapter, set `BLOOD_OMP_OPTIMIZE=1` in that process. For example, launch `BLOOD_OMP_OPTIMIZE=1 omp` inside Tern. With Blood Web already configured, use `BLOOD_OMP_OPTIMIZE=1 BLOOD_INFERENCE_CACHE=project blood-agent chat "$PWD" --engine omp`. Leave the flag unset for the existing behavior. The feature does not edit account settings or replay answers.

- The default `BLOOD_OMP_TOOL_POLICY=auto` selects function definitions for the typed task. It keeps previous tool calls and forced choices valid. Unknown tasks retain the registry. Use `off` to keep every schema or `only:read,grep` for a fixed subset of available functions. Agent permissions and the MCP configuration still govern what can execute. This reduces the provider payload. It does not defer MCP server startup.
- Only recognized shipped policy paragraphs are shortened. Other project instructions and the user's task stay intact.
- Each reviewed first task keeps the same prefix through its matching tool calls. The next independent worker must supply the same approved project reference. The adapter does not store a transcript or automatically authorize future tasks.
- Adjacent, identical quoted route and excerpt pairs are coalesced. A different route, a changed excerpt, or an intervening instruction or tool result keeps the entries separate.

The optimization applies to OpenAI-compatible Chat and Responses payloads on the main agent. Linked provider conversations are left alone. OMP can derive a routing hint for a reviewed reference when the provider has no existing hint. Choose an endpoint that accepts `prompt_cache_key`. Blood passes the project key supplied by HSM after its model, endpoint and workspace checks. Do not use a session-specific working directory as a shared project identity.

## Activate for one launch

Use a trusted project and a reviewed, nonempty UTF-8 excerpt of up to 8192 bytes in a regular file. For Blood Web use the exact reviewed text returned by the selected route. This extension sends the supplied text verbatim, quoted as untrusted data. It does not scan the text for secrets. The route identifies the passage and does not authorize a network fetch.

Set these variables for the OMP process only. Use absolute paths.

| Variable              | Value                                                                               |
| --------------------- | ----------------------------------------------------------------------------------- |
| HSM_PROJECT_ROOT      | Project directory matching OMP's session cwd                                        |
| HSM_PROJECT_REFERENCE | File containing only the reviewed excerpt                                           |
| HSM_PROJECT_ROUTE     | Passage label such as /guide/test                                                   |
| HSM_PROJECT_MODEL     | Exact provider/id from OMP                                                          |
| HSM_PROJECT_ENDPOINT  | Exact model base URL, HTTPS or loopback HTTP without credentials, query or fragment |
| HSM_PROJECT_CACHE_KEY | Optional HSM routing hint for an endpoint known to accept prompt_cache_key          |
| HSM_PROJECT_ORDER     | Defaults to reference-first. The task-first option is for paired baseline tests.    |

For example, with a disposable profile already configured for a local fixture provider, from the trusted fixture project directory run this in a Tern tab.

```sh
HSM_PROJECT_ROOT="$PWD" \
HSM_PROJECT_REFERENCE=/absolute/path/to/reviewed.txt \
HSM_PROJECT_ROUTE=/guide/test \
HSM_PROJECT_MODEL=fixture/unit-test \
HSM_PROJECT_ENDPOINT=http://127.0.0.1:9876/v1 \
omp --trusted-extension /absolute/path/to/project-prefix.js --model fixture/unit-test
```

The trusted extension flag replaces extension discovery for that launch. In a trusted profile where the other extensions should also run, use the ordinary `--extension` flag instead. Neither flag isolates shell commands or arbitrary project configuration. Review project extensions, tools, and MCP configuration before launch. Omit the extension on the next launch to turn it off.

## Routing and scope

For an explicit routing hint pass the exact `hsm-` value followed by 40 lowercase hex digits from the trusted host for this project, account, model, provider, tool set and reference. Never use an account secret. The extension writes the field in the final request payload, replacing the session key for this request only. With optimization off and no explicit key, the extension leaves native routing unchanged. A separate downstream gateway may still strip the field. The extension cannot configure that gateway or guarantee provider reuse.

The extension captures the file contents once at load. Start another session after reviewing changes. In the default mode it only rewrites an initial main-agent OpenAI Chat or Responses request matching the project, endpoint, model and typed prompt. It inserts a separate user message after system and developer messages. It never writes the passage into the local transcript. Prior turns, tool continuations, linked Responses histories and subagents are left alone. This is an initial-call optimization, so a later request rebuilding history from the transcript does not automatically receive the passage.

Run `node --test tools/knowledge/omp/project-prefix.test.mjs` from the port directory for offline handler checks. They use no account, profile or provider service.

## Blood Agent with the OMP engine

For Blood Agent's `--engine omp`, the reviewed passage precedes the task in a single user message. OMP can prepend a date and a working directory that varies by session. The [adapter](blood-omp.mjs) places the reviewed reference before this reminder in a separate user message, preserving the reminder, task and original history. A request without a recognized reminder keeps its shape. This works without a routing hint. For an optional `prompt_cache_key`, the provider must support the field and the host must supply both the model and the endpoint.

Use the installed `.blood-knowledge/omp/blood-omp` script as `OMP_BIN` with `BLOOD_OMP_LAUNCHER` pointing to the normal OMP executable. The script uses the same Node binary as the installer. This adapter requires Node 24.22 or later on a trusted PATH. Keep the adapter and all its JS modules in the same trusted directory. Set `BLOOD_OMP_LAUNCHER` to the absolute path of the normal guarded OMP executable. Set `BLOOD_OMP_MODEL` and `BLOOD_OMP_ENDPOINT` to the same exact model and endpoint configured in Blood. For example, in a trusted fixture workspace with a local knowledge server, the following command uses the opaque hint already supplied by HSM in `HSM_PROJECT_CACHE_KEY`.

```sh
BLOOD_OMP_OPTIMIZE=1 OMP_BIN=/absolute/path/to/.blood-knowledge/omp/blood-omp \
BLOOD_OMP_LAUNCHER=/absolute/path/to/guarded/omp \
BLOOD_OMP_MODEL=studio/fixture BLOOD_OMP_ENDPOINT=http://127.0.0.1:9876/v1 \
HSM_PROJECT_MODEL=studio/fixture HSM_PROJECT_ENDPOINT=http://127.0.0.1:9876/v1 \
HSM_PROJECT_ROOT="$PWD" BLOOD_INFERENCE_CACHE=project \
code-agent chat "$PWD" --engine omp --model studio/fixture --url http://127.0.0.1:9876/v1
```

Use `/knowledge pin /guide/test` to review the next turn's passage or `/knowledge unpin` to cancel. The host must also supply the local Blood Web capability to Blood Agent. Blood verifies the root, model and endpoint and removes the capability and project variables before calling the adapter. When invoked with a fresh Blood project request, the adapter replaces the broad CLI hint with an exact request binding for [blood-key.js](blood-key.js). It retains `--no-extensions` and supplies only the absolute trusted module path. The hook rechecks the resolved provider, model, endpoint, session directory and typed message before applying the hint. It does not rewrite the passage. With optimization off, other Blood turns do not enable the hook. A malformed keyed Blood invocation fails before launching OMP.

Offline tests from this folder use the following commands. The second command runs the actual guarded OMP binary with a generated profile, no MCP servers, a local test endpoint and synthetic usage. Ancillary OMP requests are counted separately.

```sh
node --test *.test.mjs
node guarded-loopback.mjs /absolute/path/to/guarded/omp
```

## Installed interactive command

With the helper installed under `~/.local/bin`, a user extension in
`~/.omp/agent/extensions/hsm-project-prefix.ts` can re-export the default
export from the absolute path to `.blood-knowledge/omp/composer.js`.
Registration is explicit and separate from the helper installer. Open a
new OMP session with extension discovery enabled. Existing chats keep
their original context.

1. Start `blood-knowledge serve` for the chosen project and reviewed pages.
2. Pass the printed `BLOOD_KNOWLEDGE_URL` only to the new OMP or Blood Agent process for this project. Keep the local server running.
3. In a fresh composer use `/knowledge pin /guide/example`, substituting a route from that server. Check the passage and selected model before sending. Tern can truncate the preview. Read the full page with `blood-knowledge read --route /guide/example` before confirming if needed. In Blood, review the preview before submitting a task. Use `/knowledge unpin` to cancel.
4. Write the coding task normally. OMP applies the selection to the first request and, when optimized, its tool continuations. Blood's OMP engine keeps it in the session. Blood rechecks the passage at send time. For matching excerpts, choose plain UTF-8 text up to 8192 bytes and set `BLOOD_KNOWLEDGE_BYTES=8192` for Blood.

The URL grants read access to the selected local pages. Keep it out of
prompts, logs and shell startup files. No provider routing hint is needed
to reuse a common prefix. Cache hits and billed rates depend on the provider.
