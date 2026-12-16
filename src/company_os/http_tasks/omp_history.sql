WITH recent AS (
  SELECT r.id,r.company_id,r.status,r.meta->>'model' AS model,
         greatest(r.finished_at,f.latest) AS observed_at,
         peer.id AS task_id,peer.state,peer.terminal_generation,peer.terminal_run_id
    FROM tasks target
    JOIN tasks peer ON peer.company_id=target.company_id
     AND (peer.id=target.id OR (peer.project_id=target.project_id
          AND peer.task_type_key=target.task_type_key AND target.task_type_key<>''))
    JOIN agent_runs r ON r.company_id=peer.company_id AND r.task_id=peer.id
    -- Rank recent human evidence before truncating the sample. Aggregate by
    -- run so a correction followed by a blocker still consumes just one slot.
    LEFT JOIN (
      SELECT run_id,max(created_at) AS latest FROM run_feedback_events
       WHERE company_id=$1 AND kind IN ('correction','blocker')
         AND created_at>now()-interval '7 days'
       GROUP BY run_id
    ) f ON f.run_id=r.id
   WHERE target.company_id=$1 AND target.id=$2
     AND r.external_system='zeron-desktop' AND r.meta->>'provider'='omp'
     AND r.status IN ('success','error') AND r.finished_at IS NOT NULL
     AND (r.finished_at>now()-interval '7 days' OR f.latest IS NOT NULL)
     AND NULLIF(r.meta->>'model','') IS NOT NULL
   ORDER BY observed_at DESC,r.id DESC LIMIT 100
), settled AS (
  SELECT r.id,terminal.sequence
    FROM recent r JOIN company_terminal_receipts terminal
      ON terminal.company_id=r.company_id AND terminal.task_id=r.task_id
     AND terminal.run_id=r.id AND terminal.terminal_generation=r.terminal_generation
     AND terminal.terminal_state=r.state AND terminal.receipt_kind='terminal_settled'
   WHERE r.status='success' AND r.state IN ('done','closed') AND r.terminal_run_id=r.id
), actions AS (
  -- Match each system authorization to its own settlement. Missing evidence
  -- withholds a win without claiming that the operation failed.
  SELECT r.id AS run_id,
         bool_or(g.action='run_capability_action_settled'
                 AND g.payload->>'outcome' IN ('error','cancelled')) AS failed,
         bool_and(g.action='run_capability_action_allowed') AS pending
    FROM recent r JOIN governance_events g
      ON g.company_id=r.company_id AND g.payload->>'run_id'=r.id::text
   WHERE g.origin='system' AND g.subject_type='run_capability_action'
     AND g.action IN ('run_capability_action_allowed','run_capability_action_settled')
   GROUP BY r.id,g.subject_id,g.payload->>'binding_digest'
), observations AS (
  SELECT r.*,e.elapsed,e.cost,
         (r.status='error' OR e.failed OR q.verdict_state='fail'
          OR EXISTS (SELECT 1 FROM actions WHERE run_id=r.id AND failed)
          -- A correction made before this window still counts if the run
          -- itself finished recently.
          OR EXISTS (SELECT 1 FROM run_feedback_events f
                      WHERE f.company_id=r.company_id AND f.run_id=r.id
                        AND f.kind IN ('blocker','correction'))) IS TRUE AS negative,
         (r.status='success' AND e.turns>0 AND q.verdict_state='pass'
          AND EXISTS (SELECT 1 FROM settled WHERE id=r.id)
          -- One company prefix check covers every matched receipt in this snapshot.
          -- Withhold wins on a broken chain, retaining failures and corrections.
          AND (SELECT company_flywheel_verify_terminal_receipt_prefix($1,max(sequence)) FROM settled)
          AND NOT EXISTS (SELECT 1 FROM actions WHERE run_id=r.id AND pending)
          AND q.evaluator<>'live_scoring' AND q.expires_at>now()
          AND EXISTS (
            -- Only an independently measured business result for this run and
            -- an enabled company pack can earn a win. A new verdict actor
            -- cannot turn a live assessment into independent evidence.
            SELECT 1 FROM company_eval_runs v
            JOIN company_eval_packs p ON p.company_id=v.company_id AND p.enabled
             AND p.label=v.summary->>'task_label' AND p.scorer=v.summary->>'scorer'
           WHERE v.company_id=q.company_id AND v.id=q.eval_run_id
             AND v.passed AND v.n_tasks>0 AND v.mean_score>=v.pass_threshold AND v.mean_score>=p.threshold
             AND v.summary->>'evaluation_kind'='business_quality'
             AND v.candidate<>'live-signals' AND v.scorer_version NOT LIKE 'live-signals%'
             AND NOT EXISTS (
               SELECT 1 FROM company_run_quality_verdicts origin
                WHERE origin.company_id=q.company_id AND origin.run_id=q.run_id
                  AND origin.eval_run_id=v.id AND origin.evaluator='live_scoring'
             )
             AND v.scorer_version=q.scorer_version
             AND v.dataset_content_hash=q.dataset_content_hash
             AND v.dataset_content_hash=company_eval_dataset_content_hash(q.company_id)
             AND v.summary #>> '{subject,kind}'='agent_run'
             AND v.summary #>> '{subject,run_id}'=r.id::text
          )) AS verified
    FROM recent r
    LEFT JOIN LATERAL (
      SELECT * FROM company_run_quality_verdicts v
       WHERE v.company_id=r.company_id AND v.run_id=r.id
       ORDER BY v.recorded_at DESC,v.id DESC LIMIT 1
    ) q ON true
    CROSS JOIN LATERAL (
      SELECT count(*) AS turns,
             bool_or(event_type<>'runtime_turn_completed' OR error_code IS NOT NULL
                     OR effective_model IS DISTINCT FROM r.model) AS failed,
             CASE WHEN count(duration_ms)=count(*) THEN sum(duration_ms) END AS elapsed,
             CASE WHEN count(cost_usd)=count(*) THEN sum(cost_usd) END AS cost
        FROM run_execution_events
       WHERE company_id=r.company_id AND run_id=r.id
         AND event_type IN ('runtime_turn_completed','runtime_turn_failed','runtime_turn_cancelled')
    ) e
), outcomes AS (
  SELECT *, verified AND NOT negative AS win FROM observations
), stats AS (
  SELECT model, count(*) FILTER (WHERE win) AS wins,
         count(*) FILTER (WHERE negative) AS failures,
         (array_agg(negative ORDER BY observed_at DESC,id DESC)
             FILTER (WHERE verified OR negative))[1] AS last_failed,
         count(elapsed) FILTER (WHERE win) AS measured_ms_runs,
         count(cost) FILTER (WHERE win) AS measured_usd_runs,
         -- AVG alone silently drops unknowns. Compare only complete winning
         -- samples, independently for latency and cost, preserving true zeros.
         CASE WHEN bool_and(elapsed IS NOT NULL) FILTER (WHERE win)
              THEN avg(elapsed) FILTER (WHERE win) END AS mean_ms,
         CASE WHEN bool_and(cost IS NOT NULL) FILTER (WHERE win)
              THEN avg(cost) FILTER (WHERE win) END AS mean_usd
    FROM outcomes GROUP BY model
)
SELECT coalesce(jsonb_agg(to_jsonb(stats) ORDER BY model),'[]'::jsonb) FROM stats
