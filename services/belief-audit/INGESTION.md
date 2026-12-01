# History ingestion

The optional adapters feed the same synchronous Rust ledger. They retain source
text and provenance before producing receipt-backed beliefs. There is no daemon,
automatic polling, model download, or agent runtime requirement.

## Build and dependencies

From the repository root:

```sh
bash scripts/build-queue.sh run -- cargo build --release \
  --manifest-path services/belief-audit/Cargo.toml --features integrations
BIN="$PWD/services/belief-audit/target/release/belief-audit"
DB="$HOME/.local/share/belief-audit/ledger.sqlite3"
```

`ingest` alone enables file decoding, rule extraction, sources and full archives.
`integrations` includes it and enables account sync, Gmail OAuth, transcription
and model extraction. Default builds retain the small core without either
feature. `http` is independent; these new commands are CLI/library operations.

Network adapters use an installed `curl`, with no Rust async or HTTP runtime.
Local speech uses an explicitly selected `whisper-cli` and compatible model file;
`ffmpeg` is optional and used only when explicitly configured. Nothing installs
executables or downloads weights. APIs require HTTPS, except explicit loopback
HTTP for local compatible services. The curl transport does not follow redirects.

## Ingest raw files

```sh
printf '%s\n' 'We keep finding errors every week. This is urgent. We have no budget.' > /tmp/acme-note.txt
"$BIN" --db "$DB" ingest --file /tmp/acme-note.txt --source-type crm_note \
  --occurred-at 2026-11-01T12:00:00Z \
  --company-id founder --workflow-id reconciliation --workflow-version v1 --customer-id acme
```

Supported files: UTF-8 text/Markdown, JSON, JSONL/NDJSON, CSV, RFC822 `.eml`/`.email`,
and UTF-8 mbox. This command takes a real file path, not stdin. `--source-type`
defaults to `crm_note`; accepted labels are `sales_call`, `email`, `crm_note`,
`stripe`, `support_ticket`, `churn_note`, and `x_reply`. Email decoding sets `email`.
Use `--evidence-ref` for a stable source URI instead of the default `file://PATH`.

Every source requires its business occurrence time. Files without a usable date
need `--occurred-at RFC3339`; future times are refused. Email uses its Date header.
JSON/CSV recognize `occurred_at`, `created_at`, `date`, `timestamp`, or
`hs_timestamp`, including integer epoch strings. A minimal JSON file is:

```json
[
  {
    "id": "acme-note-1",
    "text": "We keep finding errors every week.",
    "occurred_at": "2026-11-01T12:00:00Z"
  }
]
```

CSV uses the same column names. JSON also accepts arrays under `messages`,
`notes`, `tickets`, `replies`, `transcripts`, `documents`, `data`, or `results`.
Text aliases include `body`, `content`, `description`, `transcript`, `note`,
`hs_note_body`, `hs_call_body`, and `snippet`. For explicit provenance, supply a
complete raw document instead:

```json
{
  "source_type": "support_ticket",
  "source_id": "ticket-42",
  "evidence_ref": "https://support.example/tickets/42",
  "occurred_at": "2026-11-01T12:00:00Z",
  "text": "Manual reconciliation takes us hours.",
  "metadata": { "export": "support-november" }
}
```

Default extraction uses deterministic English/French phrases. Outputs are
statements or compliments, with literal source quotes; they do not independently
prove actions, payment, urgency or ownership. Unmatched sources still receive
source and extraction receipts. Rules skip questions and match dimension phrases;
they do not establish that every detail of a custom hypothesis is supported.
Use model extraction for more specific semantic proposals. To use your own stable claim strings, pass
`--hypotheses-file hypotheses.json`, containing a nonempty subset of:

```json
{
  "problem": "Acme loses time reconciling invoices",
  "urgency": "Acme needs reconciliation this month",
  "budget_owner": "Acme has an identified reconciliation buyer",
  "alternative": "Acme uses a reconciliation alternative",
  "willingness_to_pay": "Acme will pay for reconciliation"
}
```

## Optional model extraction

Add these flags to `ingest`, `account-sync`, or a scoped `transcribe` command:

```sh
--extract-endpoint http://127.0.0.1:11434/v1/chat/completions \
--extract-model YOUR_INSTALLED_MODEL
```

Use the full chat-completions URL and an explicit model. The endpoint must support
JSON-object responses. A remote endpoint receives decoded source text, metadata
and hypotheses. For authentication use `--extract-token-env VARIABLE_NAME` or
`--extract-token-file /absolute/path/token`, never a literal token argument.
Without these flags, extraction stays local and rule based.

The model can propose only dimension, supporting/opposing stance, exact quote,
compliment flag and explanation. Unknown fields and invented quotes are refused;
model output cannot create commercial authority. Sources commit before extraction
and remain available when the model fails. Retry the same command: successful
results are reused for the same source, extractor identity and hypotheses.

## Connect and sync an account

One profile binds one provider customer to one ledger scope. Save this exact
shape as `stripe-acme.json`; replace the customer ID and credential reference:

```json
{
  "name": "stripe-acme",
  "provider": "stripe",
  "scope": {
    "company_id": "founder",
    "workflow_id": "reconciliation",
    "workflow_version": "v1",
    "customer_id": "acme"
  },
  "remote_customer": "cus_REPLACE_ME",
  "credential": { "kind": "file", "path": "/absolute/path/stripe-read-token" }
}
```

The fields `base_url` and `verified_identity` are optional. Omit `base_url` for
the official provider API; `account-add` replaces `verified_identity` after a
successful remote check. JSON profile paths are literal: use absolute paths,
not `~`. Credential references have exactly one of these shapes:

| Kind                    | Reference JSON                                                      |
| ----------------------- | ------------------------------------------------------------------- |
| Environment             | `{"kind":"environment","name":"BELIEF_STRIPE_TOKEN"}`               |
| Plaintext file          | `{"kind":"file","path":"/absolute/path/plaintext-token"}`           |
| Refreshable Gmail OAuth | `{"kind":"google_oauth","path":"/absolute/path/gmail-tokens.json"}` |

The first two resolve an existing bearer token; they do not perform login or
refresh. `google_oauth` uses the token file produced below and refreshes it when
needed. Profiles and printed account listings contain references, never resolved
tokens. Keep token files outside source control.

Use the same profile schema for the other providers:

| Provider value | `remote_customer`                               | Credential and records read                                                                             |
| -------------- | ----------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `stripe`       | Exact `cus_…` customer ID                       | Stripe token permitted to read account identity and invoices; paginated paid invoices for that customer |
| `gmail`        | Exact customer email, e.g. `buyer@acme.example` | Gmail read access; matching messages in the authenticated mailbox, with participant addresses checked   |
| `hubspot`      | Numeric contact ID, e.g. `12345`                | HubSpot token permitted to read the contact, associations, notes and calls; associated note/call text   |

For Gmail, change `name` to `gmail-acme`, `provider` to `gmail`,
`remote_customer` to `buyer@acme.example`, and use a Gmail credential reference.
For HubSpot, use `hubspot-acme`, `hubspot`, contact ID `12345`, and its token
reference. HubSpot call sync imports existing call text, not call recordings.

```sh
"$BIN" --db "$DB" account-add --file stripe-acme.json
"$BIN" --db "$DB" account-list
"$BIN" --db "$DB" account-sync --name stripe-acme
"$BIN" --db "$DB" account-disconnect --name stripe-acme
```

Add/sync contact the provider. Add verifies identity before saving; sync is an
explicit read, not a background subscription. Profiles default to `accounts.json`
beside the database; use `--accounts PATH` consistently to choose another store.
Disconnect removes the profile and retains evidence and separate credential files.

Sync prints `ingest` and `commercial_receipts`. Only Stripe's positive, live,
paid invoices explicitly marked `paid_out_of_band: false` produce verified
`payment_received` receipts. Test-mode and out-of-band invoices remain source
documents. Both built-in extractors skip Stripe billing text: merchant-authored
invoice descriptions are not customer statements. Provider payment receipts establish a narrow payment fact, not an
arbitrary price claim. Commercial import and raw extraction are separate,
idempotent transactions; a later extraction failure can leave payment receipts
and captured sources committed.

## Gmail OAuth: manual browser callback

Enable Gmail API in a Google Cloud project, configure consent/test users as
applicable, and create a Desktop app OAuth client. Google's
[Gmail setup](https://developers.google.com/workspace/gmail/api/quickstart/python)
and [desktop OAuth guide](https://developers.google.com/identity/protocols/oauth2/native-app)
cover those prerequisites. This Rust tool does not need Google's Python example.

Translate the downloaded Google client configuration into `google-client.json`
(the downloaded `installed` wrapper is not accepted directly):

```json
{
  "client_id": "YOUR_CLIENT_ID.apps.googleusercontent.com",
  "redirect_uri": "http://127.0.0.1:8767/callback",
  "client_secret": { "kind": "file", "path": "/absolute/path/google-client-secret" }
}
```

Use your client's permitted loopback redirect with an explicit port.
`client_secret` is optional; when required, reference its plaintext file or
environment variable. Optional `authorization_endpoint` and `token_endpoint`
override Google's defaults for compatible fixtures.

```sh
"$BIN" oauth-start --client-file google-client.json --pending /absolute/path/google-pending.json
# Open the returned authorization_url in your browser and consent.
# Copy the complete redirected URL from its address bar, including code and state.
"$BIN" oauth-finish --pending /absolute/path/google-pending.json \
  --callback-url 'http://127.0.0.1:8767/callback?code=RETURNED_CODE&state=RETURNED_STATE' \
  --token-file /absolute/path/gmail-tokens.json
```

There is no callback listener: the browser may show a connection error at the
loopback address; copy that address anyway. Finish within 15 minutes and quote
the URL so its `&` stays in one argument. The callback URL contains a temporary
authorization code; avoid retaining it in shell history. The tool checks the
exact redirect, state and PKCE, requests only `gmail.readonly`, saves a new private
token file, prints its credential reference, and removes the pending file after
success. Pending and token files are created with mode 0600 on Unix. Use that
`google_oauth` reference in the Gmail account profile, then add and sync it.

## Transcribe calls

Local whisper.cpp with existing executable and weights:

```sh
"$BIN" transcribe --file /absolute/path/call.wav \
  --whisper-bin /absolute/path/whisper-cli --whisper-model /absolute/path/ggml-model.bin
```

For inputs needing conversion, add `--ffmpeg /absolute/path/ffmpeg`; it converts
to mono 16 kHz PCM WAV in a temporary directory. All child processes finish before
the command returns; temporary outputs are removed and original audio is retained.

For an explicitly selected compatible service:

```sh
"$BIN" transcribe --file /absolute/path/call.mp3 \
  --endpoint https://YOUR_PROVIDER/v1/audio/transcriptions --model YOUR_MODEL \
  --token-file /absolute/path/transcription-token
```

`--token-env VARIABLE_NAME` is the alternative; omit authentication for a local
service that does not require it. `--response-format` accepts `json` (default),
`verbose_json`, or `diarized_json`, subject to the chosen model's support. Local
Whisper and API mode are mutually exclusive. An API call sends the audio to that
endpoint. Returned text must be nonempty; segments carry validated millisecond
offsets and optional speaker IDs when provided.

Without scope, transcription prints text, segments, engine, model and the original
audio's SHA-256 digest, and writes no ledger. Add all four scope flags plus
`--occurred-at` to either command to ingest the call and print both results:

```sh
"$BIN" --db "$DB" transcribe --file /absolute/path/call.wav \
  --whisper-bin /absolute/path/whisper-cli --whisper-model /absolute/path/ggml-model.bin \
  --company-id founder --workflow-id reconciliation --workflow-version v1 --customer-id acme \
  --occurred-at 2026-11-01T12:00:00Z
```

The retained source is `sales_call`, keyed by audio digest, with transcription
provenance and segments in metadata. Audio bytes are not embedded in the archive;
retain the original audio separately if needed. Transcripts remain fallible source
text, not verified customer commitments.

## Receipts, replay and recovery

```sh
"$BIN" --db "$DB" sources --company-id founder --workflow-id reconciliation \
  --workflow-version v1 --customer-id acme
"$BIN" --db "$DB" archive --file /absolute/path/new-complete-archive.json
"$BIN" --db /absolute/path/recovered.sqlite3 restore-archive \
  --file /absolute/path/new-complete-archive.json
```

Use the core `read` command with the same scope and `--as-of RFC3339_CUTOFF` to
replay beliefs. Choose a cutoff after recording and not in the future. Business
occurrence and recording must both precede it; new extraction cannot rewrite past beliefs.
`sources` returns full decoded text, metadata, content digest and recording time.
Ingestion also returns extraction receipts linking source IDs, extractor version,
hypotheses, exact quotes and emitted evidence IDs. Belief evidence contains source
and extraction receipt references and quote byte offsets. Identical retries reuse
receipts; a different model/endpoint identity or hypothesis set creates a separate
extraction lineage.

Use `archive`/`restore-archive` for complete recovery: the versioned bundle includes
evidence, raw sources and extractions with original IDs, clocks and lineage.
Evidence-only `export`/`restore` remain available for the earlier core format.
Archive output refuses to overwrite a file; restore is atomic and idempotent.
Account profiles and credential files are separate from either archive.

Provider, OAuth and remote-model behavior is covered with local HTTP fixtures;
no live customer credentials or private remote audio were tested. A real local
whisper.cpp run successfully transcribed eight seconds of synthetic speech;
the [release evidence](measurements/local-speech.json) records the resulting
grounded statements and replay state. Native CLI tests also exercise verified
account add, scoped sync, receipt-backed belief reads, idempotent retries, and
disconnect without history loss.
