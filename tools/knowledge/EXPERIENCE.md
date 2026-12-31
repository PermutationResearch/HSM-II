# Blood project experience

Run `/experience` in a chat or `blood-experience list` from the project. Approved project references are separate from existing memories. In a production profile, use the same AGENT_CONFIG and Git worktree as the agent. The journal is private to the local profile. Each root has an independent SQLite file in the agent configuration directory under experience. The helper installs with the knowledge tools in ~/.local/bin. Isolated projects omit the helper. Set BLOOD_EXPERIENCE_CONTEXT=off to omit automatic context.

## Review

1. Inspect the observed failure IDs, procedure and training cases with `blood-experience show ID`. The agent can use the experience tool to propose a lesson. Executable proposals require actual failure IDs from this project. Supported steps are require and forbid with a text field, or replace with old and new. Replacement requires exactly one literal match.
2. Write a reviewer-controlled JSON array of cases such as `[{"input":"checkout * (1 - discount)","expected":"checkout * (1 - discount / 100)"}]`. Each input must differ from training. For a reference-only note the input is a required excerpt. This is only an editorial check. Verify the claim separately.
3. Run `blood-experience review ID CASES.json` and check the totals. Generate a 24-hour approval request using `blood-experience challenge ID > packet.json`. A fresh review invalidates older requests. Share only an inspected packet and its test cases with the designated independent reviewer through a trusted channel.
4. The reviewer must compare the project identifier, proposed behavior, predecessor, source evidence and expected outputs against their independent records. Run `blood-experience verify-challenge packet.json CASES.json` on the review machine. Only after independent acceptance should that reviewer sign the exact packet with `ssh-keygen -Y sign -f REVIEWER_KEY -n blood-experience-v1 packet.json`. The private key stays with the reviewer. The local operator runs `blood-experience approve ID REVIEWER packet.json.sig` and confirms the version in a terminal.
5. To inspect evidence run `blood-experience history ID`. To restore the predecessor use `blood-experience rollback ID`. To withdraw without restoring use `blood-experience revoke ID`. A counterexample creates a dispute. Use `blood-experience suspend ID CASES.json` with a reviewer-confirmed failing example. Evidence remains in the journal. Historical text already in a conversation cannot be recalled.

## Reviewer enrollment and automatic retrieval

Production promotion is locked until an administrator enrolls a public reviewer identity in `/Library/Application Support/Blood/experience.allowed_signers`. This is the OpenSSH allowed signers format. Each reviewer entry should specify an exact principal and the namespace blood-experience-v1. The policy and parent chain must be root-owned, with no group or public write access and no symlinks. Verify the reviewer identity out of band. Never install the disposable fixture key. Removal of a signer stops future use. Unsigned legacy versions remain in history but are quarantined. No privileged account or trust policy is created by the installer.

A successful ordinary read can now return a separate, labeled candidate change. It runs on the redacted tool result, requires current use rights and stops when there are zero or multiple matching procedures. Automatic preview requires one changed line and a bounded input. A normal edit still uses the usual permission checks. A subsequent exact matching edit can be attributed in the journal without storing the inspected source. This is correlation, not causal proof. Set BLOOD_EXPERIENCE_CONTEXT=off for the comparison arm. Explicit use and ordinary fact memory retain separate controls.

## Scope

The list action identifies the session and rights. To give a session limited access use `blood-experience grant SESSION inspect,use 30` for 30 minutes. To revoke use `blood-experience grant SESSION none 0`. Use default as SESSION to set fallback rights for sessions without explicit grants. Zero minutes means no expiration. Rights are inspect, propose and use. The default grants all three. These controls apply to the experience protocol only. They cannot confine someone who can write the profile, control the host or run unrestricted local programs.

## Evaluation

Use `blood-experience bench TASKS.json apple matched` on macOS with Foundation Models and the Swift toolchain available. Supply distinct single-line cases with request, input, expected and family. Use synthetic test inputs. The runner compares exact answers under a fixed model and limits with a fresh session per arm. Reference, preview and matched modes differ in filtering. Use fixture only for smoke testing. Results never activate a proposal. Additional test runs are available through experience_replay.py and experience_holdout.py. These use temporary profiles and simulated operator confirmations.
