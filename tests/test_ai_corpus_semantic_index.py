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
                    "message": {"content": "Please diagnose the database rollback failure."},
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

        with self.assertRaises(ValueError):
            self.module.build(
                ROOT / "private-index.sqlite3",
                [("claude-code", ROOT / "does-not-matter")],
                embedding_backend="none",
            )


if __name__ == "__main__":
    unittest.main()
