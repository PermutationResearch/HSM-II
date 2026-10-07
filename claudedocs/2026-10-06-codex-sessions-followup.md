# Follow-up on two Codex sessions (2026-10-06)

Sessions reviewed: "Review Claude session work" (approval authority) and
"Check desktop chat visualizations" (Zeron inline visuals). Both stopped at
~21:57 UTC on the Codex usage limit, mid-edit, with uncommitted and uncompiled
changes. This note records what was fixed afterwards, how it was verified, and
what is still open.

## Policy decisions (from the user, 2026-10-06)

- Consequential effect classes (external, financial, communication,
  identity/permission, destructive, code execution, notification,
  unclassified) are decided by an **owner or admin** human. Unknown effect
  classes stay owner-only.
- Decisions through the human-approval lane need an **owner or admin**, except
  tool-call and native-action approvals (which apply the effect-class rule) and
  a learned HITL flip (decided by the human who owns the preference).
- Commit locally on feature branches only; no pushes or merges.

## Approval authority (root crate)

Fixed on top of the Codex work:

- **Task authority deadlock**: `require_human_task_authority_tx` accepts an
  owner/admin human membership, or (restored) an owner/admin operator agent
  with no model adapter. Humans can only hold `company_os:tools` delegations
  (migration 20260930050000), so task PATCH, `requires_human` release and
  break-glass were unreachable for everyone. Same fix for WebAuthn enrollment.
- **Overlay promotion**: agent-authored proposals are promotable again by a
  human; human proposals are compared by immutable human identity; an agent
  proposal cannot be promoted under its own name.
- **HITL learned flip**: a human who does not own the preference gets 403 with
  a refusal receipt and the owner's proposal is left pending (it was expired).
  Record-override and manual preference set/update accept non-model operator
  principals again (they needed a policy delegation humans cannot hold); only a
  human-owned preference can queue a learned flip.
- **Exact route matching**: the human-approval lane uses segment templates
  (`*` = one non-empty segment) instead of substring checks.
- **Member rule** at the central guard (see policy above).
- **Owner/admin mapping**: `required_authority_for_effect_class` returns
  `owner_or_admin` for consequential classes; `effect_authority_refusal` is the
  shared check. Three call sites (DSH promotion, email reply, extension effect)
  had turned every effect class, including bounded local ones, into owner-only
  via `unwrap_or("owner")`.
- **Resilience and runtime-policy** decisions: the Codex code compared against
  `"owner"` and would have rejected every decision once the mapping changed;
  now effect-class based, with refusal receipts.
- **Refusal receipts** added for resilience separation/authority, runtime-policy
  activation and verify, Navigator admission and separation refusals; the
  receipt classifier now reads both `code` and `error` keys.
- Removed `FOR SHARE` on the append-only `governance_events` read.
- Compile errors left by Codex: moved `String` binds in runtime-policy and
  context-map handlers, a wrong `db_err` arity, an `Option<Option<Uuid>>`.
- Test fixtures: Navigator human actor (no forbidden task delegation), radar
  approver, native-action positive paths, resilience decision receipt.
- Company list: the Console proxy forwards the bound company with the
  principal token on `GET /companies`, and strips a client-sent binding header.

## Zeron inline HTML visualizations (`external/company-os-desktop`)

- Inline pages navigate only to `about:blank` / `about:srcdoc`; everything else
  is cancelled (macOS delegate and Linux helper). Previously only http(s) was
  allowed, which cancelled the inline load and allowed every web navigation.
- Child CSP and DNS-prefetch-off are prepended so they precede all authored
  markup; outer `frame-src` is `about:` only; WebRTC constructors are removed
  in every frame by a document-start user script.
- Native views are hidden when their row did not paint in a frame (shell-level
  sweep), stay out of the titlebar/composer bands, stay hidden in Source view,
  and do not retry creation every frame.
- Content-sized height (host page publishes it through its own title), app
  theme tokens as CSS variables, full-view overlay, Save writes the sandboxed
  document and then offers Reveal.
- Documents are cached per source/theme/workspace; build errors show a notice
  instead of raw source. Linux refuses oversized documents instead of killing
  the shared helper.
- "Visualize" detection matches whole words.
- Codex left `web/company-console` uncompilable (deleted `AgentChatMessageBody`
  but kept its import); fixed, and the orphan `parse5` dependency removed.

## Branches (local only, not pushed)

| Repo | Branch | Commits |
|---|---|---|
| root (`.claude/worktrees/approval-authority`) | `fix/approval-authority-followup` | `1631b9bd` approval authority, `1027707e` console company-list binding, `e0dca527` chat CLI refresh |
| `external/company-os-desktop` (`../company-os-desktop-htmlviz`) | `feat/zeron-html-visualizations` | `f3a63c57` (cherry-pick of `7a867884` charts/Mermaid), `d126cb66` inline HTML visualizations |

Excluded from the root commit on purpose (other sessions' work in the same
files): `automation_tick` host-run reconciliation in `http_ops.rs`, the
execution-events catalog text and `derive_issue_key_prefix` formatting in
`http_companies.rs`, `credential_bindings` in `mod.rs`, tool discovery scoring
in `tool_catalog.rs`, and all of `run_capability_evidence.rs` (its Codex fix
depends on another session's unfinished `host_model_binding` change).

## Verification

- Root: `cargo check --lib` on the committed tree, exit 0 (two dead-code
  warnings, since gated behind `cfg(test)`).
- Root: exact-route matcher proven with a verbatim `rustc --test` slice;
  the same test fails against the Codex substring matcher.
- Zeron: `cargo check -p zeron-ui -p zeron-engine --lib --tests` on the
  committed tree (macOS), exit 0, no warnings in the new code.
- Zeron: verbatim-slice tests for the visualize detector and the inline
  navigation allowlist pass, and fail against the previous behaviour;
  `html_visualization` tests (7) pass in an offline slice crate, and the
  CSP-placement test fails against the Codex injection.
- Headless Chrome on a document generated by the real module: scripts run,
  height bridge sets 329 px; fetch, top navigation, `window.open`, and parent
  DOM access are blocked; no external requests. Screenshot:
  `2026-10-06-zeron-viz-headless.png`. WebRTC removal is the native WebKit
  user script and is not exercised by Chromium.
- Console: `tsc --noEmit` passes; the sanitizer test passes and fails without
  the fix. `agent-red-squigglies` and `shared-tree-doctor` pass.
- Not run: root `cargo test` / sqlx tests (the root test link needs far more
  free disk than available), `cargo test` for the Zeron crates (rustc died with
  SIGBUS under memory pressure from concurrent builds), Linux build, the app
  itself.

## Still open

- Root `cargo check --lib --tests` on the branch did not run: at ~21:07 local
  the LaCie drive and the `HSMAuditBuildCache` volume unmounted, and
  `target/debug/deps` is a symlink onto that volume. Remount, then run it from
  `.claude/worktrees/approval-authority` with
  `HSM_CARGO_TARGET_DIR=<main>/target`. HEAD's test cfg also needs the
  `src/communication/mod.rs` test removal (it includes a deleted `main.rs`).
- sqlx/PostgreSQL behaviour of the approval changes is untested (root test link
  needs far more free disk than this machine has).
- Live in-app demo of a visualization (Company OS token returned 401).
- Bot chats running under the bot's own agent identity: a fix exists on another
  lineage (`0de6286d`); another session is editing the same Bots files.
- Merges, pushes, PR landing, credentialed live/release gates.
