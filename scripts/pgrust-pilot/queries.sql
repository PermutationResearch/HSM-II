-- name: workflow_economics
SELECT workflow, count(*) AS runs,
       sum(CASE WHEN outcome = 'success' THEN 1 ELSE 0 END) AS successes,
       sum(cost_microusd) AS cost_microusd
FROM events
GROUP BY workflow
ORDER BY workflow;

-- name: daily_failures
SELECT occurred_on, workflow, count(*) AS failures
FROM events
WHERE outcome = 'failure'
GROUP BY occurred_on, workflow
ORDER BY occurred_on, workflow;

-- name: approval_delays
SELECT company_id, workflow, count(*) AS approvals,
       sum(approval_ms) AS total_approval_ms, max(approval_ms) AS max_approval_ms
FROM events
WHERE approval_ms > 0
GROUP BY company_id, workflow
ORDER BY company_id, workflow;
