# Zeron recent UI change inventory and native test matrix

Read-only inventory prepared October 13, 2026. No UI automation or Cargo execution
performed for this inventory. Production build target remains owned by root.
Companion exact commands and SVG/OpenUI prompts:
`/private/tmp/zeron-repair-01a13466-native-verification.md`.

## Scope and provenance

Scoped desktop Git history since October 9 includes the October 12 upstream merge
154fd57b and WIP snapshot195b1a48. Current working tree has many shared staged and
unstaged merge/fixture changes. Inventory includes current source presence; a
commit title alone is not proof a native flow works.

| Change | Evidence | Concrete visible flows |
|---|---|---|
| Incremental SVG | da437e7c, Oct12 | Complete top-level SVG children appear during stream; Source/Preview; Full view; Save preview; reopen |
| Native OpenUI | 567d55ea, Oct11 | Streaming compiled components; native browser height; loading/error; interactive controls; Source/Preview/full view |
| Interactive and server-compiled OpenUI | Root42256000, Oct12; root45bb6ce3, Oct11 | Formula sliders; map pins/route selection; yaw/pitch; pricing; trusted grounded records; persisted form draft, validation and governed submit |
| Charts, Mermaid cache, presentation | 195b1a48 snapshot, Oct12 | chart stacked area/heatmap/codebase treemap; labels/hit tests; source toggle; theme changes; scroll away/back cache; invalid data visible |
| Operational health/latency | df426784 and8102e271, Oct12 | Home status proof/failures; measured latency with real sample/window; empty/missing metrics never falsely show success/zero |
| Company work surfaces | 195b1a48, current company modules | Task detail/spec reader; task workspace bookmarks; control checks; world preview/explicit action review; workflow run/replay/approved-state surfaces |
| Usage reset hover | 09beace0, Oct11 Toronto | Composer usage reset tooltip; missing limits distinct from zero; active account belongs to chosen harness |
| Session card and panels | ac4acbc2,6774a37a,dace1a8c,c8c71786, Oct10–11 | Toggle session card; project/device/side-chat actions; wide card beside transcript vs narrow overlay; resizing; independently remembered chat panels |
| Workspace search/palette | 3487b507, Oct10 | Cmd+K commands/conversations/files tabs; filename/content result opens correct file; clear query; project change; no wrong chat association |
| Projectless folder isolation | 1bc74d5d, Oct11 | New projectless chat has own cwd; home not indexed by fff; Files panel and copy path use chat cwd |
| Providers stable rows | 54954e4d, Oct11 Toronto | Settings→Providers toggle does not reorder/jump rows; device-specific enablement; selected model preserved; no unintended CLI installation |
| Queue polish/chat mentions | b65b4753, Oct9 | Queue/edit/reorder/delete; attachments; drag chat from sidebar into composer; mentions resolve to expected chat; steer only when supported |
| Navigation/sidebar/copy | 488c0358,672cc144,a408a814,ae19fe31, Oct10 | Mouse back/forward route history; searchable popovers; sidebar sections ordering; nested Copy paths/links; toast; min-width controls fit |
| Repository PR board | afca583c, Oct9 Toronto | Read-only repository PR listing/native inspection; projectless cwd scope; no accidental review/merge action |
| Current repair, uncommitted | transcript.rs + harness auth device-refresh | Raw401 remains diagnostic; visible recovery message; empty streaming reply updates to visible error without input; worker exchange before admission |

## Harness and model readiness

Current production governed menu identities from registry/runtime_policy are
Company OS, Claude Code, Codex, Pi, and OMP. OpenRouter is a model-provider route
inside OMP, not a separate peer menu harness. Cursor/Grok/Hermes/OpenCode/Local
types and installed CLIs do not by themselves create governed offered choices.
Mock appears only through explicit test-rig opt-in; don't switch the user's app
to mock to call live provider tests passed.

Read-only PATH discovery found `codex`, `claude`, `pi`, `omp`, `opencode`,
`cursor-agent`, and `grok`. This establishes executable presence only. It does
not establish enabled flags, broker adapters, login, Company OS principal access,
quota, or provider admission.

Root should read actual authenticated ListHarnesses({}) and then
ListModels({harness:<id>,force:true}) for each offered harness on the native
chat's target device. For remote spaces pass targetDeviceId, as the picker does.
Record only id/name/installed/enabled/steeringMode/model id/readiness; never print
credentials. Capture the actual picker too, since cached display-only preview
models are not confirmed selectable models until ListModels replies.

| Model readiness | Visible presentation | Test treatment |
|---|---|---|
| Ready | Ready | Run exact chosen model; record admission/response |
| Unknown | Check | Selectable, but readiness unknown; report actual run result separately |
| LoginRequired | Login + human cause | Verify blocked pre-admission selection; mark generation skipped, login needed |
| QuotaExhausted | Quota + exact reset when supplied | Verify blocked pre-admission selection; mark generation skipped, quota |

Offered requires installed+enabled+governed. No offered choices means visible
empty state and send blocked. Do not install, enable, log in, or widen permissions
just to increase coverage unless separately needed/authorized.

## Prioritized native matrix

| Priority | Flow | Required evidence | Coverage dimensions |
|---|---|---|---|
| P0 | Build identity | Current new executable/bundle identity; existing data retained | Prevent testing Oct9 installed app accidentally |
| P0 | Plain text admission | Exact model/harness in chat config and run binding; response; settled status; no401/blank turn | Each actual selectable harness/model pair; annotate untested pairs explicitly |
| P0 | Terminal error visibility | New build replay of stored QA401 shows readable recovery; raw part retained; observer regression | All harness normalizers share Error part renderer; one native replay plus focused tests |
| P0 | Incremental SVG | Native streaming partial screenshot plus completed3rect screenshot; final fence; toolbar/reopen | Every offered harness at least one ready model; additional model pairs must be labelled if only plain text tested |
| P0 | Interactive OpenUI | Generated openui fence; actual host preview;80/4=$20,80/8=$10,120/8=$15 after edits | Every offered harness at least one ready model; no tool/file side effects in synthetic prompts |
| P1 | Markdown/code/tables/Mermaid/charts | Render, select/copy, theme, resize, invalid-data notice, source toggle | One complete native renderer sweep plus component suites; model output correctness separate |
| P1 | Advanced OpenUI interactions | Route pins toggle; formula divide-zero remains handled; spatial yaw/pitch; pricing inputs recalc | Deterministic existing interactive fixture in one offered native lane; broader model generation paired only if actually run |
| P1 | Governed OpenUI form | Existing synthetic QA form surface shows required-field failure, valid draft, durable queue identity and acknowledgement | Requires owned synthetic surface; preview FormulaTool alone does NOT test form submission |
| P1 | Chat lifecycle | Stream long text, stop, follow-up, reopen; selected harness/model preserved; liveness settles | Each offered harness; steer/queue according to descriptor capability |
| P1 | Queue/mention/attachment | Queued message edit/reorder; attachment previews; correct chat mention; no double delivery | One native lane plus harness seams, each differing steering mode |
| P1 | Picker/readiness/settings | Loading→confirmed, selected exact model survives refresh; Login/Quota blocked; Providers row stable | Every offered harness and relevant blocked states already present |
| P1 | Navigation/panels/search/projectless | Cmd+K result target, back/forward, wide/narrow session card, chat-scoped panel state, correct cwd | Native current app; use read-only existing files; no home indexing |
| P1 | Operational/task/workflow | Actual metrics provenance, empty state, task-spec markup, workspace return, replay controls | Existing company state; no real task mutation/approval/PR action for visual coverage |
| P2 | PR/copy/sidebar/toast/usage | Scope-correct board, nested Copy target, toast positioning, ordered section rows, reset hover | Existing data and settings; don't report inaccessible states passed |

Requesting3rect SVG can complete before a screenshot catches a partial child.
That certifies completed SVG only. For incremental evidence request120 separate
top-level rect children; capture during active streaming. The repository SVG
prefix test proves parser behavior, not live native paint or model pacing.

## OptChat boundary

Searches of current desktop composer/pickers/transcript/context_usage found no
OptChat/optchat named UI control or integration. A displayed context/token gauge
only reports supplied usage; it does not prove Pi Durable/OptChat compaction,
cache hits, merge ranking, half-ceiling sawtooth, or shared tools/system cache.
Root's separate OptChat inventory/tests must establish the actual adapter/backend
and connect the measured run to the native chat. Keep terminal compactor results,
Pi Durable results, and desktop integration status separate.

## Existing proportionate checks

Do not start Cargo until root releases session31518. Use the exact environment
prefix from native-verification.md with direct target
`/private/tmp/zeron-repair-01a13466-app`, pinned1.97, debug0, incremental0, jobs2,
empty wrapper, inherited system TMPDIR. Full UI command covers these suites; do
not repeat every filter after a sufficient full pass:

- `cargo test -p zeron-ui --lib` covers state/transcript/pickers/settings/queue,
  charts, Mermaid cache, HTML/OpenUI document policies and Company surface reducers.
- Focus filters when isolating failures: `svg_fence::tests::`,
  `openui_visualization::tests::`, `html_visualization::tests::`,
  `charts::tests::`, `markdown::mermaid_cache::tests::`, `pickers::tests::`,
  `queue::tests::`, `context_usage::tests::`, `company::tasks::tests::`,
  `company::control::tests::` and the admission401/observer filters in prior plan.
- `cargo test -p zeron-harness --lib company_auth::` covers worker exchange,
  identity/scope checks, denied admission, retries and settlement errors.
- `cargo test -p zeron-harness --all-targets --features native-fixture,installer-fixture`
  includes synthetic provider lifecycle seams; don't add --ignored and don't claim
  skipped real authenticated CLI tests passed.
- `npm --prefix integrations/company-os-openui test` covers parser incremental
  partials, compiler/source bounds, local arithmetic/routes/spatial/pricing,
  grounded trusted records, form validation, revision and submit queue identity.
- Production OpenUI document check:
  `bash external/company-os-desktop/scripts/verify-openui-document.sh` (see its
  script arguments before execution). It does not test WKWebView interaction.

Known relevant public tests: terminal_error_reaches_transcript_without_user_interaction;
admission_401_error_row_explains_recovery_and_preserves_diagnostics;
unrelated_error_row_preserves_its_message; readiness_presentation_preserves_login_and_exact_quota_reset;
offered_harnesses_require_an_installed_cli; forced_model_refresh_keeps_loaded_traits_visible;
task_reader_errors_do_not_render_transport_diagnostics; renderer_restart_has_six_unknown_checks_before_refresh;
transport_success_without_runtime_proof_is_not_completion; codebase_scan_measures_lines_tests_and_churn.

Use status columns: passed / failed with output / skipped with reason / unverified.
Each native result needs actual harness+model+chat id+new-build identity. Treat
authentication/admission failure, generation/fence validity, renderer failure,
and interaction failure as separate observations. No new source patches were
made during this inventory.
