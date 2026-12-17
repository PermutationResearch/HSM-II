-- The run-story endpoint executes one bounded snapshot statement on the
-- dedicated read-only pool. Its statement intentionally joins several
-- pre-role-cutover runtime/evidence tables. The 20260728010000 role cutover
-- restored these tables to the runtime or VCS-owner lanes, but its explicit
-- read-only allowlist omitted them. Production therefore admitted a workflow
-- approval successfully and then returned SQLSTATE 42501 while reading the
-- same run story.

GRANT SELECT ON
    public.agent_runs,
    public.agent_runs_stored,
    public.bead_task_correlations,
    public.company_agents,
    public.company_approval_requests,
    public.company_blob_artifacts,
    public.company_os_run_fork_branch_execution_intents,
    public.company_os_run_fork_branches,
    public.company_os_run_forks,
    public.company_os_subagent_spawns,
    public.company_snapshots,
    public.company_terminal_receipts,
    public.company_vcs_broker_workspace_clones,
    public.company_vcs_rewind_points,
    public.company_workflow_definition_versions,
    public.company_workflow_frame_checkpoints,
    public.company_workflow_frames,
    public.llm_gateway_events,
    public.run_execution_events,
    public.run_wait_conditions,
    public.spend_events,
    public.tasks
TO hsm_company_readonly;

REVOKE INSERT, UPDATE, DELETE ON
    public.agent_runs,
    public.agent_runs_stored,
    public.bead_task_correlations,
    public.company_agents,
    public.company_approval_requests,
    public.company_blob_artifacts,
    public.company_os_run_fork_branch_execution_intents,
    public.company_os_run_fork_branches,
    public.company_os_run_forks,
    public.company_os_subagent_spawns,
    public.company_snapshots,
    public.company_terminal_receipts,
    public.company_vcs_broker_workspace_clones,
    public.company_vcs_rewind_points,
    public.company_workflow_definition_versions,
    public.company_workflow_frame_checkpoints,
    public.company_workflow_frames,
    public.llm_gateway_events,
    public.run_execution_events,
    public.run_wait_conditions,
    public.spend_events,
    public.tasks
FROM hsm_company_readonly;
