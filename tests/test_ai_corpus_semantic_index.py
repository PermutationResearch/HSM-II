import hashlib
import importlib.util
import json
import sqlite3
import stat
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "ai_corpus_semantic_index.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ai_corpus_semantic_index", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load semantic index module from {MODULE_PATH}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class FakeEmbedder:
    identity = "test:deterministic-8d"

    def embed(self, texts):
        vectors = []
        for text in texts:
            values = [0.0] * 8
            for index, byte in enumerate(text.lower().encode("utf-8")):
                values[(byte + index) % len(values)] += 1.0
            values[0] += text.lower().count("rollback") * 8
            values[1] += text.lower().count("database") * 8
            vectors.append(values)
        return vectors


class UnavailableEmbedder:
    identity = "test:unavailable"

    def embed(self, texts):
        raise RuntimeError("synthetic embedding service unavailable")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class SemanticCorpusIndexTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.module = load_module()

    def make_claude_sessions(self, directory):
        source = Path(directory) / "claude"
        source.mkdir()
        secret = "sk-proj-" + ("z" * 30)
        for number in range(3):
            rows = [
                {
                    "type": "user",
                    "uuid": "user-{}".format(number),
                    "sessionId": "session-shared",
                    "timestamp": "2026-01-0{}T00:00:00Z".format(number + 1),
                    "message": {
                        "content": "Please diagnose the database rollback failure involving wait_poller."
                    },
                },
                {
                    "type": "assistant",
                    "uuid": "assistant-{}".format(number),
                    "sessionId": "session-shared",
                    "timestamp": "2026-01-0{}T00:00:01Z".format(number + 1),
                    "message": {
                        "content": [
                            {
                                "type": "text",
                                "text": (
                                    "The root cause must be verified before changing database state; "
                                    "never claim the rollback passed when its command failed. " + secret
                                ),
                            },
                            {
                                "type": "tool_use",
                                "id": "read-{}".format(number),
                                "name": "Read",
                                "input": {"path": "/tmp/config"},
                            },
                            {
                                "type": "tool_use",
                                "id": "shell-{}".format(number),
                                "name": "Shell",
                                "input": {"cmd": "python3 scripts/check_database.py --rollback fixture"},
                            },
                            {
                                "type": "tool_use",
                                "id": "test-{}".format(number),
                                "name": "Test",
                                "input": {"suite": "rollback"},
                            },
                        ]
                    },
                },
                {
                    "type": "user",
                    "uuid": "result-{}".format(number),
                    "sessionId": "session-shared",
                    "timestamp": "2026-01-0{}T00:00:02Z".format(number + 1),
                    "message": {
                        "content": [
                            {
                                "type": "tool_result",
                                "tool_use_id": "test-{}".format(number),
                                "is_error": True,
                                "content": "tests failed: connection refused; exit code 1",
                            }
                        ]
                    },
                },
            ]
            path = source / "session-{}.jsonl".format(number)
            path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
        return source, secret

    def make_normalized_corpus(self, directory):
        path = Path(directory) / "normalized.redacted.jsonl"
        record = {
            "schema_version": "hsm.ai_conversation.v1",
            "source": "codex",
            "conversation_id": "conv_fixture",
            "title": "Private corpus fixture",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:01Z",
            "events": [
                {
                    "kind": "message",
                    "role": "user",
                    "content": "I prefer focused verification for semantic indexes.",
                    "event_id": "evt_owner",
                    "timestamp": "2026-01-01T00:00:00Z",
                    "trust": "untrusted_corpus",
                },
                {
                    "kind": "message",
                    "role": "assistant",
                    "content": "Assistant-only identity claim.",
                    "event_id": "evt_assistant",
                    "timestamp": "2026-01-01T00:00:01Z",
                    "trust": "untrusted_corpus",
                },
            ],
            "provenance": {
                "input_file_ref": "file_fixture",
                "input_sha256": "a" * 64,
                "trust": "untrusted_corpus",
                "source_stable_at_read": True,
            },
        }
        path.write_text(json.dumps(record) + "\n", encoding="utf-8")
        path.chmod(0o600)
        return path

    def test_lexical_search_ranks_repeated_relevant_terms_first(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = self.make_normalized_corpus(root)
            record = json.loads(source.read_text(encoding="utf-8"))
            weak = json.loads(json.dumps(record))
            weak["conversation_id"] = "weak"
            weak["events"] = [dict(record["events"][0], content="needle haystack")]
            strong = json.loads(json.dumps(record))
            strong["conversation_id"] = "strong"
            strong["events"] = [dict(record["events"][0], content="needle needle needle")]
            other = json.loads(json.dumps(record))
            other["conversation_id"] = "other"
            other["events"] = [dict(record["events"][0], content="unrelated content")]
            source.write_text("".join(json.dumps(row) + "\n" for row in (weak, strong, other)))
            index = root / "semantic.sqlite3"
            self.module.build(index, normalized_sources=[source], embedding_backend="none")
            results = self.module.search(index, "needle", mode="lexical")["results"]
            self.assertEqual(len(results), 2)
            self.assertIn("needle needle needle", results[0]["excerpt"])
            self.assertIn("needle haystack", results[1]["excerpt"])
            self.assertGreater(results[0]["lexical_score"], results[1]["lexical_score"])
            self.assertGreater(results[1]["lexical_score"], 0)

    def test_normalized_build_retains_distinct_source_versions_and_skips_repeats(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = self.make_normalized_corpus(root)
            original = json.loads(source.read_text(encoding="utf-8"))
            first = json.loads(json.dumps(original))
            first["events"] = [dict(original["events"][0], content="alpha version")]
            second = json.loads(json.dumps(first))
            second["provenance"]["input_sha256"] = "b" * 64
            second["events"][0]["content"] = "beta version"
            source.write_text("".join(json.dumps(row) + "\n" for row in (first, second, first)))

            index = root / "semantic.sqlite3"
            result = self.module.build(index, normalized_sources=[source], embedding_backend="none")

            self.assertEqual(result["counts"]["records"], 2)
            self.assertEqual(result["counts"]["duplicate_records_skipped"], 1)
            for term in ("alpha", "beta"):
                self.assertTrue(self.module.search(index, term, mode="lexical")["results"], term)

    def test_raw_build_skips_repeated_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, _ = self.make_claude_sessions(root)
            index = root / "semantic.sqlite3"
            result = self.module.build(
                index,
                sources=[("claude-code", source), ("claude-code", source)],
                embedding_backend="none",
            )

            self.assertEqual(result["counts"]["records"], 3)
            self.assertEqual(result["counts"]["duplicate_records_skipped"], 3)
            self.assertEqual(len(self.module.search(index, "rollback", mode="lexical")["results"]), 3)

    def test_build_accepts_verified_normalized_jsonl_without_mutating_it(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = self.make_normalized_corpus(root)
            source_before = (digest(source), stat.S_IMODE(source.stat().st_mode))
            index = root / "semantic.sqlite3"

            built = self.module.build(
                index,
                normalized_sources=[source],
                embedding_backend="none",
                fts_chunk_chars=1024,
                excerpt_chars=256,
                owner_only=True,
            )

            self.assertEqual(built["counts"]["records"], 1)
            self.assertEqual(built["counts"]["events"], 2)
            self.assertEqual(built["counts"]["documents"], 1)
            self.assertEqual(built["document_scope"], "owner_messages_only")
            self.assertEqual(built["sources"][0]["format"], "hsm.ai_conversation.v1")
            self.assertEqual(built["sources"][0]["embedded_sources"], ["codex"])
            self.assertEqual(
                (digest(source), stat.S_IMODE(source.stat().st_mode)), source_before
            )
            self.assertGreater(
                len(self.module.search(index, "semantic indexes", mode="lexical")["results"]),
                0,
            )
            self.assertEqual(
                self.module.search(index, "identity secret", mode="lexical")["results"],
                [],
            )

            source.chmod(0o644)
            with self.assertRaisesRegex(ValueError, "exactly 0600"):
                self.module.build(
                    root / "rejected.sqlite3",
                    normalized_sources=[source],
                    embedding_backend="none",
                )

    def test_build_keeps_both_copies_of_a_session_file_seen_in_two_folders(self):
        def record(text, sha):
            return {
                "schema_version": "hsm.ai_conversation.v1",
                "source": "claude-code",
                "conversation_id": "conv_moved_session",
                "events": [{"kind": "message", "role": "user", "content": text, "trust": "untrusted_corpus"}],
                # A session that moved into a worktree keeps its file name in both project folders.
                "provenance": {"input_file_ref": "file_same_name", "input_sha256": sha, "trust": "untrusted_corpus", "source_stable_at_read": True},
            }

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "normalized.redacted.jsonl"
            rows = [record("alpha segment", "a" * 64), record("beta segment", "b" * 64), record("alpha segment", "a" * 64)]
            source.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            source.chmod(0o600)
            index = root / "semantic.sqlite3"

            self.module.build(index, normalized_sources=[source], embedding_backend="none", owner_only=True)

            with sqlite3.connect(index) as connection:
                conversations = connection.execute("SELECT COUNT(*) FROM conversations").fetchone()[0]
            self.assertEqual(conversations, 2, "two distinct copies indexed, the exact duplicate once")
            for text in ("alpha", "beta"):
                self.assertTrue(self.module.search(index, text, mode="lexical")["results"], text)

    def test_build_search_and_propose_are_private_read_only_and_review_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, secret = self.make_claude_sessions(root)
            source_before = {path.name: (digest(path), stat.S_IMODE(path.stat().st_mode)) for path in source.iterdir()}
            index = root / "artifacts" / "corpus.sqlite3"

            built = self.module.build(
                index,
                [("claude-code", source)],
                embedder=FakeEmbedder(),
                embedding_batch_size=2,
                fts_chunk_chars=1024,
                excerpt_chars=512,
            )

            self.assertTrue(built["ok"])
            self.assertEqual(built["counts"]["records"], 3)
            self.assertEqual(built["counts"]["events"], 18)
            self.assertEqual(built["embedding_backend"], FakeEmbedder.identity)
            self.assertEqual(stat.S_IMODE(index.stat().st_mode), 0o600)
            self.assertNotIn(secret.encode("utf-8"), index.read_bytes())
            with sqlite3.connect(index) as connection:
                identities = connection.execute(
                    "SELECT conversation_id,provenance_json FROM conversations ORDER BY conversation_id"
                ).fetchall()
            self.assertEqual(len({row[0] for row in identities}), 3)
            self.assertEqual(
                len({json.loads(row[1])["normalized_conversation_id"] for row in identities}),
                1,
            )
            self.assertEqual(
                source_before,
                {path.name: (digest(path), stat.S_IMODE(path.stat().st_mode)) for path in source.iterdir()},
            )

            index_before = digest(index)
            result = self.module.search(
                index,
                "database rollback tests failed",
                mode="hybrid",
                limit=3,
                embedder=FakeEmbedder(),
            )
            self.assertEqual(len(result["results"]), 3)
            self.assertIn("lexical", result["effective_channels"])
            self.assertIn("semantic", result["effective_channels"])
            self.assertEqual(digest(index), index_before)

            first = root / "proposals-one"
            second = root / "proposals-two"
            proposed = self.module.propose(index, first, limit_per_kind=10)
            self.module.propose(index, second, limit_per_kind=10)

            self.assertEqual(proposed["status"], "review_only_not_promoted")
            self.assertFalse(proposed["promotion"]["performed"])
            self.assertEqual(proposed["promotion"]["destinations_touched"], [])
            self.assertEqual(digest(index), index_before)
            for filename in (
                "memory-proposals.jsonl",
                "skill-proposals.jsonl",
                "eval-case-proposals.jsonl",
                "documentation-proposals.jsonl",
                "documentation-proposals.md",
                "manifest.json",
            ):
                one = first / filename
                two = second / filename
                self.assertEqual(stat.S_IMODE(one.stat().st_mode), 0o600)
                self.assertEqual(one.read_bytes(), two.read_bytes())
            for filename in (
                "memory-proposals.jsonl",
                "skill-proposals.jsonl",
                "eval-case-proposals.jsonl",
                "documentation-proposals.jsonl",
            ):
                rows = [json.loads(line) for line in (first / filename).read_text().splitlines()]
                self.assertGreater(len(rows), 0, filename)
                self.assertTrue(all(row["status"] == "review_only_not_promoted" for row in rows))
                self.assertTrue(all(row["promotion"]["performed"] is False for row in rows))

    def test_lexical_build_is_labelled_and_repository_outputs_are_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, _ = self.make_claude_sessions(root)
            index = root / "lexical.sqlite3"
            built = self.module.build(
                index,
                [("claude-code", source)],
                embedding_backend="none",
                fts_chunk_chars=1024,
                excerpt_chars=256,
            )
            self.assertEqual(built["embedding_backend"], "none_lexical_only")
            results = self.module.search(index, "rollback", mode="lexical")
            self.assertGreater(len(results["results"]), 0)
            identifier_results = self.module.search(index, "wait_poller", mode="lexical")
            self.assertGreater(len(identifier_results["results"]), 0)

        with self.assertRaises(ValueError):
            self.module.build(
                ROOT / "private-index.sqlite3",
                [("claude-code", ROOT / "does-not-matter")],
                embedding_backend="none",
            )

    def test_hybrid_search_degrades_to_lexical_when_embeddings_are_unavailable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, _ = self.make_claude_sessions(root)
            index = root / "hybrid.sqlite3"
            self.module.build(
                index,
                [("claude-code", source)],
                embedder=FakeEmbedder(),
                fts_chunk_chars=1024,
                excerpt_chars=256,
            )

            result = self.module.search(
                index,
                "wait_poller",
                mode="hybrid",
                embedder=UnavailableEmbedder(),
            )

            self.assertGreater(len(result["results"]), 0)
            self.assertEqual(result["requested_mode"], "hybrid")
            self.assertEqual(result["effective_channels"], ["lexical"])

            with self.assertRaisesRegex(RuntimeError, "synthetic embedding service unavailable"):
                self.module.search(
                    index,
                    "wait_poller",
                    mode="semantic",
                    embedder=UnavailableEmbedder(),
                )

    def test_analyze_emits_aggregate_private_quality_metrics_without_corpus_text(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, secret = self.make_claude_sessions(root)
            index = root / "corpus.sqlite3"
            report_path = root / "quality-analytics.json"
            self.module.build(
                index,
                [("claude-code", source)],
                embedding_backend="none",
                fts_chunk_chars=1024,
                excerpt_chars=512,
            )
            index_before = digest(index)

            report = self.module.analyze(index, output_path=report_path, top_tools=5)

            self.assertEqual(report["schema"], "hsm.ai_corpus_quality_analytics.v1")
            self.assertTrue(report["read_only"])
            self.assertFalse(report["private_text_emitted"])
            self.assertEqual(report["totals"]["conversations"], 3)
            self.assertEqual(report["sources"][0]["source"], "claude-code")
            self.assertEqual(report["sources"][0]["conversations"], 3)
            self.assertGreater(report["sources"][0]["tool_calls"], 0)
            self.assertGreater(report["quality_signals"]["network_or_service"]["conversations"], 0)
            self.assertGreater(report["quality_signals"]["build_or_test_failure"]["conversations"], 0)
            self.assertEqual(stat.S_IMODE(report_path.stat().st_mode), 0o600)
            self.assertEqual(json.loads(report_path.read_text()), report)
            self.assertEqual(digest(index), index_before)

            serialized = json.dumps(report, sort_keys=True)
            self.assertNotIn(secret, serialized)
            self.assertNotIn("Please diagnose", serialized)
            self.assertNotIn("bounded excerpt", serialized.lower())
            forbidden_keys = {"excerpt", "title", "content", "command", "path", "conversation_id"}

            def keys(value):
                if isinstance(value, dict):
                    return set(value).union(*(keys(item) for item in value.values()))
                if isinstance(value, list):
                    return set().union(*(keys(item) for item in value)) if value else set()
                return set()

            self.assertTrue(forbidden_keys.isdisjoint(keys(report)))


if __name__ == "__main__":
    unittest.main()
