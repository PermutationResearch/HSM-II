-- Close the task-state vocabulary at the database.
--
-- tasks.state was free text. Twenty-plus Rust files wrote it as string
-- literals, and the Rust enum (hsm_core::TaskState) did not even name
-- 'close_pending', which the worker lane writes. The single authority is now
-- src/company_os/task_state.rs; this CHECK is the database half of it and
-- fails closed on any spelling that module does not know.
--
-- The vocabulary is exactly what the code writes today (audited 2026-09-01
-- against src/ and a live database). Adding a state means editing the Rust
-- module, its transition table, and this constraint together.

DO $tasks_state_vocabulary$
DECLARE
    stray_count BIGINT;
    stray_sample TEXT;
BEGIN
    SELECT count(*), string_agg(DISTINCT state, ', ')
    INTO stray_count, stray_sample
    FROM tasks
    WHERE state NOT IN (
        'open', 'in_progress', 'blocked', 'waiting_admin',
        'close_pending', 'done', 'closed', 'cancelled'
    );
    IF stray_count > 0 THEN
        RAISE EXCEPTION
            'tasks.state has % row(s) outside the closed vocabulary (%); repair before applying the constraint',
            stray_count, stray_sample;
    END IF;
END
$tasks_state_vocabulary$;

ALTER TABLE tasks
    ADD CONSTRAINT tasks_state_chk CHECK (
        state IN (
            'open', 'in_progress', 'blocked', 'waiting_admin',
            'close_pending', 'done', 'closed', 'cancelled'
        )
    );
