"""Stage HEAD + only this session's hunks for shared-modified files.

Other sessions have uncommitted edits in the same files. Working tree is left
untouched; the index gets HEAD content plus the listed replacements.
"""
import subprocess, sys
def head(path): return subprocess.run(["git","show",f"HEAD:{path}"],capture_output=True,text=True,check=True).stdout
def stage(path, content):
    blob = subprocess.run(["git","hash-object","-w","--stdin"],input=content,capture_output=True,text=True,check=True).stdout.strip()
    subprocess.run(["git","update-index","--add","--cacheinfo",f"100644,{blob},{path}"],check=True)
    print("staged (partial):", path)
def apply(path, edits):
    s = head(path)
    for old, new in edits:
        if old not in s: raise SystemExit(f"{path}: anchor not found: {old[:60]!r}")
        s = s.replace(old, new, 1)
    stage(path, s)

apply("src/company_os/mod.rs", [
    ("pub(crate) mod company_memory_hybrid;", "pub mod company_memory_hybrid; // pub: used by src/bin/hsm_memory_embed_backfill.rs"),
    ("pub(crate) mod memory_retrieval;", "pub mod memory_retrieval; // pub: used by src/bin/hsm_memory_embed_backfill.rs"),
    ("pub mod run_execution_events;", "pub mod live_scoring;\npub mod otel_projection;\npub mod run_execution_events;"),
])
apply("src/bin/hsm_console.rs", [(
    "        unattended_workers.retain(hyper_stigmergy::company_os::work_wake::start_wake_listener(\n            pool.clone(),\n        ));\n",
    "        unattended_workers.retain(hyper_stigmergy::company_os::work_wake::start_wake_listener(\n            pool.clone(),\n        ));\n"
    "        // Ledger -> OpenTelemetry span projection (HSM_OTEL_LEDGER_PROJECTION=1).\n"
    "        // Detached on purpose: it is a lossy view over the ledger and its\n"
    "        // failure must never hold up or restart the governed runtime.\n"
    "        if hyper_stigmergy::company_os::otel_projection::start_ledger_projection(pool.clone())\n"
    "            .is_some()\n"
    "        {\n"
    "            tracing::info!(\"Company OS ledger span projection started (OTLP)\");\n"
    "        }\n"
    "        // Continuous scoring of finished runs (HSM_LIVE_SCORING=1): three\n"
    "        // deterministic signals recorded as quality verdicts bound to the\n"
    "        // company's current eval-pack dataset. Evidence only; promotes nothing.\n"
    "        if hyper_stigmergy::company_os::live_scoring::start_live_scoring(pool.clone()).is_some() {\n"
    "            tracing::info!(\"Company OS live scoring started\");\n"
    "        }\n")])
apply("docker-compose.company-os.yml", [(
    "      HSM_COMPANY_LLM_MAX_CONCURRENT: ${HSM_COMPANY_LLM_MAX_CONCURRENT:-4}\n",
    "      HSM_COMPANY_LLM_MAX_CONCURRENT: ${HSM_COMPANY_LLM_MAX_CONCURRENT:-4}\n"
    "      # Ledger -> OpenTelemetry span projection. Off unless the observability\n"
    "      # overlay (docker-compose.observability.yml) is up AND the image was built\n"
    "      # with the `otlp-telemetry` feature; otherwise the server logs a warning\n"
    "      # and runs normally.\n"
    "      HSM_OTEL_LEDGER_PROJECTION: ${HSM_OTEL_LEDGER_PROJECTION:-0}\n"
    "      HSM_OTEL_EXPORTER_OTLP_ENDPOINT: ${HSM_OTEL_EXPORTER_OTLP_ENDPOINT:-http://data-prepper:21890}\n"
    "      HSM_OTEL_SERVICE_NAME: ${HSM_OTEL_SERVICE_NAME:-company-os}\n")])
apply(".env.example", [(
    "OTEL_SERVICE_NAME=hsm-ii\n",
    "OTEL_SERVICE_NAME=hsm-ii\n\n"
    "# Company OS ledger -> OpenTelemetry span projection (OpenSearch Agent Traces).\n"
    "# Requires a binary built with `--features otlp-telemetry` and the overlay in\n"
    "# docker-compose.observability.yml. Spans carry gen_ai.* attributes only; raw\n"
    "# prompts, tool inputs and outputs are never exported.\n"
    "# HSM_OTEL_LEDGER_PROJECTION=1\n"
    "# HSM_OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:21890\n"
    "# HSM_OTEL_SERVICE_NAME=company-os\n"
    "# HSM_OTEL_LEDGER_PROJECTION_INTERVAL_SECS=15\n"
    "# HSM_OTEL_LEDGER_PROJECTION_LOOKBACK_SECS=3600\n")])
apply("infrastructure/docker/Dockerfile", [(
    "    CARGO_BUILD_JOBS=1 cargo build --locked --release --bin hsm_console \\\n",
    "    CARGO_BUILD_JOBS=1 cargo build --locked --release --bin hsm_console --features otlp-telemetry \\\n")])
