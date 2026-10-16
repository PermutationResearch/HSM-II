# ACP Server Mode

hsm_acp is the editor-facing Agent Client Protocol adapter. It keeps one
Company OS runtime session per ACP session and emits JSON-RPC line frames on
stdout.

## Authority

The adapter is fail-closed. session/new, session/prompt, and
session/cancel require the host-provided company_os:tasks scope. The
client cannot add scopes or supply a principal. The launching Company OS host
must verify the principal token before setting:

~~~text
HSM_ACP_VERIFIED_COMPANY_ID=<company UUID>
HSM_ACP_VERIFIED_PRINCIPAL=<principal slug>
HSM_ACP_VERIFIED_SCOPES=company_os:tasks[,company_os:tools]
HSM_ACP_VERIFIED_HOST_MODEL_BINDING=<JSON hsm.company_os.host_model_binding.v1>
~~~

Bearer tokens are never passed to the ACP process. Provider credentials are
read only from the environment variable named by --api-key-env.

`company_os:tasks` admits the interactive session. The optional governed MCP
tool bridge additionally requires `company_os:tools`; task scope alone never
activates tools. Company OS remains responsible for the more specific
per-tool, workspace, and effect admission at the broker boundary.

The repository launcher (`scripts/company-os-acp`) resolves only provider URL,
credential, and journal settings from the process environment or repository
`.env`. The authenticated host must provide the complete
`HSM_ACP_VERIFIED_HOST_MODEL_BINDING` ephemerally; it is never loaded from
`.env`. Its effective model is authoritative. `HSM_ACP_MODEL` and
`HSM_ACP_VERIFIED_MODEL`, when present, are consistency assertions only.

When desktop authorization is missing, the adapter still completes the safe
ACP handshake so the viewport can show its authorization panel. It denies
`session/new`, prompts, cancellation, and governed work until an authenticated
host supplies the complete verified handoff. A partial handoff is rejected at
startup.

## Launch

~~~bash
cargo run -p hyper-stigmergy --bin hsm_acp -- \
  --provider-base-url http://127.0.0.1:8080/v1 \
  --journal-path /path/to/acp-provider.jsonl \
  --api-key-env HSM_PROVIDER_API_KEY
~~~

The production `hsm_acp` binary lives in the root crate so it can own Company
OS ledger authority: with a verified `HSM_ACP_VERIFIED_*` handoff it constructs
the canonical PostgreSQL refusal recorder (connecting with migrations disabled)
and refuses to start when the ledger lane URLs are absent — an authenticated
session may not run with silently unrecorded refusals. Without a handoff it
runs deny-all with no recorder. Refusal receipt writes are best-effort evidence
detached from the JSON-RPC response path; a slow or failing ledger never delays
or changes a refusal.

The process reads one JSON-RPC object per line from stdin. It supports
initialize, session/new, session/prompt, session/cancel, and session/update
assistant chunks. Prompt execution uses RuntimeSurface::ProtocolAdapter, the
same runtime lifecycle used by other surfaces, with a bounded 1 MiB input
frame and durable provider idempotency evidence.

The standalone binary does not accept a checkpoint-store path and advertises
`loadSession: false`. Workspace checkpoints are Company OS authority, not ACP
process state. An embedding Company OS host may enable the sans-IO
`session/load` action only after it supplies an admitted resume authority. The
stdio adapter refuses to combine resumable sessions with governed MCP tools
until that host supplies effect checkpoints; provider transcript continuity is
not proof that a business effect is exactly once.

The optional provider journal is transport/idempotency evidence only. Company
OS tool receipts, principal/capability admission, effect settlement, and
promotion authority remain in the Company OS broker and ledger.

An ACP server holds an exclusive lock on its journal for its whole lifetime.
It refuses to start, naming the path, when another process already holds
that journal; it never waits. A host that runs ACP sessions concurrently in
separate processes must give each process its own `--journal-path`. The
repository launcher defaults to one journal per launch under
`$HSM_ACP_STATE_HOME/company-os-desktop/provider-evidence/`, and the provider
broker already keys its journal by run id. The one-shot headless CLI still
waits for the lock, because its holder releases it when its turn ends.

The ACP core is also available as hsm_agent_cli::acp::AcpAgent for hosts that
already own transport and principal admission.
