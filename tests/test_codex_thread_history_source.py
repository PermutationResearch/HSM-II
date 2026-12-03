import base64
import hashlib
import importlib.util
import json
import sqlite3
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def load_module(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def create_database(path):
    db = sqlite3.connect(path)
    for table in ("thread_items", "thread_realtime_items"):
        db.execute(
            f"CREATE TABLE {table}(thread_id TEXT, item_id TEXT, rollout_ordinal INTEGER, "
            "created_at_ms INTEGER, item_json TEXT, item_type TEXT, "
            "PRIMARY KEY(thread_id,item_id))"
        )
    db.commit()
    return db


def insert_item(db, thread, ordinal, payload, table="thread_items"):
    db.execute(
        f"INSERT INTO {table} VALUES(?,?,?,?,?,?)",
        (thread, payload["id"], ordinal, 1_700_000_000_000 + ordinal, json.dumps(payload), payload["type"]),
    )


class CodexThreadHistoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.source = load_module("codex_thread_history_source")
        cls.corpus = load_module("ai_conversation_corpus")

    def test_preserves_full_messages_reasoning_tools_and_realtime_with_redaction(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "history.sqlite"
            db = create_database(path)
            full_text = "begin " + "long output " * 20_000 + " end"
            secret = "sk-proj-" + "a" * 32
            insert_item(db, "private-thread", 4, {
                "type": "commandExecution", "id": "shell-private", "command": "printf result",
                "aggregatedOutput": full_text + " " + secret, "exitCode": 0,
            })
            insert_item(db, "private-thread", 2, {
                "type": "agentMessage", "id": "answer-private", "text": full_text,
            })
            insert_item(db, "private-thread", 1, {
                "type": "userMessage", "id": "user-private",
                "content": [{"type": "text", "text": "Please continue"}],
            })
            insert_item(db, "private-thread", 3, {
                "type": "reasoning", "id": "reasoning-private",
                "summary": ["summary"], "content": [full_text],
            })
            insert_item(db, "private-thread", 5, {
                "type": "fileChange", "id": "change-private",
                "changes": [{"path": "example.py", "diff": full_text}],
            })
            insert_item(db, "private-thread", 6, {
                "type": "futureItem", "id": "future-private", "extra": full_text,
            }, "thread_realtime_items")
            db.commit()
            db.close()
            before = hashlib.sha256(path.read_bytes()).hexdigest()
            report = self.corpus.RedactionReport()
            records = list(self.source.normalize_thread_history(path, report, batch_size=1))
            after = hashlib.sha256(path.read_bytes()).hexdigest()

            self.assertEqual(before, after, "Import must leave the source database unchanged")
            self.assertEqual(len(records), 1)
            record = records[0]
            self.assertEqual(record["source"], "codex-thread-history")
            self.assertEqual(record["schema_version"], "hsm.ai_conversation.v1")
            events = record["events"]
            self.assertEqual([e["kind"] for e in events], [
                "message", "message", "reasoning", "tool_call", "tool_result", "tool_result", "tool_result",
            ])
            self.assertEqual(events[0]["role"], "unknown", "DB-only prompts cannot establish owner authorship")
            self.assertEqual(events[1]["content"], full_text)
            self.assertEqual(events[2]["content"]["content"], [full_text])
            self.assertEqual(events[4]["content"], full_text + " [redacted:openai_key]")
            self.assertEqual(events[5]["content"]["changes"][0]["diff"], full_text)
            self.assertEqual(events[6]["content"]["extra"], full_text)
            self.assertNotIn("private-thread", json.dumps(record))
            self.assertNotIn("answer-private", json.dumps(record))
            self.assertNotIn(secret, json.dumps(record))
            self.assertEqual(record["provenance"]["read_only"], True)
            self.assertNotIn("input_sha256", record["provenance"], "WAL-aware reads are not file snapshots")
            self.assertFalse((path.parent / (path.name + "-journal")).exists())

    def test_reads_committed_wal_data_and_separates_harness_from_unverified_prompts(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "history.sqlite"
            db = create_database(path)
            db.execute("PRAGMA journal_mode=WAL")
            insert_item(db, "thread-b", 1, {
                "type": "userMessage", "id": "harness", "content": [
                    {"type": "text", "text": "# AGENTS.md instructions for /example\n<INSTRUCTIONS>rules</INSTRUCTIONS>"}
                ],
            })
            insert_item(db, "thread-a", 2, {
                "type": "userMessage", "id": "human-looking", "content": [{"type": "text", "text": "I prefer tea"}],
            })
            db.commit()
            records = list(self.source.normalize_thread_history(path, self.corpus.RedactionReport()))
            db.close()
            self.assertEqual(len(records), 2, "Committed WAL entries must be visible")
            roles = {r["events"][0]["role"] for r in records}
            self.assertEqual(roles, {"harness", "unknown"})
            self.assertTrue(all(r["provenance"]["read_consistency"] == "sqlite_read_transaction" for r in records))

    def test_accepts_supplied_digest_without_rehashing_and_keeps_stable_ids(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "history.sqlite"
            db = create_database(path)
            insert_item(db, "thread", 1, {"type": "agentMessage", "id": "answer", "text": "done"})
            db.commit()
            db.close()
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            first = list(self.source.normalize_thread_history(path, self.corpus.RedactionReport(), source_sha256=digest))
            second = list(self.source.normalize_thread_history(path, self.corpus.RedactionReport(), immutable=True))
            self.assertEqual(first[0]["conversation_id"], second[0]["conversation_id"])
            self.assertEqual(first[0]["events"], second[0]["events"])
            self.assertEqual(first[0]["provenance"]["input_sha256"], digest)
            self.assertEqual(second[0]["provenance"]["immutable"], True)

    def test_catalogues_mcp_inline_media_without_truncating_text_or_other_long_values(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "history.sqlite"
            db = create_database(path)
            binary = b"\xff\xd8\xff\xe0" + bytes(range(256)) * 32
            encoded = base64.b64encode(binary).decode("ascii")
            long_text = "full tool result " * 20_000
            insert_item(db, "thread", 1, {
                "type": "mcpToolCall", "id": "mcp-image",
                "arguments": {"code": long_text},
                "result": {"content": [
                    {"type": "text", "text": long_text},
                    {"type": "image", "data": encoded, "mimeType": "image/jpeg", "_meta": {"detail": "original"}},
                    {"type": "audio", "data": encoded, "mimeType": "audio/wav"},
                    {"type": "image", "data": "invalid base64!", "mimeType": "image/jpeg"},
                    {"type": "text", "data": encoded, "text": long_text},
                ]},
            })
            db.commit()
            db.close()
            records = list(self.source.normalize_thread_history(path, self.corpus.RedactionReport()))
            event = records[0]["events"][0]
            content = event["content"]["result"]["content"]
            self.assertEqual(event["content"]["arguments"]["code"], long_text)
            self.assertEqual(content[0]["text"], long_text)
            self.assertNotIn("data", list(content[1]))
            self.assertEqual(content[1]["_meta"], {"detail": "original"})
            for asset in content[1:3]:
                reference = asset["binary_asset"]
                self.assertEqual(reference["sha256"], hashlib.sha256(binary).hexdigest())
                self.assertEqual(reference["encoded_bytes"], len(encoded))
                self.assertEqual(reference["decoded_bytes"], len(binary))
                self.assertEqual(reference["origin_event_ref"], event["event_id"])
                self.assertEqual(reference["raw_payload_preserved_in"], "source_database")
            self.assertEqual(content[3]["data"], "invalid base64!")
            self.assertEqual(content[4]["data"], encoded, "Only identified media blocks may be catalogued")


if __name__ == "__main__":
    unittest.main()
