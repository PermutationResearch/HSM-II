import pathlib
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATION = ROOT / "migrations" / "20260914020000__company_improvement_episodes.sql"


class ImprovementEpisodeStorageSchemaTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sql = MIGRATION.read_text()

    def test_root_is_bound_to_decision_outcome_and_learning_proposal(self):
        sql = self.sql
        self.assertIn("CREATE TABLE public.company_improvement_episodes", sql)
        self.assertIn("source_outcome_observation_id", sql)
        self.assertIn("learning_proposal_id", sql)
        self.assertIn("source_learning_event_hash", sql)
        self.assertIn("self_improvement_proposals", sql)

    def test_evaluation_promotion_and_successor_remain_distinct(self):
        sql = self.sql
        self.assertIn("CREATE TABLE public.company_improvement_evaluation_bindings", sql)
        self.assertIn("CREATE TABLE public.company_improvement_promotion_bindings", sql)
        self.assertIn("CREATE TABLE public.company_improvement_successor_bindings", sql)
        self.assertIn("si_eval_runs", sql)
        self.assertIn("trace_skill_promotions", sql)
        self.assertIn("company_observed_si_cycles", sql)

    def test_every_ledger_is_append_only_and_tenant_isolated(self):
        sql = self.sql
        for table in (
            "company_improvement_episodes",
            "company_improvement_evaluation_bindings",
            "company_improvement_promotion_bindings",
            "company_improvement_successor_bindings",
        ):
            self.assertIn(f"ALTER TABLE public.{table} ENABLE ROW LEVEL SECURITY", sql)
            self.assertIn(f"ALTER TABLE public.{table} FORCE ROW LEVEL SECURITY", sql)
            self.assertIn(f"CREATE POLICY {table}_tenant_isolation", sql)
            self.assertIn(f"CREATE TRIGGER {table}_append_only", sql)

    def test_canonical_validation_runs_as_invoker_with_a_fixed_search_path(self):
        sql = self.sql
        self.assertEqual(sql.count("SECURITY INVOKER"), 4)
        self.assertEqual(sql.count("SET search_path = pg_catalog, public"), 4)
        self.assertGreaterEqual(sql.count("pg_catalog.sha256("), 4)
        self.assertNotIn("has_promotion_authority", sql)


if __name__ == "__main__":
    unittest.main()
