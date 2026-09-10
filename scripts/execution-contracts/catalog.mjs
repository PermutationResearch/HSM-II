// Fixed required coverage. A passed case proves only its stated boundary.
function rust(id, boundary, pkg, target, name, source, database = false) {
  return { id, boundary, required: true, database, source, expectedTest: name,
    command: '/bin/bash', args: ['scripts/cargo-reliable.sh', 'test', '--offline', '--locked',
      '-p', pkg, ...target, name, '--', '--exact', '--test-threads=1', '--format=pretty'] };
}
const core = 'crates/hsm-agent-core/tests/cancellation.rs';
const transport = 'crates/hsm-agent-transport/tests/stack/execution_contract.rs';
const scheduler = 'src/company_os/http_api/background_scheduler_regression_tests.rs';
export const cases = [
  ...[
    'resume_does_not_complete_cancellation_wait',
    'resumed_agent_turn_keeps_its_live_provider_and_completes',
    'explicit_cancel_still_stops_a_resumed_agent_turn',
  ].map(name => rust(`kernel.${name}`, 'Core pause/resume and cancellation behavior only',
    'hsm-agent-core', ['--test', 'cancellation'], name, core)),
  ...[
    'old_journal_records_remain_explicitly_unverified_after_roundtrip',
    'a_serialized_success_bit_cannot_contradict_the_typed_outcome',
  ].map(name => rust(`evidence.${name}`, 'Tool evidence serialization only',
    'hsm-agent-tools', ['--test', 'execution_evidence'], name,
    'crates/hsm-agent-tools/tests/execution_evidence.rs')),
  ...[
    'successful_effect_with_unconfirmed_cleanup_is_journaled_but_not_continued',
    'unknown_external_outcome_is_journaled_then_stops_even_after_spill',
    'unresolved_serialized_journal_replay_stops_without_reexecution_or_recompletion',
  ].map(name => rust(`transport.${name}`, 'Joined driver with simulated external provider, real journal seam',
    'hsm-agent-transport', ['--test', 'stack'], `execution_contract::${name}`, transport)),
  rust('worker.process_group_cancel', 'Noncooperative child and same-group descendant cancellation; not escaped descendants',
    'hyper-stigmergy', ['--lib'], 'company_os::coding_worker_runtime::tests::runtime_cancellation_kills_noncooperative_worker_and_forked_descendant',
    'src/company_os/coding_worker_runtime.rs'),
  rust('revision.stale_snapshot', 'Governed stale snapshot refusal and receipt; not all writer publication paths',
    'hyper-stigmergy', ['--lib'], 'company_os::workspace_hashline::tests::stale_writer_from_old_snapshot_is_refused_and_receipted',
    'src/company_os/workspace_hashline.rs', true),
  ...[
    'auto_dispatch_claim_rolls_back_when_its_receipt_fails',
    'cancelled_auto_dispatch_cannot_settle_a_task_after_native_takeover',
    'hard_stop_budget_database_failure_is_not_treated_as_zero_usage',
  ].map(name => rust(`scheduler.${name}`, 'Specific SQLx scheduler regression using real migrated disposable databases',
    'hyper-stigmergy', ['--lib'], `company_os::http_ops::background_scheduler_regression_tests::${name}`, scheduler, true)),
  rust('settlement.reopen_race', 'Terminal-link reopen generation fencing; not all concurrent settlement requirements',
    'hyper-stigmergy', ['--lib'], 'company_os::task_terminal_settlement::tests::terminal_link_reopen_race_regression_tests::terminal_link_reopen_race_cannot_reuse_stale_generation',
    'src/company_os/task_terminal_settlement/tests/terminal_link_reopen_race_regression_tests.rs', true),
  ...[
    ['producers.complete_classification', 'Producer adapters, code-mode and receipt failures preserve typed uncertainty; complete test population not implemented'],
    ['cleanup.finality', 'Bounded resource cleanup and unresolved-effect authority retention across real producers not implemented'],
    ['revision.publication', 'Public read/receipt snapshot consistency, unconditional revisions, cross-process publication and no-clobber creation tests not implemented'],
    ['ledger.concurrent_authority', 'Complete concurrent claim, budget reservation and duplicate-free settlement qualification not assembled'],
    ['restore.full_schema_permissions', 'Full-schema migration/extension, tenant/role permissions and restored runtime qualification requires attributable prebuilt old/current binaries and isolated prerequisites; existing representative restore is insufficient'],
    ['recovery.crash_durability', 'Actual Company OS crash reconciliation and committed-data durability proof not implemented'],
    ['streaming.measurements', 'Reproducible actual streaming/projection latency, ordering and bounded retained-memory measurements not implemented'],
  ].map(([id, pending]) => ({ id, required: true, boundary: pending, pending })),
];
for (const definition of cases) {
  if (definition.args) Object.freeze(definition.args);
  Object.freeze(definition);
}
Object.freeze(cases);
