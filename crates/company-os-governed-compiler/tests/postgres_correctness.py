#!/usr/bin/env python3
"""Execute compiler SQL against an owned PostgreSQL cluster and fixed oracles.

Build the compiler first with ordinary Cargo, HSM_CARGO_ENGINE=cargo, and all
four outer/workspace compiler-wrapper variables explicitly empty. The crate
README has the exact command-scoped verification commands. This runner never
invokes Cargo or builds a CLI. HSM_GOVERNED_COMPILER_BIN selects the executable
and must be explicit after building in a separate target; its default is the
repository target/debug/company-os-governed-compiler. HSM_TEST_PG_BIN selects a
PostgreSQL 16+ bin directory. No connection string is read, and PostgreSQL
listens only on our Unix socket.
"""

import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = Path(__file__).with_name("fixtures") / "orders.sql"
COMPANY = "10000000-0000-0000-0000-000000000001"
SOURCE = "20000000-0000-0000-0000-000000000001"
OTHER_SOURCE = "20000000-0000-0000-0000-000000000002"
OTHER_COMPANY = "10000000-0000-0000-0000-000000000002"
OTHER_TENANT_SOURCE = "20000000-0000-0000-0000-000000000003"


def clean_environment():
    """Retain OS process essentials, never ambient database credentials/config."""
    allowed = ("PATH", "HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL")
    return {key: os.environ[key] for key in allowed if key in os.environ}


def sql_literal(value):
    if value is None:
        return "NULL"
    if isinstance(value, bool):
        return "TRUE" if value else "FALSE"
    if isinstance(value, (int, float)):
        return str(value)
    if not isinstance(value, str):
        raise AssertionError(f"unsupported bound fixture parameter: {type(value)}")
    return "'" + value.replace("'", "''") + "'"


class PostgresCorrectness(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = Path(os.environ.get(
            "HSM_GOVERNED_COMPILER_BIN",
            ROOT / "target/debug/company-os-governed-compiler",
        )).resolve()
        if not cls.binary.is_file() or not os.access(cls.binary, os.X_OK):
            raise RuntimeError(f"build the compiler first: missing executable {cls.binary}")

        pg_candidates = [
            os.environ.get("HSM_TEST_PG_BIN"),
            "/opt/homebrew/opt/postgresql@16/bin",
            "/usr/local/opt/postgresql@16/bin",
            "/usr/lib/postgresql/16/bin",
        ]
        cls.pg = next((Path(path) for path in pg_candidates if path and all(
            (Path(path) / tool).is_file() for tool in ("initdb", "pg_ctl", "psql")
        )), None)
        if cls.pg is None:
            raise RuntimeError("PostgreSQL tools missing: set HSM_TEST_PG_BIN")

        cls.env = clean_environment()
        cls.work = Path(tempfile.mkdtemp(prefix="compiler-pg-", dir="/private/tmp"))
        cls.data = cls.work / "data"
        cls.sockets = cls.work / "sockets"
        cls.sockets.mkdir()
        cls.port = random.SystemRandom().randrange(20000, 65000)
        cls.log = cls.work / "postgres.log"
        # addClassCleanup also runs when setUpClass fails after cluster startup.
        cls.addClassCleanup(cls.stop_postgres)
        cls.command([
            cls.pg / "initdb", "-D", cls.data, "-U", "compiler_fixture",
            "--no-locale", "--encoding=UTF8", "--auth=trust",
            "-c", "shared_memory_type=mmap",
            "-c", "dynamic_shared_memory_type=posix",
        ])
        try:
            cls.command([
                cls.pg / "pg_ctl", "-D", cls.data, "-l", cls.log,
                "-o", f"-p {cls.port} -k {cls.sockets} "
                "-c listen_addresses='' -c shared_memory_type=mmap "
                "-c dynamic_shared_memory_type=posix -c fsync=off",
                "-w", "start",
            ])
        except RuntimeError as error:
            log = cls.log.read_text() if cls.log.exists() else "no server log"
            raise RuntimeError(f"{error}\n{log}") from error

    @classmethod
    def command(cls, argv, input_text=None):
        result = subprocess.run(
            [str(argument) for argument in argv], input=input_text,
            capture_output=True, text=True, env=cls.env, timeout=60, check=False,
        )
        if result.returncode != 0:
            raise RuntimeError(
                f"owned fixture command failed ({result.returncode}): "
                f"{Path(argv[0]).name}\n{result.stdout}\n{result.stderr}"
            )
        return result.stdout

    @classmethod
    def stop_postgres(cls):
        try:
            if (cls.data / "postmaster.pid").exists():
                cls.command([
                    cls.pg / "pg_ctl", "-D", cls.data, "-m", "immediate",
                    "-w", "stop",
                ])
        finally:
            # Preserve a failed-to-stop cluster's files rather than deleting
            # the data directory out from under a remaining server process.
            if not (cls.data / "postmaster.pid").exists():
                shutil.rmtree(cls.work)

    @classmethod
    def psql(cls, sql):
        return cls.command([
            cls.pg / "psql", "-XAtq", "-v", "ON_ERROR_STOP=1",
            "-h", cls.sockets, "-p", cls.port,
            "-U", "compiler_fixture", "-d", "postgres",
        ], sql)

    def setUp(self):
        self.psql(FIXTURE.read_text())
        self.psql((ROOT / "migrations" / "20260904070000__company_customer_source_records.sql").read_text())

    def compile(self, metric="order_count", context=None, **changes):
        query = {
            "metric": metric,
            "currency": "USD",
            "recorded_from": "2026-11-01T00:00:00Z",
            "recorded_to": "2026-12-01T00:00:00Z",
            "dimensions": [],
            **changes,
        }
        result = subprocess.run(
            [str(self.binary)],
            input=json.dumps({
                "context": context or {"company_id": COMPANY, "source_id": SOURCE},
                "query": query,
            }),
            capture_output=True, text=True, env=self.env, timeout=10, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        candidate = json.loads(result.stdout)
        self.assertEqual(candidate["status"], "draft")
        self.assertEqual(candidate["required_execution_limit"], 500)
        return candidate

    def execute(self, metric="order_count", context=None, **changes):
        candidate = self.compile(metric, context, **changes)
        definition = candidate["query_definition"]
        sql = definition["sql_text"].rstrip().rstrip(";")
        parameters = candidate["parameters"]
        arguments = ", ".join(
            sql_literal(parameters[name]) for name in definition["parameter_order"]
        )
        execution = f"EXECUTE compiler_query({arguments});" if arguments else "EXECUTE compiler_query;"
        # Match the approved executor's outer result limit. The compiler's
        # completeness guard must observe all groups before this cap applies.
        result = self.psql(
            # Deliberately use a non-UTC session: the model's recorded_day
            # definition must establish UTC itself, independent of DB config.
            "BEGIN; SET LOCAL TIME ZONE 'America/Toronto'; "
            "DO $$ BEGIN PERFORM set_config('app.current_company_id', "
            + sql_literal((context or {}).get("company_id", COMPANY))
            + ", true); END $$; "
            "PREPARE compiler_query AS SELECT COALESCE(jsonb_agg(to_jsonb(r)), '[]'::jsonb) "
            f"FROM (SELECT * FROM ({sql}) AS compiled LIMIT 500) AS r; "
            f"{execution} ROLLBACK;"
        )
        rows = json.loads(result)
        for row in rows:
            value = row["value"]
            if value is not None:
                self.assertIsInstance(value, str, "all metrics must survive JSON transport as decimal strings")
                self.assertRegex(value, r"^-?[0-9]+(?:\.[0-9]+)?$")
                integer, dot, fraction = value.partition(".")
                row["value"] = integer + ("." + fraction.rstrip("0") if dot and fraction.rstrip("0") else "")
        return rows

    def assert_health_established(self, rows):
        # This asserts inline query health only. The executor's wall-clock
        # freshness policy is a separate gate; fixture timestamps are fixed.
        self.assertTrue(rows, "expected result rows")
        self.assertTrue(all(row["as_of"] is not None for row in rows), rows)

    def test_hand_calculated_metrics(self):
        for metric, expected in (
            ("order_count", "5"),
            ("recorded_amount_total", "100"),
            ("recorded_amount_average", "20"),
        ):
            with self.subTest(metric=metric):
                rows = self.execute(metric)
                self.assertEqual(len(rows), 1)
                self.assertEqual(rows[0]["value"], expected)
                self.assert_health_established(rows)

    def test_customer_join_preserves_grain_and_unmatched_orders(self):
        for metric, expected in (
            ("order_count", {"premium": "2", "standard": "1", None: "2"}),
            ("recorded_amount_total", {"premium": "30", "standard": "30", None: "40"}),
            ("recorded_amount_average", {"premium": "15", "standard": "30", None: "20"}),
        ):
            with self.subTest(metric=metric):
                rows = self.execute(metric, dimensions=["customer_segment"])
                self.assertEqual({row["customer_segment"]: row["value"] for row in rows}, expected)
                self.assert_health_established(rows)

    def test_equal_valued_distinct_orders_are_counted_and_summed(self):
        self.psql(
            "INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,status,total_amount,created_at) VALUES "
            f"('{COMPANY}','{SOURCE}','equal-value-a','alpha','paid',10,'2026-11-10T00:00:00Z'),"
            f"('{COMPANY}','{SOURCE}','equal-value-b','alpha','paid',10,'2026-11-10T00:00:00Z');"
        )
        for metric, expected in (("order_count", "7"), ("recorded_amount_total", "120")):
            with self.subTest(metric=metric):
                rows = self.execute(metric)
                self.assertEqual(rows[0]["value"], expected)
                self.assert_health_established(rows)
        grouped = self.execute("recorded_amount_total", dimensions=["customer_segment"])
        self.assertEqual(
            {row["customer_segment"]: row["value"] for row in grouped},
            {"premium": "50", "standard": "30", None: "40"},
        )
        self.assert_health_established(grouped)

    def test_decimal_amounts_are_converted_before_aggregation(self):
        self.psql(
            "INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,created_at) VALUES "
            f"('{COMPANY}','{SOURCE}','decimal-a','decimal-probe',0.1,'2026-11-10T00:00:00Z'),"
            f"('{COMPANY}','{SOURCE}','decimal-b','decimal-probe',0.2,'2026-11-10T00:00:00Z');"
        )
        for metric, expected in (
            ("recorded_amount_total", "0.3"),
            ("recorded_amount_average", "0.15"),
        ):
            with self.subTest(metric=metric):
                rows = self.execute(metric, status="decimal-probe")
                self.assertEqual(len(rows), 1)
                self.assertEqual(rows[0]["value"], expected)
                self.assert_health_established(rows)

    def test_large_fractional_results_survive_decimal_string_json_transport(self):
        # Both inputs are exactly representable in stored float8. The numeric sum
        # and average exceed binary64's exact fractional range; output must not
        # lose the fraction or low integer bit in JSON Number decoding.
        self.psql(
            "INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,created_at) VALUES "
            f"('{COMPANY}','{SOURCE}','large-codec-a','codec-probe',9007199254740992,'2026-11-10T00:00:00Z'),"
            f"('{COMPANY}','{SOURCE}','large-codec-b','codec-probe',1.25,'2026-11-10T00:00:00Z');"
        )
        for metric, expected in (
            ("order_count", "2"),
            ("recorded_amount_total", "9007199254740993.25"),
            ("recorded_amount_average", "4503599627370496.625"),
        ):
            with self.subTest(metric=metric):
                rows = self.execute(metric, status="codec-probe")
                self.assertEqual(rows[0]["value"], expected)
                self.assert_health_established(rows)

    def test_tenant_and_source_scopes_select_independent_populations(self):
        for context, expected in (
            ({"company_id": COMPANY, "source_id": OTHER_SOURCE}, {"other-source": "700"}),
            ({"company_id": OTHER_COMPANY, "source_id": OTHER_TENANT_SOURCE}, {"other-tenant": "800"}),
        ):
            with self.subTest(context=context):
                rows = self.execute("recorded_amount_total", context, dimensions=["customer_segment"])
                self.assertEqual({row["customer_segment"]: row["value"] for row in rows}, expected)
                self.assert_health_established(rows)

    def test_tenant_predicates_block_foreign_rows_reusing_a_source_id(self):
        # The source FK is not tenant-composite in the existing schema. Prove
        # source scoping alone cannot admit rows belonging to another tenant.
        self.psql(
            "WITH customer AS (INSERT INTO company_customers(company_id,name) "
            f"VALUES ('{OTHER_COMPANY}','foreign fixture') RETURNING id) "
            "INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) "
            f"SELECT '{OTHER_COMPANY}',id,'{SOURCE}','alpha','foreign-company' FROM customer; "
            "INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,total_amount,created_at) "
            f"VALUES ('{OTHER_COMPANY}','{SOURCE}','foreign-order','alpha',9000,'2026-11-01T00:00:00Z');"
        )
        rows = self.execute("recorded_amount_total", dimensions=["customer_segment"])
        self.assertEqual(
            {row["customer_segment"]: row["value"] for row in rows},
            {"premium": "30", "standard": "30", None: "40"},
        )
        self.assert_health_established(rows)

    def test_secondary_customer_source_record_uses_its_source_segment(self):
        # The canonical customer's compatibility fields still point to source A.
        # Its secondary source record uses a different connector key and segment.
        # Facts in source A2 must resolve that mirror rather than canonical data.
        self.psql(
            "INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) "
            f"SELECT '{COMPANY}',id,'{OTHER_SOURCE}','secondary-alpha','secondary-current' "
            f"FROM company_customers WHERE company_id='{COMPANY}' AND source_id='{SOURCE}' AND external_id='alpha'; "
            "INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,total_amount,created_at) "
            f"VALUES ('{COMPANY}','{OTHER_SOURCE}','secondary-order','secondary-alpha',23,'2026-11-10T00:00:00Z');"
        )
        rows = self.execute(
            "recorded_amount_total",
            {"company_id": COMPANY, "source_id": OTHER_SOURCE},
            dimensions=["customer_segment"],
        )
        self.assertEqual(
            {row["customer_segment"]: row["value"] for row in rows},
            {"other-source": "700", "secondary-current": "23"},
        )
        self.assert_health_established(rows)

    def test_currency_isolation(self):
        rows = self.execute("recorded_amount_total", currency="CAD")
        self.assertEqual(rows[0]["value"], "1000")
        self.assert_health_established(rows)

    def test_bound_status_preserves_apostrophes_and_sql_like_text(self):
        status = "customer's paid'); DROP TABLE company_orders; --"
        self.psql(
            "INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,created_at) VALUES ("
            f"'{COMPANY}','{SOURCE}','injection-probe',{sql_literal(status)},77,'2026-11-10T00:00:00Z');"
        )
        candidate = self.compile("recorded_amount_total", status=status)
        self.assertNotIn(status, candidate["query_definition"]["sql_text"])
        self.assertIn(status, candidate["parameters"].values())
        rows = self.execute("recorded_amount_total", status=status)
        self.assertEqual(rows[0]["value"], "77")
        self.assert_health_established(rows)
        self.assertEqual(self.psql("SELECT count(*) FROM company_orders;").strip(), "11")

    def test_recorded_days_are_utc_and_range_is_half_open(self):
        self.psql(
            "INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,created_at) VALUES "
            f"('{COMPANY}','{SOURCE}','offset-start','paid',5,'2026-10-31T20:00:00-04:00'),"
            f"('{COMPANY}','{SOURCE}','offset-end','paid',900,'2026-11-30T19:00:00-05:00');"
        )
        rows = self.execute(dimensions=["recorded_day"])
        days = {str(row["recorded_day"])[:10]: row["value"] for row in rows}
        self.assertEqual(days, {"2026-11-01": "3", "2026-11-02": "1", "2026-11-03": "1", "2026-11-04": "1"})
        self.assert_health_established(rows)

    def test_two_dimensions_preserve_independent_groups(self):
        rows = self.execute("recorded_amount_total", dimensions=["customer_segment", "order_status"])
        self.assertEqual(
            {(row["customer_segment"], row["order_status"]): row["value"] for row in rows},
            {("premium", "paid"): "30", ("standard", "pending"): "30", (None, "paid"): "40", (None, "pending"): "0"},
        )
        self.assert_health_established(rows)

    def test_invalid_money_invalidates_every_group_but_not_count(self):
        for invalid in ("NULL", "'NaN'::double precision", "'Infinity'::double precision", "'-Infinity'::double precision"):
            self.psql(f"UPDATE company_orders SET total_amount={invalid} WHERE external_id='ord-100' AND source_id='{SOURCE}';")
            for metric in ("recorded_amount_total", "recorded_amount_average"):
                with self.subTest(invalid=invalid, metric=metric):
                    rows = self.execute(metric, dimensions=["customer_segment"])
                    self.assertTrue(rows)
                    self.assertTrue(all(row["as_of"] is None for row in rows), rows)
            rows = self.execute()
            self.assertEqual(rows[0]["value"], "5")
            self.assert_health_established(rows)

    def test_empty_population_cannot_be_published_as_fresh(self):
        rows = self.execute(status="no-such-status")
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["value"], "0")
        self.assertIsNone(rows[0]["as_of"])

    def test_source_must_belong_to_selected_company(self):
        rows = self.execute(context={"company_id": COMPANY, "source_id": OTHER_TENANT_SOURCE})
        self.assertEqual(len(rows), 1)
        self.assertIsNone(rows[0]["as_of"])

    def test_duplicate_customer_key_refuses_instead_of_multiplying_totals(self):
        # Simulate a source whose advertised uniqueness constraint has drifted.
        self.psql(
            "DROP INDEX uq_company_customer_source_records_identity; "
            "INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) "
            f"SELECT '{COMPANY}',id,'{SOURCE}','alpha','duplicate' FROM company_customers "
            f"WHERE company_id='{COMPANY}' AND source_id='{SOURCE}' AND external_id='alpha';"
        )
        rows = self.execute("recorded_amount_total", dimensions=["customer_segment"])
        self.assertTrue(rows)
        self.assertTrue(all(row["as_of"] is None for row in rows), rows)

    def test_more_than_500_groups_is_not_silently_publishable(self):
        self.psql(
            "INSERT INTO company_customers(company_id,source_id,external_id,segment) "
            f"SELECT '{COMPANY}','{SOURCE}','group-'||n,'group-'||n FROM generate_series(1,501) n; "
            "INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) "
            f"SELECT company_id,id,source_id,external_id,segment FROM company_customers WHERE company_id='{COMPANY}' "
            f"AND source_id='{SOURCE}' AND external_id LIKE 'group-%'; "
            "INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,status,total_amount,created_at) "
            f"SELECT '{COMPANY}','{SOURCE}','group-order-'||n,'group-'||n,'paid',1,'2026-11-10T00:00:00Z' "
            "FROM generate_series(1,501) n;"
        )
        rows = self.execute(dimensions=["customer_segment"])
        self.assertEqual(len(rows), 500)
        self.assertTrue(all(row["as_of"] is None for row in rows), rows[:3])

    def test_registry_draft_candidate_round_trips_actual_migrations(self):
        # This proves artifact/schema compatibility in our disposable cluster.
        # It intentionally does not provide a production registration API or
        # confer approved-query execution authority on the generated draft.
        self.psql("CREATE TABLE IF NOT EXISTS companies(id uuid PRIMARY KEY);")
        for migration in (
            "20260812050000__governed_analytics_query_registry.sql",
            "20260817010000__governed_analytics_ontology_scope.sql",
        ):
            self.psql((ROOT / "migrations" / migration).read_text())
        self.psql(f"INSERT INTO companies(id) VALUES ('{COMPANY}') ON CONFLICT DO NOTHING;")

        candidate = self.compile(
            "recorded_amount_total", dimensions=["customer_segment"], status="paid",
        )
        definition = candidate["query_definition"]
        expected_digest = "sha256:" + hashlib.sha256(
            definition["sql_text"].encode("utf-8")
        ).hexdigest()
        self.assertEqual(definition["sql_digest"], expected_digest)

        definition_id = self.psql(
            "INSERT INTO company_analytics_query_definitions(company_id,query_key,created_by) "
            f"VALUES ('{COMPANY}',{sql_literal(definition['query_key'])},'fixture') RETURNING id;"
        ).strip()
        json_fields = (
            "parameter_order", "parameter_schema", "result_schema", "units",
            "ontology_entities", "ontology_relationships", "definition_versions",
            "validation_policy",
        )
        plain_fields = ("version", "sql_text", "sql_digest", "ontology_version")
        fields = plain_fields + json_fields
        values = [sql_literal(definition[field]) for field in plain_fields]
        values.extend(
            sql_literal(json.dumps(definition[field])) + "::jsonb" for field in json_fields
        )
        version_id = self.psql(
            "INSERT INTO company_analytics_query_versions(company_id,definition_id,"
            + ",".join(fields)
            + ",created_by) VALUES ("
            + f"'{COMPANY}','{definition_id}',"
            + ",".join(values)
            + ",'fixture') RETURNING id;"
        ).strip()
        self.psql(
            "INSERT INTO company_analytics_query_approval_events"
            "(company_id,definition_id,version_id,status,evidence,created_by) VALUES "
            f"('{COMPANY}','{definition_id}','{version_id}','draft',"
            "'{\"source\":\"compiler correctness fixture\"}'::jsonb,'fixture');"
        )

        stored = json.loads(self.psql(
            "SELECT to_jsonb(v) FROM company_analytics_query_versions v "
            f"WHERE id='{version_id}';"
        ))
        for field in fields:
            with self.subTest(field=field):
                self.assertEqual(stored[field], definition[field])
        self.assertEqual(stored["sql_digest"], expected_digest)
        lifecycle = self.psql(
            "SELECT status FROM company_analytics_query_approval_events "
            f"WHERE version_id='{version_id}' ORDER BY sequence DESC LIMIT 1; "
            "SELECT count(*) FROM company_analytics_query_approval_events "
            f"WHERE version_id='{version_id}' AND status='approved';"
        ).splitlines()
        self.assertEqual(lifecycle, ["draft", "0"])

        with self.assertRaisesRegex(RuntimeError, "append-only"):
            self.psql(
                "UPDATE company_analytics_query_versions SET sql_text='SELECT 999' "
                f"WHERE id='{version_id}';"
            )
        self.assertEqual(self.psql(
            "SELECT sql_digest FROM company_analytics_query_versions "
            f"WHERE id='{version_id}';"
        ).strip(), expected_digest)

    def test_registry_runtime_role_guards_work_without_update_privileges(self):
        # Database protocol proof only: minimal fixtures deliberately do not
        # stand in for the HTTP principal or human-review authorization gates.
        self.psql(
            "CREATE ROLE hsm_company_runtime NOLOGIN; "
            "GRANT USAGE ON SCHEMA public TO hsm_company_runtime; "
            "CREATE TABLE IF NOT EXISTS companies(id uuid PRIMARY KEY); "
            f"INSERT INTO companies(id) VALUES ('{COMPANY}') ON CONFLICT DO NOTHING;"
        )
        for migration in (
            "20260812050000__governed_analytics_query_registry.sql",
            "20260817010000__governed_analytics_ontology_scope.sql",
        ):
            self.psql((ROOT / "migrations" / migration).read_text())

        def as_runtime(sql):
            return self.psql(
                "BEGIN; SET LOCAL ROLE hsm_company_runtime; "
                f"SET LOCAL app.current_company_id='{COMPANY}'; {sql} COMMIT;"
            )

        privilege_query = (
            "SELECT jsonb_object_agg(name,has_table_privilege('hsm_company_runtime',name,'UPDATE')) "
            "FROM unnest(ARRAY['company_analytics_query_definitions',"
            "'company_analytics_query_versions','company_analytics_query_approval_events',"
            "'company_analytics_query_execution_receipts']) AS tables(name);"
        )
        privileges = json.loads(self.psql(privilege_query))
        self.assertEqual(len(privileges), 4)
        self.assertFalse(any(privileges.values()), privileges)
        candidate = self.compile("recorded_amount_total", dimensions=["customer_segment"])
        definition = candidate["query_definition"]
        definition_id = as_runtime(
            "INSERT INTO company_analytics_query_definitions(company_id,query_key,created_by) "
            f"VALUES ('{COMPANY}',{sql_literal(definition['query_key'])},'fixture') RETURNING id;"
        ).strip()
        plain_fields = ("version", "sql_text", "sql_digest", "ontology_version")
        json_fields = (
            "parameter_order", "parameter_schema", "result_schema", "units",
            "ontology_entities", "ontology_relationships", "definition_versions",
            "validation_policy",
        )
        values = [sql_literal(definition[field]) for field in plain_fields]
        values.extend(
            sql_literal(json.dumps(definition[field])) + "::jsonb" for field in json_fields
        )
        version_insert = (
            "INSERT INTO company_analytics_query_versions(company_id,definition_id,"
            + ",".join(plain_fields + json_fields)
            + ",created_by) VALUES ("
            + f"'{COMPANY}','{definition_id}',"
            + ",".join(values)
            + ",'fixture') RETURNING id;"
        )
        with self.assertRaisesRegex(RuntimeError, "permission denied") as original:
            as_runtime(version_insert)
        self.assertIn("company_analytics_query_definitions", str(original.exception))
        print("Original guard expected failure: " + str(original.exception).strip())

        self.psql((ROOT / "migrations" / "20261129010000__governed_analytics_runtime_locks.sql").read_text())
        version_id = as_runtime(version_insert).strip()

        def event_insert(status):
            return (
                "INSERT INTO company_analytics_query_approval_events"
                "(company_id,definition_id,version_id,status,evidence,created_by) VALUES "
                f"('{COMPANY}','{definition_id}','{version_id}',{sql_literal(status)},"
                "'{\"source\":\"isolated registry role protocol fixture\"}'::jsonb,'fixture') RETURNING id;"
            )

        as_runtime(event_insert("draft"))
        approved_id = as_runtime(event_insert("approved")).strip()
        # Fixed evidence digests satisfy the actual DB format constraints.
        # This test proves write authority/current-approval checks, not result
        # validation or production reconciliation of the fixture-only payload.
        digest = sql_literal("sha256:" + "a" * 64)
        receipt_insert = (
            "INSERT INTO company_analytics_query_execution_receipts"
            "(company_id,request_id,principal,permission_context,permission_digest,"
            "query_definition_id,query_version_id,approval_event_id,approval_sequence,"
            "query_key,query_version,sql_digest,bound_parameters,parameters_digest,"
            "data_snapshot,data_snapshot_digest,result,result_digest,validation_state,"
            "quality_state,warnings,trace_id) VALUES ("
            f"'{COMPANY}',gen_random_uuid(),'fixture','{{}}'::jsonb,{digest},"
            f"'{definition_id}','{version_id}','{approved_id}',2,"
            f"{sql_literal(definition['query_key'])},1,{sql_literal(definition['sql_digest'])},"
            f"{sql_literal(json.dumps(candidate['parameters']))}::jsonb,{digest},"
            f"'isolated protocol fixture',{digest},'[]'::jsonb,{digest},"
            "'{}'::jsonb,'{}'::jsonb,'[]'::jsonb,NULL) RETURNING id;"
        )
        receipt_id = as_runtime(receipt_insert).strip()
        self.assertTrue(receipt_id)
        as_runtime(event_insert("retired"))
        with self.assertRaisesRegex(RuntimeError, "requires the current approved query event") as retired:
            as_runtime(receipt_insert)
        self.assertNotIn("permission denied", str(retired.exception))
        self.assertEqual(as_runtime(
            "SELECT count(*) FROM company_analytics_query_execution_receipts "
            f"WHERE company_id='{COMPANY}';"
        ).strip(), "1")
        with self.assertRaisesRegex(RuntimeError, "permission denied"):
            as_runtime(
                "UPDATE company_analytics_query_versions SET sql_text='SELECT 999' "
                f"WHERE id='{version_id}';"
            )
        self.assertEqual(json.loads(self.psql(privilege_query)), privileges)
        self.assertEqual(self.psql(
            "SELECT count(*) FROM pg_proc WHERE proname IN "
            "('company_analytics_query_version_insert_guard',"
            "'company_analytics_query_approval_transition_guard',"
            "'company_analytics_execution_current_approval_guard') AND prosecdef;"
        ).strip(), "0")
        print("Advisory guards: version/draft/approval/receipt passed; retired receipt refused; UPDATE remains denied.")


if __name__ == "__main__":
    unittest.main(verbosity=2)
