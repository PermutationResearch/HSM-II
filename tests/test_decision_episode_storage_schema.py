import pathlib
import re
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATION = ROOT / "migrations" / "20260912010000__company_decision_episodes.sql"
ACTION_BINDING_MIGRATION = (
    ROOT / "migrations" / "20260914010000__company_decision_action_bindings.sql"
)


class DecisionEpisodeStorageSchemaTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sql = MIGRATION.read_text()
        cls.action_binding_sql = ACTION_BINDING_MIGRATION.read_text()

    def test_registry_and_event_stream_are_tenant_scoped(self):
        sql = self.sql
        self.assertIn("CREATE TABLE public.company_decision_episodes", sql)
        self.assertIn("PRIMARY KEY (company_id, id)", sql)
        self.assertIn("UNIQUE (company_id, decision_key)", sql)
        self.assertRegex(
            sql,
            re.compile(
                r"FOREIGN KEY \(company_id, task_id\).*?REFERENCES public\.tasks \(company_id, id\)",
                re.DOTALL,
            ),
        )
        self.assertRegex(
            sql,
            re.compile(
                r"FOREIGN KEY \(company_id, goal_id\).*?REFERENCES public\.goals \(company_id, id\)",
                re.DOTALL,
            ),
        )
        self.assertIn("CREATE TABLE public.company_decision_episode_events", sql)
        self.assertIn("PRIMARY KEY (company_id, episode_id, sequence)", sql)
        self.assertIn("CHECK (sequence > 0)", sql)
        self.assertIn("company_decision_episodes(company_id, outcome_horizon_at, id)", sql)
        self.assertIn("CREATE TABLE public.company_decision_outcome_requests", sql)
        self.assertIn("PRIMARY KEY (company_id, episode_id)", sql)
        self.assertIn("request_key = 'decision-outcome:' || episode_id::text", sql)
        self.assertIn("CHECK (requested_at >= due_at)", sql)
        self.assertIn("CREATE TRIGGER company_decision_outcome_requests_validate", sql)
        self.assertIn("outcome request requires a resolved decision", sql)
        self.assertIn("outcome request cannot follow terminal outcome evidence", sql)
        self.assertRegex(
            sql,
            re.compile(
                r"company_decision_outcome_request_root_fk.*?FOREIGN KEY \(company_id, episode_id\).*?REFERENCES public\.company_decision_episodes\(company_id, id\)",
                re.DOTALL,
            ),
        )

    def test_ledgers_are_append_only_and_rls_guarded(self):
        sql = self.sql
        for table in (
            "company_decision_episodes",
            "company_decision_episode_events",
            "company_decision_outcome_requests",
        ):
            self.assertIn(f"ALTER TABLE public.{table} ENABLE ROW LEVEL SECURITY", sql)
            self.assertIn(f"ALTER TABLE public.{table} FORCE ROW LEVEL SECURITY", sql)
            self.assertIn(f"CREATE POLICY {table}_tenant_isolation", sql)
            self.assertRegex(
                sql,
                re.compile(
                    rf"CREATE TRIGGER {table}_append_only.*?BEFORE UPDATE OR DELETE.*?ON public\.{table}",
                    re.DOTALL,
                ),
            )

    def test_documents_and_hashes_have_shape_checks(self):
        sql = self.sql
        self.assertIn("hsm.company_os.decision_episode.v1", sql)
        self.assertGreaterEqual(sql.count("char_length(open_digest) = 71"), 1)
        self.assertGreaterEqual(sql.count("char_length(event_hash) = 71"), 1)
        self.assertIn("previous_event_hash IS NULL", sql)
        self.assertIn("previous_event_hash IS NOT NULL", sql)

    def test_action_bindings_reference_existing_execution_truth(self):
        sql = self.action_binding_sql
        self.assertIn("CREATE TABLE public.company_decision_execution_bindings", sql)
        self.assertIn("CREATE TABLE public.company_decision_settlement_bindings", sql)
        self.assertIn("company_command_execution_receipts", sql)
        self.assertIn("company_tool_execution_events", sql)
        self.assertIn("decision execution binding requires a resolved decision", sql)
        self.assertIn("decision settlement requires governed tool evidence", sql)
        self.assertIn("company_decision_execution_bindings_append_only", sql)
        self.assertIn("company_decision_settlement_bindings_append_only", sql)
        self.assertIn(
            "company_decision_execution_bindings_tenant_isolation",
            sql,
        )
        self.assertIn(
            "company_decision_settlement_bindings_tenant_isolation",
            sql,
        )
        self.assertNotIn("company_approval_requests", sql)

    def test_action_binding_validators_use_fixed_invoker_context(self):
        sql = self.action_binding_sql
        self.assertEqual(sql.count("SECURITY INVOKER"), 2)
        self.assertEqual(sql.count("SET search_path = pg_catalog, public"), 2)
        self.assertEqual(sql.count("pg_catalog.sha256("), 2)
        self.assertNotIn("public.sha256(", sql)


if __name__ == "__main__":
    unittest.main()
