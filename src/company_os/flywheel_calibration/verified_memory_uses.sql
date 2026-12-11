verified_memory_uses AS (
    SELECT event.id, event.created_at, event.payload,
           terminal.id AS terminal_receipt_id,
           event.payload->>'memory_id' AS memory_id,
           event.payload->>'version' AS memory_version
      FROM public.governance_events event
      CROSS JOIN calibration_window bounds
      CROSS JOIN (
          SELECT '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' AS uuid_pattern
      ) format
      JOIN public.company_terminal_receipts terminal
        ON terminal.company_id = event.company_id
       AND terminal.id = CASE
             WHEN event.payload->>'terminal_receipt_id' ~ format.uuid_pattern
             THEN (event.payload->>'terminal_receipt_id')::uuid
           END
       AND event.payload->'task_id' = to_jsonb(terminal.task_id)
       AND event.payload->'terminal_generation' = to_jsonb(terminal.terminal_generation)
       AND event.payload->'terminal_receipt_hash' = to_jsonb(terminal.receipt_hash)
       AND event.payload->'run_id' = COALESCE(to_jsonb(terminal.run_id), 'null'::jsonb)
      JOIN public.tasks task
        ON task.company_id = terminal.company_id AND task.id = terminal.task_id
       AND task.terminal_generation = terminal.terminal_generation
       AND task.terminal_run_id IS NOT DISTINCT FROM terminal.run_id
       AND task.state = terminal.terminal_state AND task.state IN ('done', 'closed')
     WHERE event.company_id = $1
       AND event.action = 'memory_retrieval_use_verified' AND event.origin = 'system'
       AND event.subject_type = 'decision_episode'
       AND event.subject_id = event.payload->>'episode_id'
       AND event.subject_id ~ format.uuid_pattern
       AND event.payload->>'inference_receipt_id' ~ format.uuid_pattern
       AND event.payload->>'observation_id' ~ format.uuid_pattern
       AND event.payload->>'memory_id' ~ format.uuid_pattern
       AND jsonb_typeof(event.payload->'recommendation_sequence') = 'number'
       AND event.payload->>'recommendation_sequence' ~ '^[1-9][0-9]*$'
       AND jsonb_typeof(event.payload->'version') = 'number'
       AND event.payload->>'version' ~ '^[1-9][0-9]*$'
       AND event.payload->>'content_digest' ~ '^sha256:[0-9a-f]{64}$'
       AND event.created_at BETWEEN bounds.since AND bounds.as_of
       AND terminal.receipt_kind = 'terminal_settled'
       AND NOT EXISTS (
           SELECT 1 FROM public.company_terminal_receipts newer
            WHERE newer.company_id = terminal.company_id AND newer.task_id = terminal.task_id
              AND newer.terminal_generation = terminal.terminal_generation
              AND newer.sequence > terminal.sequence
       )
)
