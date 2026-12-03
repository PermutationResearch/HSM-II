# Prepared native proof prompts

Root owns UI operation and must release the operating hold before using these prompts. Use a new OMP chat only when permitted by the shared-runtime handoff. Replace every placeholder before sending. Keep one unique secret-free synthetic summary constant across the two captures so the canonical ledger can demonstrate deduplication. The second capture runs in a second native turn on the same admitted run.

## Stage 1: health and exact correlation

> Call the governed `company_os_health` tool exactly once for company COMPANY_UUID, then stop and report the tool's success or refusal. Use no shell, file writes, direct HTTP, another provider, or alternate tool to simulate this check. Do not approve an action yourself. This turn is only the health check; do not create Papercut evidence yet.

Root then runs the exact OMP action-ID correlation helper, records the uniquely matched run and its actual admitted `task_id` (which may be null), and checks the signed default grant. A successful health-only turn alone is not Papercut proof. In both capture prompts below, replace TASK_LINK_CLAUSE with "include task_id ADMITTED_TASK_UUID" only when canonical run admission returned a task UUID. When the admitted task is absent/null, replace it with "omit task_id because this run has no admitted task". Never invent or create a task for this proof.

## Stage 2: first synthetic occurrence

> Record one explicitly authorized synthetic verification observation with `company_os_papercut` for company COMPANY_UUID and run CORRELATED_RUN_UUID; TASK_LINK_CLAUSE. Use summary "SYNTHETIC_UNIQUE_SUMMARY", context "Synthetic live verification of native Company OS Papercut capture and recurrence; no customer incident", category "friction", severity "info", and `confirm: true`. Make exactly one capture call, then stop. Report the exact returned canonical Papercut ID and count only if the tool succeeded. If governance requires approval or refuses, report that result and do not retry or use another path. Do not resolve or promote evidence, change policy, approve your own tool call, or run shell/direct HTTP.

Root must obtain the returned ID from structured native output or the trusted full-output sidecar. A summary lacking that ID is not sufficient.

## Stage 3: second occurrence and native history reads

> Record a second synthetic occurrence on the same company COMPANY_UUID and run CORRELATED_RUN_UUID using `company_os_papercut`; TASK_LINK_CLAUSE. Use the identical summary "SYNTHETIC_UNIQUE_SUMMARY", context "Synthetic live verification of native Company OS Papercut capture and recurrence; no customer incident", category "friction", severity "info", and `confirm: true`. Make exactly one capture call. After success, use `company_os_list_papercuts` for the same company and `company_os_list_papercut_occurrences` for RETURNED_PAPERCUT_UUID to verify the recurrence count and append-only history. Report only returned IDs, counts and outcomes. If a tool refuses or needs human approval, stop and report it; do not retry or use an alternate path. Do not resolve or promote the Papercut, approve an action yourself, change policy, run shell/direct HTTP, or create further occurrences.

Root independently reads canonical receipts and occurrence links with the readback helper. Exact-action approval, if required by the actual native gate, is a separate human decision; these prompts do not authorize model self-approval or taint bypass. Failed captures are not counted. More than two canonical occurrences fails this prepared exact-two proof and requires truthful diagnosis rather than deletion or count adjustment.
