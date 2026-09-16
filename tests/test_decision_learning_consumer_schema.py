import pathlib
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATION = ROOT / "migrations" / "20260914030000__company_decision_learning_influences.sql"


class DecisionLearningConsumerSchemaTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sql = MIGRATION.read_text()

    def test_influence_is_bound_to_one_recommendation_and_improvement_episode(self):
        sql = self.sql
        self.assertIn("CREATE TABLE public.company_decision_learning_influences", sql)
        self.assertIn("recommendation_sequence", sql)
        self.assertIn("improvement_episode_id", sql)
        self.assertIn("target_policy_ref", sql)
        self.assertIn("change_summary", sql)

    def test_qualification_requires_evaluation_promotion_and_observed_successor(self):
        sql = self.sql
        self.assertIn("company_improvement_evaluation_bindings", sql)
        self.assertIn("company_improvement_promotion_bindings", sql)
        self.assertIn("company_improvement_successor_bindings", sql)
        self.assertIn("source_eval_run_id", sql)
        self.assertIn("source_promotion_id", sql)
        self.assertIn("(evaluation.source_document ->> 'passed')::boolean", sql)
        self.assertIn("evaluation.bound_by <> episode.opened_by", sql)
        self.assertIn("promotion.source_document ->> 'verifier'", sql)

    def test_attribution_seals_the_learning_document_identity(self):
        self.assertIn("source_learning_document_digest", self.sql)

    def test_influence_is_append_only_tenant_isolated_and_non_authoritative(self):
        sql = self.sql
        table = "company_decision_learning_influences"
        self.assertIn(f"ALTER TABLE public.{table} ENABLE ROW LEVEL SECURITY", sql)
        self.assertIn(f"ALTER TABLE public.{table} FORCE ROW LEVEL SECURITY", sql)
        self.assertIn(f"CREATE POLICY {table}_tenant_isolation", sql)
        self.assertIn(f"CREATE TRIGGER {table}_append_only", sql)
        self.assertIn("SECURITY INVOKER", sql)
        self.assertIn("SET search_path = pg_catalog, public", sql)
        self.assertNotIn("has_execution_authority", sql)
        self.assertNotIn("has_promotion_authority", sql)


if __name__ == "__main__":
    unittest.main()
