-- Make unified company search answerable in Postgres instead of in the console.
--
-- WHAT WAS ACTUALLY WRONG. `web/company-console/app/api/company-search/route.ts`
-- fans out to eight list endpoints and filters the results in JavaScript. Those
-- endpoints are paginated: tasks default to 100 rows, agents and memory cap at
-- 200. So on a company with 500 tasks the search silently cannot see 400 of
-- them, and returns an authoritative-looking empty result. That is worse than
-- having no search, because the operator believes the answer.
--
-- WHY EXPRESSION INDEXES AND NOT tsvector COLUMNS. `20260407100000` already
-- established the pattern for `company_memory_entries`: a GIN index over an
-- inline `to_tsvector('english', coalesce(a,'') || ' ' || coalesce(b,''))`
-- expression, queried with `plainto_tsquery` and an `ILIKE` fallback. Following
-- it costs no schema change on six live tables — these are additive indexes,
-- nothing acquires a column, no view has to be recreated, and no writer changes
-- shape. A generated tsvector column would be faster to rank but would mean
-- ALTERing `tasks`, which every one of 393 call sites reads.
--
-- The expression in each index must match the query byte for byte or Postgres
-- will not use it. `company_search.rs` builds these same strings from one
-- shared constant per kind for that reason.
--
-- CONCURRENTLY IS DELIBERATELY NOT USED. sqlx runs each migration inside a
-- transaction and `CREATE INDEX CONCURRENTLY` cannot run in one. These tables
-- are small enough in every deployment we have (largest observed: 495 agents)
-- that a brief ACCESS SHARE-blocking build is the cheaper trade against a
-- migration path that has to be split and hand-driven.

-- ── tasks: the primary thing an operator searches for ───────────────────────
CREATE INDEX IF NOT EXISTS idx_tasks_company_fts ON public.tasks
USING gin (
  to_tsvector(
    'english',
    coalesce(title, '') || ' ' || coalesce(specification, '') || ' ' || coalesce(status_reason, '')
  )
);

-- Company scoping is applied before ranking on every search query, and these
-- tables are read far more often by company than globally.
CREATE INDEX IF NOT EXISTS idx_tasks_company_updated ON public.tasks (company_id, updated_at DESC);

-- ── agents: name, job title, briefing, declared capabilities ────────────────
CREATE INDEX IF NOT EXISTS idx_company_agents_fts ON public.company_agents
USING gin (
  to_tsvector(
    'english',
    coalesce(name, '') || ' ' || coalesce(role, '') || ' ' || coalesce(title, '') || ' '
      || coalesce(briefing, '') || ' ' || coalesce(capabilities, '')
  )
);

-- ── projects and goals: both title + description ────────────────────────────
CREATE INDEX IF NOT EXISTS idx_projects_fts ON public.projects
USING gin (
  to_tsvector('english', coalesce(title, '') || ' ' || coalesce(description, ''))
);

CREATE INDEX IF NOT EXISTS idx_goals_fts ON public.goals
USING gin (
  to_tsvector('english', coalesce(title, '') || ' ' || coalesce(description, ''))
);

-- ── agent runs: the summary is what an operator recognises a run by ─────────
--
-- Indexed on `agent_runs_stored`, NOT `agent_runs`. The latter is a
-- retention-filtering VIEW (20260801070000 did to runs what it did to memory:
-- renamed the table to `_stored` and put a view in its place), and Postgres
-- rejects an index on a view outright — 42809, "cannot create index on
-- relation". Reads still go through the view, so search keeps the retention
-- filter; the planner expands the view and uses this index on the base table.
--
-- Worth stating because `information_schema.columns` lists views and tables
-- identically, so column-level inspection cannot tell you which one you have.
-- `pg_class.relkind` can.
CREATE INDEX IF NOT EXISTS idx_agent_runs_fts ON public.agent_runs_stored
USING gin (
  to_tsvector('english', coalesce(summary, '') || ' ' || coalesce(external_run_id, ''))
);

-- `company_memory_entries` is the same shape — a view over
-- `company_memory_entries_stored` — and already carries `idx_company_memory_fts`
-- from 20260407100000, created while it was still a table, so the index now
-- sits on the base table exactly where it needs to be. Unified search reuses it
-- rather than building a second index over the same expression.
