# job-graph

`run(jobs, { limit })` runs jobs in dependency order, at most `limit` at a time (default 2).
`jobs` maps a name to `{ needs: [names], work: async () => value }`. The promise resolves
to `{ name: { status, value | error } }` with a status of `done`, `failed` or `skipped`.
A job whose dependency did not finish as `done` is skipped, directly or indirectly, and its
work never starts. A missing dependency or a cycle rejects before any work starts.
