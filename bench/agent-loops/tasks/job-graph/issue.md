# One failed job makes the whole nightly run hang

When a job fails, `run()` never finishes: everything that depends on the failed job just
waits. Last night the run was still open in the morning. I would expect jobs that depend
on a failed one to be reported as skipped, and unrelated jobs to run as normal. The same
hang happens when someone makes two jobs depend on each other by accident.
