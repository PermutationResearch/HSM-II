# Belief Audit

A small, embeddable Rust evidence ledger. The same synchronous library powers
its native CLI and optional HTTP adapter. No agent runtime, async executor,
background thread, Python installation, or Company OS process is required.
Packaging follows the native executable/library split of [fx](https://github.com/vercel-labs/fx).

## Build

This directory has an independent Cargo workspace and lockfile. It does not
resolve or compile the Company OS monolith.

```sh
# Default: self-contained native CLI, including SQLite.
cargo build --release --manifest-path services/belief-audit/Cargo.toml

# Include the optional HTTP adapter.
cargo build --release --manifest-path services/belief-audit/Cargo.toml --features http

# Decode raw history locally; add integrations for accounts, speech, and model APIs.
cargo build --release --manifest-path services/belief-audit/Cargo.toml --features ingest
cargo build --release --manifest-path services/belief-audit/Cargo.toml --features integrations

# Smallest host-linked variant: use an existing SQLite library.
cargo build --release --manifest-path services/belief-audit/Cargo.toml --no-default-features
```

The release profile uses size optimization, thin LTO, stripped symbols, and
abort-on-panic. Default dependencies are SQLite, Serde/JSON, SHA-256, and a
minimal Chrono build; HTTP adds only httparse. Optional `ingest` adds mailparse;
`integrations` includes ingest and adds base64. No CLI or web framework is used.
The default `bundled` feature compiles SQLite into the binary. Disabling it
requires a compatible SQLite shared library and reduces the executable size.

In this shared checkout, run compilation through `scripts/build-queue.sh run --`
so builds take turns. A caller can choose `CARGO_TARGET_DIR` independently.
The commands above otherwise write to this directory's ignored `target/`.

## Embed

Add a path dependency to the host application:

```toml
[dependencies]
belief-audit = { path = "path/to/services/belief-audit" }
# Set default-features = false to reuse a host-provided SQLite library.
```

```rust
use belief_audit::{Ledger, Scope, timestamp_now};

fn main() -> belief_audit::Result<()> {
    let mut ledger = Ledger::open("/path/to/history.sqlite3")?;
    let scope = Scope {
        company_id: "founder".into(), workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(), customer_id: "acme".into(),
    };
    let beliefs = ledger.read(&scope, &timestamp_now())?;
    println!("{beliefs}");
    Ok(())
}
```

`import_history`, `import_commercial`, `read`, `export_records`,
`restore_records`, and streaming `visit_records` are the public storage API.
Use one connection per embedding thread. The host owns paths, lifecycle, and
commercial-import authorization. The default library reads no environment
variables, starts no threads or processes, and makes no network calls. Optional
integration adapters use explicit credentials, synchronous curl/Whisper processes,
and caller-selected endpoints; embedding hosts can inject their own transport. See
[`examples/embed.rs`](examples/embed.rs) for a complete typed import.
This is a Rust embedding API; JavaScript, C, and WASM bindings are not included.

## CLI

Set `BIN` to your built executable, then:

```sh
BIN=services/belief-audit/target/release/belief-audit
"$BIN" import --file services/belief-audit/examples/history.json
"$BIN" read --company-id founder --workflow-id reconciliation \
  --workflow-version v1 --customer-id acme --as-of RFC3339_CUTOFF
"$BIN" export --file /path/to/new-backup.json
"$BIN" --db /path/to/recovered.sqlite3 restore --file /path/to/new-backup.json
```

Choose a cutoff at or after the receipt recording times printed by import,
and not in the future. Both business occurrence and recording time must be
within it. Importing an October call today cannot rewrite an October belief.
The CLI default is `$XDG_DATA_HOME/belief-audit/ledger.sqlite3`, or
`~/.local/share/belief-audit/ledger.sqlite3`. `--db PATH` precedes the command.
It retains the earlier durable path outside disposable checkouts.
`--file -` reads stdin; JSON results go to stdout, errors to stderr.
`--help` and `--version` open no database.

Scope IDs are arbitrary nonempty strings. Imports accept normalized JSON
exports, with the four scope fields and `items`, as in
[`examples/history.json`](examples/history.json). Source labels: sales calls,
email, CRM notes, Stripe, support tickets, churn notes, X replies.

With `--features ingest`, `ingest` decodes text, JSON/JSONL, CSV, email and mbox,
retains the original decoded text, and extracts exact quoted statements using
conservative rules. With `--features integrations`, account profiles can verify
and sync customer-scoped Gmail, HubSpot and Stripe history; calls can be
transcribed using local whisper.cpp or an explicit compatible API. An optional
chat-completions extractor proposes source-grounded statements. Neither extractor
can turn praise or a textual payment claim into a verified commitment. See
[INGESTION.md](INGESTION.md) for runnable commands, profile schemas, Gmail OAuth,
source lineage, and complete recovery archives. Account and remote-model paths
have fixture coverage; no live customer credentials were exercised. A real local
Whisper run on eight seconds of synthetic speech succeeded.

## Evidence and replay

The five dimensions are problem, urgency, budget owner, alternative, and
willingness to pay. Each hypothesis is Known, Assumed, or Contradicted and cites
its supporting and opposing receipt IDs. Missing dimensions remain Assumed.

| Signal                                 | Classification   | Hypothesis support                          |
| -------------------------------------- | ---------------- | ------------------------------------------- |
| `compliment`                           | Compliment       | Assumption only                             |
| `statement`                            | Statement        | Assumption or opposing statement            |
| `second_call_booked`                   | Commitment       | Engagement; no payment or urgency authority |
| `dated_next_step`                      | Commitment       | Direct urgency evidence                     |
| `budget_owner_introduced`              | Commitment       | Direct budget-owner evidence                |
| `problem_observed`                     | Statement        | Direct problem evidence                     |
| `alternative_in_use`                   | Statement        | Direct alternative evidence                 |
| `explicit_rejection`, `renewal_lapsed` | Counter-evidence | Opposing receipt                            |

Structured signals are operator attestations, not independent verification.
Words such as “paid” in a quote cannot promote it into a payment receipt.
Known is specific to the exact hypothesis, customer, workflow, and version;
it does not establish market-wide demand. Contradicted requires receipts on
both sides of the same hypothesis. Different claim strings stay separate.
Dimension state is Contradicted if any claim is contradicted, Known only if
all its claims are Known, otherwise Assumed.

Commercial receipts use `commercial-import --file JSON` through the CLI or
the separately authorized library method. Items contain `source_id`,
`evidence_ref`, `occurred_at`, `kind`, `source_authority`, `confidence`, and
optional `supersedes_id`. High/verified qualifying combinations are:

| Kind                  | Source authority                         |
| --------------------- | ---------------------------------------- |
| `paid_pilot_accepted` | `paid_pilot_contract`, `payment_receipt` |
| `payment_received`    | `payment_receipt`                        |
| `contract_signed`     | `signed_contract`, `crm_stage`           |
| `renewal`             | `renewal_record`, `crm_stage`            |
| `expansion`           | `expansion_record`, `crm_stage`          |
| `explicit_rejection`  | `customer_rejection`, `crm_stage`        |

Internal estimates, model claims, and lower-confidence events remain excluded.
These are explicit trusted imports; the library does not verify Stripe
signatures or contracts. The optional Stripe sync emits verified payment receipts
only for positive, live, paid invoices explicitly marked not paid out of band.
They support their own narrow commercial claim,
never an arbitrary price hypothesis. Latest commercial status and historical
contradiction are both reported. Equal occurrence times follow recording time,
then append order, rather than receipt ID.

## Durability and compatibility

One SQLite log stores all evidence with WAL, FULL synchronization, tenant-scope
indexes, unique source identities, and append-only update/delete guards.
Structured import batches are atomic. Raw ingestion commits source capture before
extraction, so model failure preserves history for retry. An identical import returns its original receipt and time;
changed source content conflicts. Corrections append a new source ID and
`supersedes_id`, preserving scope, event kind, dimension, and hypothesis.
Correction branches are refused. Superseded receipts remain retrievable.

The Rust implementation opens the existing Python v2 database in place, without
migration. Archives, IDs, knowledge times, correction lineage, Unicode content,
and replay digests remain compatible. New receipt IDs derive from the scoped
source identity; restored UUID receipt IDs are preserved. SHA-256 identifies
content, not independent truth or authorization. Exact compatibility is tested
against saved v2 receipts and expected complete audit outputs.

Export reads a consistent snapshot, includes committed WAL data, and refuses
to overwrite a backup filename. Restore is explicit, atomic, and idempotent.
Keep archive append order. `visit_records` streams the snapshot without
buffering the whole log. Audit results and convenience JSON exports materialize
in memory. No arbitrary item-count, excerpt-size, row-count, CPU, or memory
quotas are imposed. `recorded_at` is append-transaction time; an `as_of` value is
not a commit-position watermark during a simultaneous import. Export pins an
exact record set. No shared Company OS/Postgres data is changed.

## Optional HTTP / Company OS

Build with `--features http` (and `bundled` for a self-contained binary):

```sh
"$BIN" serve --company-id founder \
  --token-file ~/.local/share/belief-audit/service.token
```

Default listener is `127.0.0.1:8766`; host and port are configurable. It runs
synchronously with no executor. A new token file is generated with mode 0600
on Unix; existing token files are supported elsewhere. Each server is bound
to one company and uses a separate bearer credential.

- `GET /health`
- `POST /api/company/companies/{company_id}/belief-audit/import`
- `GET /api/company/companies/{company_id}/belief-audit`

Import JSON has `workflow_id`, `workflow_version`, `customer_id`, `items`.
Read query parameters have the same scope and `as_of`. Commercial import and
restore are not exposed over HTTP.
Company OS's optional `company_belief_audit` client uses `BELIEF_AUDIT_URL` and
`BELIEF_AUDIT_TOKEN` or `BELIEF_AUDIT_TOKEN_FILE`. It never forwards Company OS
credentials. Its own host response limit remains 4 MiB; direct library/CLI/API
use has no such cap. There is no Company OS in-process writer or runtime
prerequisite.

## Checks and measurements

```sh
cargo test --manifest-path services/belief-audit/Cargo.toml --all-features
cargo clippy --manifest-path services/belief-audit/Cargo.toml --all-targets --all-features -- -D warnings
cargo run --release --manifest-path services/belief-audit/Cargo.toml --example measure -- 10000
cargo run --release --manifest-path services/belief-audit/Cargo.toml --example footprint -- "$BIN"
```

Tests use temporary files and own/join native CLI and HTTP processes. The
measurement example uses real disk, FULL durability, 512-byte source excerpts,
one batch append and one complete receipt-backed replay, then removes only its
own files. Footprint measures release bytes and process-spawn-inclusive startup.
See [MEASUREMENTS.md](MEASUREMENTS.md) for this machine's measured results.
