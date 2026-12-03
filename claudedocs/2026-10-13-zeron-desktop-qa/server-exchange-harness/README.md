# Desktop worker exchange isolated verification — October 13, 2026

**Result: all 4 production route tests passed against real PostgreSQL authority and migrations. The missing-route regression was proven red first.**

The full root Cargo test command was stopped by its existing disk watchdog before tests ran. This small harness uses the production `src/company_os/human_access/desktop_agent.rs` through `#[path]`, including its original four SQLx tests without alteration. Thirteen shared helpers were extracted unchanged from production source. `source-manifest.json` records their function names, source paths and SHA-256 hashes; `migration-manifest.json` records all migration inputs.

The harness supplies a minimal `ConsoleState` containing a real PgPool and only the exchange route. It executes the actual device signature/nonce verifier, protected SQL issuer, tenant context and governance receipt INSERT. No authority decision, database function, signature, nonce or receipt is mocked. Tests create isolated SQLx databases using the local administration connection; they do not apply migrations to the running company's database.

## Results

- RED: omitted only the exchange router entry. The issuance regression failed with HTTP 404 versus expected 200. See `red-test.log`.
- GREEN: restored the exchange route; 4 passed, 0 failed, in 9.32 s. See `green-test.log`.
- Issuance/renewal test used the restricted `hsm_company_runtime` role, confirmed a discovered company-agent identity and tasks-only delegation, reused the device worker and preserved an existing CLI access/refresh pair.
- Refusal tests confirmed member and revoked-device rejection with durable receipts, rejected a signature for the human-read exchange path and client authority fields, and rejected a replayed device proof without issuing another token.
- The first sandbox invocation could not connect to localhost (EPERM); a permitted local invocation ran the actual tests. An initial GREEN attempt passed 3 and failed 1 due to a test fixture omitting required revocation timestamp/reason fields. Correcting that fixture produced the final 4/4 pass; the production handler needed no correction.
- Scoped rustfmt and SQLx bind-arity checks passed (113 decidable call sites).

## Reproduce

With the cached dependency artifacts still available at `/tmp/zeron-fix-build/debug/deps`:

```sh
python3 /tmp/zeron-desktop-agent-harness/generate.py
python3 /tmp/zeron-desktop-agent-harness/build.py green
DATABASE_URL=postgres://cno@127.0.0.1:5432/postgres \
  /tmp/zeron-desktop-agent-harness/green-tests desktop_agent_exchange --nocapture
```

The archived generator, compiler script, generated sources and dependency artifact manifest are included beside this report. Compilation used Rust 1.97.0 directly and reused existing rlibs; no dependency copy or root Cargo build was required.

## Limits

This proves the exact endpoint and its SQL authority path under an isolated Axum route. It does not certify the complete Company OS router/middleware, transport bearer gate, running desktop, Console browser flow, successful provider execution, live SVG/OpenUI, or the full root library build/test suite. Those remain separate integration checks.
