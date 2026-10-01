#!/usr/bin/env bash
# Prove migrations/20261001060000__company_journal_hash_chain.sql on a scratch
# database replayed from the full migration chain, without building the Rust
# crate. Prints PASS/FAIL per check and exits non-zero on any failure.
#
#   scripts/company-journal-proof.sh            # build base, test, drop both
#   KEEP_BASE=1 scripts/company-journal-proof.sh  # keep the base for reruns
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PSQL="${PSQL:-$(command -v psql || echo /opt/homebrew/Cellar/postgresql@16/16.14/bin/psql)}"
SERVER="${JOURNAL_PROOF_SERVER:-postgres://hsm:hsm@127.0.0.1:5499}"
BASE_DB="_sqlx_test_journal_base"
TEST_DB="_sqlx_test_journal_$$"
TARGET="20261001060000__company_journal_hash_chain.sql"
failures=0

admin() { "$PSQL" "$SERVER/postgres" -X -v ON_ERROR_STOP=1 -q -c "$1"; }
on() { "$PSQL" "$SERVER/$1" -X -v ON_ERROR_STOP=1 -q -At -c "$2"; }
check() {
  local name="$1" got="$2" want="$3"
  if [[ "$got" == "$want" ]]; then echo "PASS $name"; else echo "FAIL $name: got [$got] want [$want]"; failures=$((failures + 1)); fi
}

cleanup() {
  admin "DROP DATABASE IF EXISTS $TEST_DB" >/dev/null 2>&1 || true
  if [[ -z "${KEEP_BASE:-}" ]]; then admin "DROP DATABASE IF EXISTS $BASE_DB" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT

if ! on postgres "SELECT 1 FROM pg_database WHERE datname='$BASE_DB'" | grep -q 1; then
  admin "CREATE DATABASE $BASE_DB TEMPLATE template0"
  for file in "$ROOT"/migrations/*.sql; do
    name="$(basename "$file")"
    [[ "$name" < "$TARGET" ]] || continue
    # Another change may be adding 20261001050000 concurrently; the journal
    # does not depend on it.
    [[ "$name" == 20261001050000__* ]] && continue
    "$PSQL" "$SERVER/$BASE_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null \
      || { echo "FAIL base chain at $name"; exit 1; }
  done
  # A company that exists before journaling starts, with prior ledger rows.
  on "$BASE_DB" "INSERT INTO companies(id,slug,display_name) VALUES('00000000-0000-0000-0000-0000000000a1','journal-before','Before')"
  on "$BASE_DB" "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES('00000000-0000-0000-0000-0000000000a1','owner','seeded_before','task','t1','{}'),('00000000-0000-0000-0000-0000000000a1','owner','seeded_before','task','t2','{}')"
fi

admin "CREATE DATABASE $TEST_DB TEMPLATE $BASE_DB"
# Only this change's migrations; files written concurrently by other changes
# are proven by their own scripts.
for name in "$TARGET" 20261001070000__chat_transcript_append_only.sql 20261001100000__human_only_decisions.sql; do
  file="$ROOT/migrations/$name"
  "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null \
    || { echo "FAIL $name did not apply"; exit 1; }
done
echo "PASS journal and transcript migrations apply on the full chain"

A='00000000-0000-0000-0000-0000000000a1'
check "pre-existing company has a baseline" \
  "$(on "$TEST_DB" "SELECT seq||':'||source_table FROM company_journal_entries WHERE company_id='$A'")" "1:journal_baseline"
check "baseline counts the rows that existed before journaling" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_pending WHERE company_id='$A'")" "0"

B="$(on "$TEST_DB" "INSERT INTO companies(slug,display_name) VALUES('journal-after','After') RETURNING id")"
check "new company gets a baseline at creation" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries WHERE company_id='$B' AND seq=1")" "1"

on "$TEST_DB" "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) SELECT '$B','owner','journal_probe','task','t'||g,jsonb_build_object('n',g) FROM generate_series(1,5) g" >/dev/null
check "ledger inserts enqueue in the writer's transaction" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_pending WHERE company_id='$B' AND source_table='governance_events_stored'")" "5"

# Creating the company also wrote its own ledger events; all of them seal.
PENDING="$(on "$TEST_DB" "SELECT count(*) FROM company_journal_pending WHERE company_id='$B'")"
check "seal moves every pending row onto the chain" \
  "$(on "$TEST_DB" "SELECT sealed||':'||head_seq FROM company_journal_seal('$B', 100)")" "$PENDING:$((PENDING + 1))"
check "pending is empty after sealing" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_pending WHERE company_id='$B'")" "0"
check "every link verifies" \
  "$(on "$TEST_DB" "SELECT COALESCE(company_journal_verify_links('$B', 1, 1000000)::text, 'ok')")" "ok"
check "every source digest matches its entry" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries e WHERE e.company_id='$B' AND e.seq>1 AND company_journal_source_digest(e.company_id,e.source_table,e.source_id,e.entry_keys) IS DISTINCT FROM e.entry_digest")" "0"

on "$TEST_DB" "ALTER TABLE governance_events_stored ADD COLUMN journal_probe_extra TEXT DEFAULT 'later'" >/dev/null
check "a later ADD COLUMN does not invalidate old digests" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries e WHERE e.company_id='$B' AND e.seq>1 AND company_journal_source_digest(e.company_id,e.source_table,e.source_id,e.entry_keys) IS DISTINCT FROM e.entry_digest")" "0"

refusal="$(on "$TEST_DB" "DO \$\$ BEGIN UPDATE company_journal_entries SET entry_hash=repeat('f',64) WHERE company_id='$B' AND seq=3; RAISE NOTICE 'not refused'; EXCEPTION WHEN check_violation THEN RAISE NOTICE 'refused'; END \$\$" 2>&1 | grep -o 'refused\|not refused' | tail -1)"
check "journal entries are append-only" "$refusal" "refused"

# Tamper with a ledger row the way only someone bypassing its guard could.
on "$TEST_DB" "ALTER TABLE governance_events_stored DISABLE TRIGGER USER; UPDATE governance_events_stored SET action='rewritten' WHERE company_id='$B' AND subject_id='t3'; ALTER TABLE governance_events_stored ENABLE TRIGGER USER;" >/dev/null
check "a rewritten ledger row is detected" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries e WHERE e.company_id='$B' AND e.seq>1 AND company_journal_source_digest(e.company_id,e.source_table,e.source_id,e.entry_keys) IS DISTINCT FROM e.entry_digest")" "1"

# Tamper with the chain itself, bypassing its guard.
on "$TEST_DB" "ALTER TABLE company_journal_entries DISABLE TRIGGER company_journal_entries_append_only; UPDATE company_journal_entries SET entry_digest=repeat('a',64) WHERE company_id='$B' AND seq=4; ALTER TABLE company_journal_entries ENABLE TRIGGER company_journal_entries_append_only;" >/dev/null
check "a rewritten journal entry breaks its link" \
  "$(on "$TEST_DB" "SELECT company_journal_verify_links('$B', 1, 1000000)")" "4"

T="$(on "$TEST_DB" "INSERT INTO chat_threads(company_id,actor) VALUES('$B','owner') RETURNING id")"
on "$TEST_DB" "INSERT INTO chat_thread_messages(thread_id,role,content) VALUES('$T','user','send the invoice'),('$T','assistant','queued for approval')" >/dev/null
check "transcript messages are journaled under their thread's company" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_pending WHERE company_id='$B' AND source_table='chat_thread_messages'")" "2"
on "$TEST_DB" "SELECT * FROM company_journal_seal('$B', 100)" >/dev/null
check "a sealed transcript message re-digests through its thread" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries e WHERE e.company_id='$B' AND e.source_table='chat_thread_messages' AND company_journal_source_digest(e.company_id,e.source_table,e.source_id,e.entry_keys) = e.entry_digest")" "2"
edit="$(on "$TEST_DB" "DO \$\$ BEGIN UPDATE chat_thread_messages SET content='edited' WHERE thread_id='$T'; RAISE NOTICE 'not refused'; EXCEPTION WHEN check_violation THEN RAISE NOTICE 'refused'; END \$\$" 2>&1 | grep -o 'refused\|not refused' | tail -1)"
check "transcript messages cannot be edited" "$edit" "refused"
on "$TEST_DB" "DELETE FROM chat_threads WHERE id='$T'" >/dev/null
check "deleting a thread still removes its messages" \
  "$(on "$TEST_DB" "SELECT count(*) FROM chat_thread_messages WHERE thread_id='$T'")" "0"

# Human-only decisions, enforced by the decision tables themselves.
on "$TEST_DB" "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES('$B','sales-bot','member','active','claude'),('$B','alice','member','active',NULL)" >/dev/null
APPROVAL="$(on "$TEST_DB" "INSERT INTO company_approval_requests(company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,status,requested_by) VALUES('$B','agent_tool_calls','high','tool_call','tool_call','approval:v1:probe','{}','pending','run:00000000-0000-0000-0000-000000000001') RETURNING id")"
by_agent="$(on "$TEST_DB" "DO \$\$ BEGIN UPDATE company_approval_requests SET status='approved', decided_by='sales-bot', decided_at=now() WHERE id='$APPROVAL'; RAISE NOTICE 'not refused'; EXCEPTION WHEN check_violation THEN RAISE NOTICE 'refused'; END \$\$" 2>&1 | grep -o 'refused\|not refused' | tail -1)"
check "a model-backed agent cannot record an approval decision" "$by_agent" "refused"
by_run="$(on "$TEST_DB" "DO \$\$ BEGIN UPDATE company_approval_requests SET status='approved', decided_by='run:00000000-0000-0000-0000-000000000009', decided_at=now() WHERE id='$APPROVAL'; RAISE NOTICE 'not refused'; EXCEPTION WHEN check_violation THEN RAISE NOTICE 'refused'; END \$\$" 2>&1 | grep -o 'refused\|not refused' | tail -1)"
check "a run identity cannot record an approval decision" "$by_run" "refused"
on "$TEST_DB" "UPDATE company_approval_requests SET status='approved', decided_by='alice', decided_at=now() WHERE id='$APPROVAL'" >/dev/null
check "a person can record an approval decision" \
  "$(on "$TEST_DB" "SELECT decided_by FROM company_approval_requests WHERE id='$APPROVAL'")" "alice"
on "$TEST_DB" "UPDATE company_approval_requests SET status='consumed', consumed_at=now() WHERE id='$APPROVAL'" >/dev/null
check "consuming a grant is not a new decision" \
  "$(on "$TEST_DB" "SELECT status FROM company_approval_requests WHERE id='$APPROVAL'")" "consumed"
check "every decision table carries the human-only trigger" \
  "$(on "$TEST_DB" "SELECT count(*) FROM pg_trigger WHERE tgname='company_human_only_decider'")" "11"

on "$TEST_DB" "DELETE FROM companies WHERE id='$B'" >/dev/null
check "company erasure cascades through the journal" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_entries WHERE company_id='$B'")" "0"

check "every journaled ledger has the enqueue trigger" \
  "$(on "$TEST_DB" "SELECT count(*) FROM company_journal_tables j WHERE NOT EXISTS (SELECT 1 FROM pg_trigger t WHERE t.tgrelid=to_regclass('public.'||j.table_name) AND t.tgname='company_journal_enqueue')")" "0"

if (( failures > 0 )); then echo "$failures check(s) failed"; exit 1; fi
echo "all journal checks passed"
