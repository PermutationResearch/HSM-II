"""Validate the same wire fixtures consumed by the pure Rust integration tests."""
import copy
import json
import unittest
from pathlib import Path

from jsonschema import Draft7Validator
from referencing import Registry, Resource

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "tests/fixtures/workspace-security/contracts.json"
SCHEMAS = {kind: ROOT / "schemas" / name for kind, name in {
    "policy": "company_workspace_security_policy.v1.json",
    "grant": "company_workspace_execution_grant.v1.json",
    "event": "company_workspace_security_event.v1.json",
}.items()}


def validators():
    schemas = {kind: json.loads(path.read_text()) for kind, path in SCHEMAS.items()}
    registry = Registry().with_resources((schema["$id"], Resource.from_contents(schema))
                                         for schema in schemas.values())
    for schema in schemas.values():
        Draft7Validator.check_schema(schema)
    return {kind: Draft7Validator(schema, registry=registry) for kind, schema in schemas.items()}


def patched(value, patches):
    result = copy.deepcopy(value)
    for patch in patches:
        keys = patch["pointer"].strip("/").split("/")
        parent = result
        for key in keys[:-1]:
            parent = parent[key]
        parent[keys[-1]] = patch["value"]
    return result


class SharedSchemaTests(unittest.TestCase):
    def test_contract_fixture_decisions(self):
        fixtures = json.loads(FIXTURE.read_text())
        checks = validators()
        self.assertTrue(fixtures["contracts"], "no contract fixtures selected")
        for case in fixtures["contracts"]:
            with self.subTest(case=case["name"]):
                instance = patched(fixtures["base"][case["kind"]], case["patches"])
                errors = list(checks[case["kind"]].iter_errors(instance))
                self.assertEqual(not errors, case["schema_valid"],
                                 f"{case['name']}: {[e.message for e in errors]}")

    def test_admission_fixture_inputs_remain_valid_wire_shapes(self):
        fixtures = json.loads(FIXTURE.read_text())
        checks = validators()
        self.assertTrue(fixtures["admission"], "no admission fixtures selected")
        for case in fixtures["admission"]:
            with self.subTest(case=case["name"]):
                instance = patched(fixtures["base"], case["patches"])
                for kind in ("policy", "grant"):
                    checks[kind].validate(instance[kind])
        # Relational grant lifetime is intentionally a Rust contract check,
        # not a Draft 7 cross-field arithmetic assertion. Do not claim otherwise.


if __name__ == "__main__":
    unittest.main()
