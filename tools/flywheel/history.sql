-- Takes br's gate history out of its database, for `flywheel gate import`:
--   sqlite3 -readonly -json .beads/beads.db < history.sql > rows.json
select h.*, (select count(*) from events e where e.issue_id = h.issue_id and e.event_type = 'status_changed') as current_revision
from gate_result_history h order by h.id;
