SELECT task_id, run_id, dispatch_generation, run_status, tool_calls,
                  log_tail, finished_at, updated_at
             FROM task_run_snapshots
            WHERE company_id=$1 AND task_id=$2