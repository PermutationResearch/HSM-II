#!/usr/bin/env python3
"""Execute five synthetic property questions through compiler-owned SQL.

First run the property Rust tests with HSM_PROPERTY_TEST_FIXTURE_PATH pointing
at a private output file, ordinary Cargo and all four wrappers empty. Pass that
file as HSM_PROPERTY_SQL_FIXTURE; pass the built CLI via HSM_GOVERNED_COMPILER_BIN
for the shared owned-cluster helper's executable preflight. No build is invoked
here and no live connection strings are read. The expected computed values below
are hand literals; only documentary input observations are selected from fixture.
"""

import json
import os
from pathlib import Path
import unittest

from postgres_correctness import PostgresCorrectness as OwnedPostgres


class PropertyPostgres(unittest.TestCase):
    maxDiff = None
    command = classmethod(OwnedPostgres.command.__func__)
    psql = classmethod(OwnedPostgres.psql.__func__)
    stop_postgres = classmethod(OwnedPostgres.stop_postgres.__func__)

    @classmethod
    def setUpClass(cls):
        OwnedPostgres.setUpClass.__func__(cls)
        cls.fixture = json.loads(Path(os.environ["HSM_PROPERTY_SQL_FIXTURE"]).read_text())

    def setUp(self):
        self.psql("DROP SCHEMA public CASCADE; CREATE SCHEMA public; "
                  "CREATE TABLE company_business_source_snapshots(" 
                  "company_id uuid,source_id uuid,id uuid,captured_at timestamptz,manifest jsonb);")
        source = json.dumps({"property_evidence": self.fixture["source"]}).replace("'", "''")
        self.psql("INSERT INTO company_business_source_snapshots VALUES "
                  "('00000000-0000-0000-0000-000000000001',"
                  "'00000000-0000-0000-0000-000000000002',"
                  "'00000000-0000-0000-0000-000000000003',"
                  f"'2026-01-03T00:00:00Z','{source}'::jsonb);")

    def execute(self, kind, overrides=None):
        case = next(value for value in self.fixture["cases"]
                    if value["request"]["query"]["question"]["kind"] == kind)
        candidate = case["candidate"]
        parameters = {**candidate["parameters"], **(overrides or {})}
        arguments = ",".join("'" + parameters[name].replace("'", "''") + "'"
                             for name in candidate["query_definition"]["parameter_order"])
        sql = candidate["query_definition"]["sql_text"]
        result = self.psql("PREPARE property_query(text,text,text,text,text) AS "
                           "SELECT COALESCE(jsonb_agg(to_jsonb(r)),'[]'::jsonb) "
                           f"FROM ({sql}) r; EXECUTE property_query({arguments});")
        return json.loads(result)

    def expected(self, kind):
        source = self.fixture["source"]
        answer = {"kind": kind, "building_key": "building-sample"}
        for name in ["invoice_revisions", "payment_acknowledgments", "intercom_observations",
                     "incident_associations", "insurer_claims", "broker_statements",
                     "heating_annexes", "currency_totals", "payment_comparisons"]:
            answer[name] = []
        for name in ["matched_unit_count", "broker_incident_reference_count",
                     "insurer_claim_reference_count", "annex_distinct_unit_count"]:
            answer[name] = None
        answer["refusals"] = []
        if kind in ("invoice_payment_review", "selected_invoice_reconciliation"):
            answer["invoice_revisions"] = source["invoice_revisions"]
            answer["payment_acknowledgments"] = source["payment_acknowledgments"]
            answer["currency_totals"] = [{"currency": "CAD", "invoice_face_total": "10.1",
                                           "acknowledged_payment_total": "11.1",
                                           "reported_invoice_balance_total": "0"}]
            answer["payment_comparisons"] = [{
                "invoice": {"supplier_key": "supplier-sample", "invoice_number": "INV-SAMPLE"},
                "invoice_revision": 1, "payment_observation_id": "payment-observation",
                "face_total": "10.10", "payment_amount": "11.10",
                "numeric_amount_difference": "1", "effective_payment_currency": "CAD",
                "payment_currency_basis": "linked_invoice_face", "difference_currency": "CAD",
                "reported_status": "invoice_reported_paid", "reported_invoice_balance": "0.00"}]
            answer["refusals"] = ["amount_difference_cause_not_established", "bank_settlement_not_verified",
                                   "no_fresh_payable_inferred", "payer_authority_not_established",
                                   "physical_cash_not_verified", "vendor_wide_balance_not_established"]
        elif kind == "dated_intercom_observations":
            answer["intercom_observations"] = source["intercom_observations"]
            answer["refusals"] = ["current_pending_count_not_established"]
        elif kind == "incident_associations":
            answer["incident_associations"] = source["incident_associations"]
            answer["insurer_claims"] = source["insurer_claims"]
            answer["matched_unit_count"] = 1
            answer["broker_incident_reference_count"] = 1
            answer["insurer_claim_reference_count"] = 1
            answer["refusals"] = ["current_open_claim_count_not_established"]
        elif kind == "heating_annex_coverage":
            answer["heating_annexes"] = source["heating_annexes"]
            answer["annex_distinct_unit_count"] = 2
        return answer

    def test_all_five_supported_answers_match_full_independent_gold(self):
        for kind in ["selected_invoice_reconciliation", "invoice_payment_review",
                     "dated_intercom_observations", "incident_associations", "heating_annex_coverage"]:
            with self.subTest(kind=kind):
                rows = self.execute(kind)
                self.assertEqual(len(rows), 1)
                self.assertEqual(rows[0]["answer"], self.expected(kind))
                self.assertIsNotNone(rows[0]["as_of"])

    def test_all_four_snapshot_scope_predicates_are_enforced(self):
        for key, value in [("company_id", "00000000-0000-0000-0000-000000000004"),
                           ("source_id", "00000000-0000-0000-0000-000000000004"),
                           ("snapshot_id", "00000000-0000-0000-0000-000000000004"),
                           ("building_key", "another-building")]:
            with self.subTest(key=key):
                self.assertEqual(self.execute("incident_associations", {key: value}), [])


if __name__ == "__main__":
    # Explicit suite avoids collecting the shared cluster helper's order-domain tests.
    unittest.main(defaultTest="PropertyPostgres", verbosity=2)
