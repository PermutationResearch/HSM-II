SELECT snapshot.task_id, snapshot.run_id, snapshot.dispatch_generation,
                  snapshot.run_status, snapshot.tool_calls,
                  snapshot.log_tail, snapshot.finished_at, snapshot.updated_at
           FROM task_run_snapshots snapshot
           JOIN tasks task
             ON task.company_id=snapshot.company_id
            AND task.id=snapshot.task_id
           WHERE snapshot.company_id = $1
             AND snapshot.task_id=ANY($2)
           AND (
                 task.state NOT IN ('done','closed')
                 OR snapshot.run_id=task.terminal_run_id
                 -- Older terminal settlements can have a durable snapshot
                 -- before the task projection receives terminal_run_id. Keep
                 -- that one-per-task snapshot visible so worker pollers and
                 -- operators can still read the verified terminal result.
                 OR task.terminal_run_id IS NULL
             )