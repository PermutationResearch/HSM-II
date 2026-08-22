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
HSM_ACP_VERIFIED_SCOPES=company_os:tasks
HSM_ACP_VERIFIED_HOST_MODEL_BINDING=<JSON hsm.company_os.host_model_binding.v1>
~~~

Bearer tokens are never passed to the ACP process. Provider credentials are
read only from the environment variable named by --api-key-env.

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
cargo run -p hsm-agent-cli --bin hsm_acp -- \
  --provider-base-url http://127.0.0.1:8080/v1 \
  --journal-path /path/to/acp-provider.jsonl \
  --api-key-env HSM_PROVIDER_API_KEY
~~~

The process reads one JSON-RPC object per line from stdin. It supports
initialize, session/new, session/prompt, session/cancel, and session/update
assistant chunks. Prompt execution uses RuntimeSurface::ProtocolAdapter, the
same runtime lifecycle used by other surfaces, with a bounded 1 MiB input
frame and durable provider idempotency evidence.

The ACP core is also available as hsm_agent_cli::acp::AcpAgent for hosts that
already own transport and principal admission.
