import base64
import importlib.util
import unittest
from unittest.mock import patch
from pathlib import Path

spec = importlib.util.spec_from_file_location("reuse_scan", Path(__file__).with_name("scan.py"))
scanner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(scanner)


class ScanTests(unittest.TestCase):
    def test_verifies_multiline_match_and_excludes_source_and_private(self):
        excerpt = 'fn distinctive_example_identifier() {\n    let count = 42;\n    return count;'
        source = {"excerpt": excerpt, "query_term": "distinctive_example_identifier"}
        def item(repo, private=False):
            return {"repository": {"full_name": repo, "private": private}, "path": "src/a.rs",
                    "html_url": "https://github.com/other/project/blob/main/src/a.rs", "sha": "abc"}
        responses = [{"total_count": 3, "items": [item("origin/repo"), item("private/repo", True), item("other/project")]},
                     {"encoding": "base64", "content": base64.b64encode(('prefix\n' + excerpt).encode()).decode()}]
        with patch.object(scanner, "api", side_effect=responses):
            result = scanner.scan(source, "origin/repo")
        self.assertEqual(len(result["matches"]), 1)
        self.assertEqual(result["matches"][0]["start_line"], 2)
        self.assertEqual(result["matches"][0]["repository"], "other/project")
        self.assertEqual(result["issues"], [])

    def test_unverified_result_and_incomplete_search_are_not_clean(self):
        source = {"excerpt": "one\ntwo\nthree", "query_term": "distinctive_example_identifier"}
        item = {"repository": {"full_name": "other/project", "private": False}, "path": "a", "sha": "a"}
        with patch.object(scanner, "api", side_effect=[{"total_count": 1, "incomplete_results": True, "items": [item]}, RuntimeError("rate limited")]):
            result = scanner.scan(source, "origin/repo")
        self.assertEqual(result["matches"], [])
        self.assertEqual(len(result["issues"]), 2)

    def test_paginates_all_results(self):
        source = {"excerpt": "one\ntwo\nthree", "query_term": "distinctive_example_identifier"}
        private = {"repository": {"full_name": "private/repo", "private": True}}
        pages = [{"total_count": 101, "items": [private] * 100},
                 {"total_count": 101, "items": [private]}]
        with patch.object(scanner, "api", side_effect=pages) as api:
            result = scanner.scan(source, "origin/repo")
        self.assertEqual(api.call_count, 2)
        self.assertEqual(result["results_returned"], 101)
        self.assertEqual(result["issues"], [])

    def test_api_ceiling_is_reported(self):
        source = {"excerpt": "one\ntwo\nthree", "query_term": "distinctive_example_identifier"}
        private = {"repository": {"full_name": "private/repo", "private": True}}
        with patch.object(scanner, "api", return_value={"total_count": 1001, "items": [private] * 100}):
            result = scanner.scan(source, "origin/repo")
        self.assertEqual(result["results_returned"], 1000)
        self.assertIn("caps results", result["issues"][0])

    def test_common_search_is_bounded_and_recorded(self):
        source = {"excerpt": "one\ntwo\nthree", "query_term": "longidentifier", "query_terms": ["longidentifier", "secondidentifier"]}
        item = {"repository": {"full_name": "other/project", "private": False}, "path": "a", "sha": "a"}
        blob = {"encoding": "base64", "content": base64.b64encode(b"other\ncontent\nhere").decode()}
        with patch.object(scanner, "api", side_effect=[{"total_count": 51, "items": [item] * 51}] + [blob] * 50) as api:
            result = scanner.scan(source, "origin/repo")
        self.assertEqual(result["candidates_checked"], 50)
        self.assertTrue(any("Candidate limit" in issue for issue in result["issues"]))
        self.assertEqual(api.call_count, 51)
        self.assertIn("secondidentifier", result["query"])

    def test_filters_test_paths(self):
        self.assertFalse(scanner.production_path("src/tests/example.rs"))
        self.assertFalse(scanner.production_path("src/example.test.ts"))
        self.assertTrue(scanner.production_path("src/example.rs"))

    def test_identifier_alone_is_not_a_match(self):
        source = {"excerpt": "one\ntwo\nthree", "query_term": "distinctive_example_identifier"}
        item = {"repository": {"full_name": "other/project", "private": False}, "path": "a", "sha": "a"}
        blob = {"encoding": "base64", "content": base64.b64encode(b"one\ntwo\ndifferent").decode()}
        with patch.object(scanner, "api", side_effect=[{"total_count": 1, "items": [item]}, blob]):
            self.assertEqual(scanner.scan(source, "origin/repo")["matches"], [])


if __name__ == "__main__":
    unittest.main()
