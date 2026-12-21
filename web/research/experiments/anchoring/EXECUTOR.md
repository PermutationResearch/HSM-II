# Protected anchoring executor

## Current deployment state

The repository contains an installation candidate, not evidence of deployment.
The implementation session could compile the Touch ID helper and run local
attack tests, but `sudo -n true` reported `sudo: a password is required`.
No executor account, protected installation, owner key or provider profile was
created in that session. All existing local outputs remain **unenforced** and
ineligible for adopted evidence, product cases and reporting. The default
research home's `experiments/anchoring` directory did not exist when inspected;
other research homes were not searched or rewritten.

## Boundary

Agents submit JSON through `/Users/Shared/HSMAnchoringInbox`. The executor copies
the parsed contents to its own pending snapshot before displaying or signing
anything. Submitted adapters and provider commands are rejected. The model pins
must exactly match profiles installed by the administrator.

The root-owned installation is `/usr/local/libexec/hsm-anchoring`. It includes a
copy of Node, the verifier, the public key, the review/signing helper, and the
complete runtime module set. Runtime files, provider profile identities,
executable bytes and environment digests are hashed; a different installed
release invalidates pending approvals. The hidden, non-login `_hsm_anchor`
account owns `/Library/Application Support/HSMAnchoring`, including pending
snapshots and the run ledger. The agent account has no write access there.

The narrow sudoers entry permits only the root-owned `execute` wrapper as
`_hsm_anchor`. It does not grant arbitrary commands, a shell, root access or
permission to change the public key. That wrapper clears the environment and
uses the installed Node. The CLI checks its UID, protected path ownership,
permissions, runtime digest, model profiles, and signature before running.

The owner helper reads the review directly from that executor. It displays the
experiment ID, bundle and runtime hashes, protocol, declared authors, case
checks and criteria. After the owner types `SIGN <id>`, it requests Touch ID for
an ECDSA P-256 signature over a domain-separated hash of the entire snapshot.
The key is generated in the Secure Enclave with `privateKeyUsage` and
`biometryCurrentSet`; each invocation creates a fresh authentication context,
sets authentication reuse to zero and invalidates the context afterward.
No software key or password fallback is implemented. Live behavior must still
be checked on the owner's Mac before describing per-use Touch ID as verified.
Enrollment refuses an existing key tag rather than trusting an unknown access
policy or silently replacing a key.

The executor reserves the ID before its first provider call. An exception or
crash never releases it. A second execution, including a newly signed bundle
using that ID, is refused. Changed rules require a new ID and owner signature.

Signatures attest approval of content with **declared** authors, not who typed
it or whether earlier exploratory results exist elsewhere. Protected execution
does not itself adopt a product claim: exported eligibility remains false and
positive findings remain review candidates. No automatic product promotion or
reporting importer is added here.

## Owner installation

Review `install-executor.sh`, `touch-id-owner.swift` and the executor modules
first. Run the following in the owner's GUI terminal, as the owner rather than
root. It enrolls the Secure Enclave key, requests administrator authorization,
installs the protected files/account, and clears the sudo credential cache on
exit. Agents must not supply passwords or operate the biometric prompt.

```sh
bash web/research/experiments/anchoring/install-executor.sh
```

The installer refuses to overwrite existing installations or accounts. If a
step fails, inspect the account and paths before retrying; it does not delete
partial state or existing keychain keys. Removing an installation requires an
explicit owner decision; preserve its experiment ledger first.

Provider profiles start empty so an unconfigured installation cannot call a
model. An administrator must install the existing metered provider wrapper(s)
and configure root-owned `config.json`. Each profile contains `pin` (the exact
provider/model/revision/pricing/settings identity), `executable` (one absolute,
root-owned executable), optional `timeout_ms`, and optional private
`environment`. Wrappers receive one JSON request on stdin and return the
`{response, usage:[...]}` envelope documented in README.md. Wrappers and all
their dependencies must use protected paths; do not reference the agent's
checkout, user-writable runtime, shell startup files or commands from a bundle.
Provider credentials stay under executor permissions. No credentials are
copied automatically from the agent account.

## Submission and approval

A submission has `{experiment_id, bundle}`. The bundle uses the existing
qualification schema, cases, source records and protocol, with no `adapter`
field. Its model pins must match installed profiles and may not contain
`settings.command`. Include `authorship` entries with `author` and `authored_at`
for all of these paths:

- `protocol.stop_rule`, `protocol.budget`, `protocol.prompt`,
  `protocol.grader_prompt`, `protocol.generator`, `protocol.grader`,
  `protocol.grading`;
- every `protocol.limits.<field>`;
- `cases.<case-id>.checks` and `cases.<case-id>.criteria` for every case.

Agent proposals must name the actual agent as their declared author. Owner
adoption does not rewrite those declarations. Stage the JSON as the agent:

```sh
sudo -n -u _hsm_anchor /usr/local/libexec/hsm-anchoring/execute stage /Users/Shared/HSMAnchoringInbox/submission.json
```

The owner then runs the installed helper, reads the executor-generated review,
and approves through Touch ID:

```sh
/usr/local/libexec/hsm-anchoring/owner approve experiment-id
```

The executor saves a reservation, per-attempt records, results, report, and a
completion or failure record. Its report is returned through stdout. A raw JSON
copy outside protected storage is not an independently authenticated receipt;
future evidence importers must read through the protected authority, not trust
caller-supplied `enforcement` fields.

## Verification and four attacks

```sh
node --test web/research/tests/anchoring-qualification.test.mjs web/research/tests/anchoring-executor.test.mjs web/research/tests/research-boundaries.test.mjs
```

The four executor tests exercise real P-256 signature verification with
**software test keys** and temporary files. They check (1) forged approval JSON,
(2) modified rules/authorship or a substituted pinned key, (3) submitted
executable code/commands, and (4) replay of an ID after a failed execution.
They do not prove live account permissions, Secure Enclave storage or Touch ID.

After installing, as the agent account, verify write access to the installed
verifier/key and executor state is denied, the executor refuses unsigned input,
and deleting local diagnostic files cannot free a reserved ID. In the owner's
GUI session, confirm every approval prompts for Touch ID, cancellation starts
zero provider calls, and a second approval requests fresh authentication.
Record the actual outcomes before calling the deployment enforced. No live
permission or biometric checks ran in the implementation session.

Security assumptions include a trusted administrator installing reviewed code
and the agent lacking administrator authorization. An agent with a root shell,
cached unrestricted sudo credentials, or control of the owner's GUI review
process is outside this boundary. Restrict access to the owner GUI session and
clear privileged sessions before resuming agents.
