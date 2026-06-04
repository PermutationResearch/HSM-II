# company_os_native

Library-first crate: re-exports `hyper_stigmergy::company_os::native_api` and, with
`--features nif`, builds a small Rustler bridge for BEAM.

## Build (default — no Elixir)

```bash
bash scripts/cargo-reliable.sh check -p company_os_native
```

## Build with Rustler NIFs

```bash
bash scripts/cargo-reliable.sh check -p company_os_native --features nif
```

The NIF surface intentionally stays small:

- `grade_artifact/2` — dirty CPU NIF, returns a JSON binary grade envelope.
- `dynamic_workflow_plan/2` — pure planning helper, returns a JSON binary.
- `open_region/1` — returns an opaque `ResourceArc` region handle.
- `region_info/1` / `cancel_region/1` — inspect or cancel that resource handle.
- `snapshot_envelope/1` — deterministic snapshot hash/version helper.
- `runtime_status/0` / `gepa_status/0` — optional lane status.
- `run_skill/2` — validates input and returns a typed unavailable envelope until a
  BEAM-owned `ConsoleState` resource and Tokio runtime are wired.

See `docs/company-os/rustler-nif-surface-and-beam-decision.md` for the full API contract.
