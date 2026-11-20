# Owned confidential inference: integration contract

This is a contract for the requested self-hosted route, not an implementation
of the complete service or a claim that the current Hearth VM is confidential hardware. A normal VM,
TLS certificate, signed JSON response or unverified quote is insufficient.

`scripts/attestation_host_readiness.py` is a read-only, standard-library probe
for guest device visibility. Its result is always `not_verified`: seeing a
device is not proof that attestation, GPU protection or inference works. Run it
inside the intended guest, not only on the physical host.

1. Run the inference gateway and the model workload inside a supported
   confidential VM. If inference uses a GPU, verify the GPU's confidential
   mode and evidence as well as the CPU evidence. Record the exact image,
   model and runtime versions in the release manifest.
2. The client creates a fresh challenge and obtains a hardware quote and the
   gateway's transport key. A trusted, locally configured vendor verifier
   validates the quote's signature, certificate chain, collateral,
   revocation and TCB status. Compare signed measurements against an
   owner-approved policy and verify the challenge and key binding inside the
   signed evidence. Fail closed on missing, stale or mismatched evidence.
3. Bind the encrypted request to the verified key using a documented,
   independently reviewed transport protocol. The response receipt must say
   exactly which hardware, workload and transport properties were verified;
   it must not claim that model weights or a response signature were verified
   unless the evidence actually binds them.
4. Research Chat must present the distinction between the encrypted enclave
   hop and local conversation storage. Sentinel inspection is optional and
   sends the selected text to the configured Sentinel service, which is a
   separate trust boundary. `requireVerified` in the comparison service is a
   host-controlled gate; no confidential provider is currently registered.
5. Hearth's optional comparison route binds the route and attestation policy
   to the approved comparison and uses its reservation and accounting path.
   It refuses a missing or changed policy; the live route is not configured.
   Do not route a
   Hearth comparison directly through the Research MCP service to bypass that
   path.

Before enabling the route, test a real quote from the chosen hardware, a real
encrypted inference, and rejection of a stale challenge, changed key, wrong
measurement, revoked or unacceptable TCB, unavailable verifier and ordinary
model fallback. Scripted verifiers can test the gate but cannot establish the
hardware or transport properties. A valid production policy and a suitable
host are required to complete those tests.

## AMD SEV-SNP prototype

`owned-snp/` is an optional, separately built verifier pinned to Google's
`go-sev-guest` v0.15.0. It checks the report signature and AMD certificate
chain, requires an online fresh AMD CRL, checks the ASK against that CRL, and
compares a locally supplied launch measurement and explicit current and launch
TCB minimums. Debug and migration are disallowed, and VMPL must be zero. AMD's
CRL mechanism and configured TCB minimums do not by themselves provide an
independent guarantee that the model weights, GPU, or output are verified.

`owned-snp-transport.mjs` is a CPU-scoped prototype used by Hearth's optional
comparison route. The live Hearth installation leaves that route unconfigured.
It sends a 32-byte random nonce to `/v1/attestation` on a trusted HTTPS origin.
The guest must return an `attestation` field containing a base64 protobuf
`sevsnp.Attestation`, including the AMD certificate chain, and an `answer_key`
field: the guest's 32-byte Ed25519 answer-signing public key in hexadecimal.
The signed report data must equal SHA-512 of UTF-8 `owned-snp-tls-v2`, one zero
byte, the nonce bytes, the SHA-256 bytes of the TLS certificate's DER
SubjectPublicKeyInfo, and the 32 answer-key bytes. The report must be generated
by measured guest code which creates and protects the TLS private key and the
answer-signing key inside that guest. Only after verification does the client
send the bearer credential and prompt to `/v1/chat/completions`, over TLS 1.3
with the same public-key hash. An ordinary trusted TLS certificate and hostname
are also required. The verifier, server URL, credential, measurement, and TCB
floors are host configuration, never model output or HTTP request arguments.

### Signed answers

The gateway creates its Ed25519 answer key in memory when it starts. The key is
never written to disk, nothing returns the private half, and a restart makes a
new one. For every completion the gateway signs these bytes: UTF-8
`owned-snp-answer-v1`, one zero byte, the SHA-256 of the exact request body it
received, the SHA-256 of the UTF-8 answer text it returns, and its clock as a
big-endian signed 64-bit count of seconds. The reply carries the two hashes,
`signed_at` and the base64 signature in `owned_snp_answer`. The request body
must contain the attestation nonce, so two calls with the same prompt sign
different requests and an earlier signed answer cannot be replayed.

The client refuses a reply whose hashes do not match what it sent and received,
or whose signature does not verify under the answer key the quote bound. It
returns a `receipt` (`owned-snp.answer-receipt.v1`) holding the evidence, the
answer key, both hashes, the time and the signature.
`verifyOwnedSnpAnswerReceipt` in `owned-snp-receipt.mjs` re-checks a receipt
from scratch: it runs the hardware verifier again under the checker's own
measurement and TCB policy, compares the answer text, and verifies the
signature. The measurement written in a receipt is informational; the checker's
policy decides.

A verified receipt shows that code holding a key bound to the approved CPU
launch measurement signed this request and this answer. It does not show which
model weights or GPU produced the answer unless the launch measurement covers
them, `signed_at` is the guest's own clock, and token usage is not signed. A
later check uses the AMD certificate chain and revocation list as they stand at
that time. The key is only as confined as the guest: on a host that is not a
measured SNP guest the signature proves nothing about hardware. This has been
tested with synthetic quotes only.

### Public key record on Solana

`owned-snp-record.mjs` publishes which launch measurement an answer key is bound
to, so a reader can check a signed answer without the guest's cooperation. A
record has two parts:

- A record file (`owned-snp.key-record.v1`): the measurement, the answer key,
  the raw hardware evidence (attestation, challenge, TLS key hash) and
  `valid_until`.
- One Solana transaction to the SPL Memo program whose memo reads
  `owned-snp.key-record.v1 code=<measurement> key=<answer key, base58>
  until=<seconds> record=<SHA-256 of the record file's fields>`. Any block
  explorer shows that line and the block time; no wallet is needed to read it.

The chain does not check the hardware quote. AMD reports are signed with ECDSA
P-384, for which Solana has no native verification, so an on-chain check would
need a different chip or a proof system. What the chain adds is narrower:

- The record cannot be changed after publication, and the block time says when
  it appeared.
- The quote's challenge is a finalized blockhash, and the publishing
  transaction must use that same blockhash as its recent blockhash. Validators
  accept a blockhash for about 150 blocks (measured on devnet, 2026-11-19), so
  the evidence cannot be much older than the transaction, and it is the chain
  that enforces this, not the publisher.

Trust comes from the evidence in the record file. `verifyPublishedOwnedSnpKeyRecord`
reads the finalized transaction, requires the memo and blockhash to match the
record file, runs the hardware verifier again under the reader's own
measurement and TCB policy, and caps `valid_until`, which is only the
publisher's claim, at the reader's `maxValiditySeconds` from the block time.
Who paid for the transaction is not part of what a reader trusts.
`verifyAnswerWithKeyRecord` then traces a signed answer to that verdict: same
key, matching text, valid signature, signed before the record expired.

Limits. A reader takes its RPC node's word for the transaction; one who does
not trust a single node asks several. A record cannot be revoked, only left to
expire, so keep validity short. The answer key lives in gateway memory, so a
gateway restart needs a new record. The record file must be handed out with
the transaction id; the memo alone is not enough to re-check the hardware.

`solana-memo.mjs` builds and reads the one transaction with Node built-ins and
no Solana SDK. Its byte layout was checked against the devnet validator by
read-only simulation on 2026-11-19: a correctly signed transaction from an
unfunded key was refused only for fees, a corrupted signature was refused as a
signature failure, and with a funded fee payer the memo program ran and logged
the record line using 107,234 of the default 200,000 compute units for a
262-byte memo. Set `SOLANA_RPC_ORACLE` when running
`tests/owned-snp-record.test.mjs` to repeat the signature half of that check.
The tests use a simulated ledger and synthetic quotes.

One trial record was published to devnet on 2026-11-20 with the operator
command and a throwaway fee payer, then re-checked with `verify` and used to
trace a signed answer: transaction
`DdjGfrLtP5NN6x7qbT9m5dApewTvfBEb96qqB1jJs91yTPY9K5VtvYo5ZFgv2y3bjSVZDE3EPLP788iq79ryLmK`,
slot 524171181, fee 5,000 lamports, 107,541 compute units. It shows that the
transaction format, sending, finality and read-back work on a public cluster.
It shows nothing about hardware: the quote was synthetic and a stand-in
verifier accepted it. Nothing has been sent to mainnet.

`owned-snp-record-cli.mjs` is the operator command. `publish` sends one
transaction and costs the fee payer a network fee; `verify <signature>` only
reads. Both take these trusted local environment settings:

- `OWN_SNP_MEASUREMENT`, `OWN_SNP_MINIMUM_TCB`, `OWN_SNP_MINIMUM_LAUNCH_TCB`:
  the policy.
- `OWN_SNP_VERIFIER_BINARY`: absolute path to the built verifier.
- `OWN_SNP_RECORD_FILE`: absolute path of the record file. `publish` writes it
  and refuses to overwrite one; `verify` reads it.
- `SOLANA_RPC_URL`: an HTTPS JSON-RPC endpoint.
- `publish` only: `OWN_SNP_ORIGIN` and `OWN_SNP_CA_FILE` for the guest,
  `OWN_SNP_RECORD_VALIDITY_SECONDS`, and `SOLANA_KEYPAIR_FILE`, an absolute
  path to a Solana keypair file not accessible to group or others.
- `verify` only: `OWN_SNP_RECORD_MAX_VALIDITY_SECONDS`.

The optional `owned-snp/cmd/quote` program obtains the report from an SNP guest.
It accepts only a nonce as JSON on standard input and derives the key hash from
the locally configured `--cert` path; the caller cannot supply a key hash in
the challenge. It takes the answer key from its `--answer-key` argument, which
the gateway sets, never from the challenge. A future measured gateway must invoke it with the same locally
protected certificate and key it uses for TLS, expose the attestation endpoint,
and restrict access to inference. This quote collector alone is not that gateway.

`owned-snp-gateway.mjs` provides an embeddable prototype gateway. Trusted host
code supplies absolute certificate, key and quote-binary paths, a bearer
credential of at least 32 bytes, an explicit allowed-model list, and an HTTP
inference origin on `127.0.0.1`. The gateway accepts only nonce requests and
authorized, non-streaming text completions; it forwards no bearer credential to
the loopback model. The client and gateway each require a configured positive
output-token limit. The gateway rejects a missing or larger request limit and
forwards the limit to the backend. The backend must be qualified to honor it
and report usage; this check alone is not Hearth accounting. It must run inside the measured guest with the TLS private
key confined there. This has been tested with synthetic TLS, quote and model
fixtures; it is not a deployed or hardware-qualified inference service.
The optional `owned-snp-gateway-cli.mjs` starts it using these trusted local
environment settings:

- `OWN_SNP_TLS_CERT_FILE`, `OWN_SNP_TLS_KEY_FILE`, and `OWN_SNP_QUOTE_BINARY`:
  absolute paths inside the guest.
- `OWN_SNP_CREDENTIAL_FILE`: an absolute path to the bearer credential. Both
  this file and the TLS private key must be inaccessible to group and others;
  generate the credential using a cryptographically secure random source.
- `OWN_SNP_ALLOWED_MODELS`: comma-separated allowed model names.
- `OWN_SNP_INFERENCE_ORIGIN`: the model's HTTP origin on `127.0.0.1`.
- `OWN_SNP_MAX_OUTPUT_TOKENS`: the gateway's maximum output tokens per call.
- `OWN_SNP_BIND_HOST` and `OWN_SNP_PORT`: optional listener settings, defaulting
  to `127.0.0.1` and `8443`. Set an explicit guest interface for remote access.

These settings do not constitute an owner-approved launch measurement or prove
that the private key and inference process are confined inside a measured guest.
After setting them inside the guest, build the collector and start the gateway:

```sh
(cd web/research/comparison/owned-snp && go build -o "$OWN_SNP_QUOTE_BINARY" ./cmd/quote)
node web/research/comparison/owned-snp-gateway-cli.mjs
```

The client host builds the verifier from the same module with
`go build -o "$OWN_SNP_VERIFIER_BINARY" .` and passes that absolute path as
`verifierPath` and a positive `maxOutputTokens` to `createOwnedSnpCall`. The
client limit must not exceed the gateway limit. Hearth binds its limit to the
approved route and reserves against it. This shell variable is a build target,
not an automatically loaded client setting.

The transport's verifier injection is for trusted host composition and tests
only. Its receipt is CPU-scoped, so the comparison service's verified-workload
gate does not accept it, and no verified-workload adapter is registered. Do not
enable it until a positive real-hardware quote, guest key confinement, fresh
collateral, the full inference path, appropriate GPU evidence when needed, and
Hearth approval and accounting have all been qualified together on the actual
hardware. Hearth's approval and accounting integration has been exercised with
synthetic hardware evidence. Current tests include
synthetic TLS and a signed report using test-only AMD roots; they are not real
hardware evidence.

`owned-snp-hearth.mjs` is the single-call bridge for Hearth's optional
comparison-only route. Hearth supplies its frozen operator policy and credentials
on stdin after approval and reservation, and records measured usage on its own
ledger. Its reply now also carries the `receipt`; the three attestation values
Hearth checks are unchanged. Install `owned-snp-receipt.mjs` beside the bridge
and the transport, which import it. Keep the bridge and its adjacent transport
and receipt modules operator-controlled;
never accept a bridge path or policy from a model, user prompt or HTTP request.
The bridge still reports only CPU scope and must not be registered as a verified
workload. See Hearth's `docs/operations/model-comparison.md` for configuration.
