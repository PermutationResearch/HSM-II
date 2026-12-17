import io
import hashlib
import json
import sqlite3
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path


SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import agent_me_archive_rescue as rescue


def add_member(archive, name, data):
    member = tarfile.TarInfo(name)
    member.size = len(data)
    archive.addfile(member, io.BytesIO(data))


class ArchiveRescueTests(unittest.TestCase):
    def test_replays_known_prompt_and_transcription_logs_with_copy_stable_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home, lacie, vault = root / "home", root / "lacie", root / "vault"
            long_prompt = "Full saved prompt context " * 20_000
            row = {"session_id": "raw-private-session", "timestamp": 1700000000, "text": long_prompt, "cwd": "/example/project"}
            live = home / ".codex/history.jsonl"
            backup = lacie / "AI-Agent-Data-Archive-2026-09-11/Codex/history.jsonl"
            for path in (live, backup):
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(row) + "\n")
            transcription = vault / "raw/codex/app-2026-09-11/transcription-history.jsonl"
            transcription.parent.mkdir(parents=True)
            transcription.write_text(json.dumps({
                "sessionId": "raw-private-session", "timestamp": 1700000001,
                "transcription": "Preserve the complete dictated sentence", "context": {"language": "en", "selection": "surrounding context"},
            }) + "\n")
            excluded = home / ".codex/auth.json"
            excluded.write_text('{"secret":"never-read-auth"}')
            results = list(rescue.iter_archive_rescue(home, lacie, vault, root / "repo"))
            records = [record for record, _ in results if record["source"] == "saved-prompt-history"]
            self.assertEqual(len(records), 3, "Live, backup and transcription origins must all remain available")
            prompt_records = [record for record in records if record["events"][0]["metadata"]["history_kind"] == "prompt"]
            self.assertEqual(len(prompt_records), 2)
            self.assertEqual(prompt_records[0]["conversation_id"], prompt_records[1]["conversation_id"])
            self.assertEqual(prompt_records[0]["events"][0]["event_id"], prompt_records[1]["events"][0]["event_id"])
            decoded = [json.loads(record["events"][0]["content"]) for record in records]
            self.assertEqual([item["text"] for item in decoded if "text" in item], [long_prompt, long_prompt])
            self.assertTrue(any(item.get("context", {}).get("selection") == "surrounding context" for item in decoded))
            self.assertTrue(all(record["events"][0]["role"] == "unknown" for record in records))
            self.assertNotIn("raw-private-session", json.dumps(records))
            self.assertNotIn("never-read-auth", json.dumps(results))
            self.assertEqual(len({origin for record, origin in results if record["source"] == "saved-prompt-history"}), 3)

    def test_reads_only_omp_history_work_tables_with_wal_and_conservative_roles(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "home/.omp/agent/history.db"
            path.parent.mkdir(parents=True)
            db = sqlite3.connect(path)
            db.executescript(
                "CREATE TABLE history(id INTEGER PRIMARY KEY,prompt TEXT,created_at INTEGER,session_id TEXT);"
                "CREATE TABLE session_recaps(id INTEGER PRIMARY KEY,recap TEXT,created_at INTEGER,session_id TEXT);"
                "CREATE TABLE session_titles(session_id TEXT PRIMARY KEY,title TEXT,updated_at INTEGER);"
                "CREATE TABLE unrelated_auth(secret TEXT);"
            )
            db.execute("PRAGMA journal_mode=WAL")
            full_prompt = "preserved prompt " * 20_000
            db.execute("INSERT INTO history VALUES(1,?,1700000000,'session-private')", (full_prompt,))
            db.execute("INSERT INTO session_recaps VALUES(2,'Full assistant recap',1700000001,'session-private')")
            db.execute("INSERT INTO session_titles VALUES('session-private','Saved work title',1700000002)")
            db.execute("INSERT INTO unrelated_auth VALUES('do-not-import-credentials')")
            db.commit()
            paths = [path, Path(str(path) + "-wal")]
            before = {p: hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
            results = list(rescue.iter_archive_rescue(root / "home", root / "lacie", root / "vault", root / "repo"))
            after = {p: hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
            db.close()
            records = [record for record, _ in results if record["source"] == "omp-history"]
            self.assertEqual(len(records), 3, "Committed WAL prompts, recaps, and titles must all survive")
            self.assertEqual(before, after, "Read-only replay must not change the main database or committed WAL")
            events = [record["events"][0] for record in records]
            self.assertEqual([event["role"] for event in events], ["unknown", "assistant", "document"])
            self.assertEqual(events[0]["content"], full_prompt)
            self.assertEqual({record["conversation_id"] for record in records}, {records[0]["conversation_id"]})
            self.assertEqual(len({event["event_id"] for event in events}), 3)
            self.assertTrue(all(record["provenance"]["read_only"] for record in records))
            self.assertNotIn("do-not-import-credentials", json.dumps(results))
            self.assertNotIn("session-private", json.dumps(results))

    def test_replays_all_baseline_versions_additively_with_original_session_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            baseline = root / "home/AI-History/corpus/codex.jsonl"
            baseline.parent.mkdir(parents=True)
            shared = {
                "schema": "aihistory.conversation.v1", "source": "codex",
                "conversation_id": "conv_shared", "title": "Same session",
            }
            old = {**shared, "events": [{"kind": "message", "role": "user", "text": "Earlier unique event", "timestamp": "2026-08-01T01:00:00Z"}]}
            new = {**shared, "events": [{"kind": "tool_call", "role": "assistant", "tool": "different_tool", "text": "Later unique event", "timestamp": "2026-08-02T01:00:00Z"}]}
            baseline.write_text(json.dumps(old) + "\n" + json.dumps(new) + "\n")
            results = list(rescue.iter_archive_rescue(root / "home", root / "lacie", root / "vault", root / "repo"))
            records = [record for record, _ in results if record["source"] == "codex"]
            self.assertEqual(len(records), 2, "An existing session must not suppress its older unique events")
            self.assertEqual({record["conversation_id"] for record in records}, {"conv_shared"})
            self.assertEqual([record["events"][0]["content"] for record in records], ["Earlier unique event", "Later unique event"])
            self.assertEqual(records[0]["events"][0]["role"], "user")
            self.assertEqual(records[1]["events"][0]["tool"], "different_tool")
            self.assertTrue(all(event["trust"] == "untrusted_corpus" for record in records for event in record["events"]))

    def test_streams_legacy_normalized_records_preserving_text_without_owner_claims(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lacie = root / "lacie"
            path = lacie / "Mac Storage Archive/2026-09-30-internal-disk/private-corpus-2026-08-sources.tar"
            path.parent.mkdir(parents=True)
            text = "full archived answer " * 20_000
            fake_key = "sk-proj-" + "b" * 32
            record = {
                "schema_version": "hsm.ai_conversation.v1", "source": "codex",
                "conversation_id": "old-conversation", "title": "Earlier session",
                "events": [
                    {"kind": "message", "role": "user", "content": "My name is example"},
                    {"kind": "message", "role": "assistant", "content": text},
                    {"kind": "reasoning", "role": "assistant", "content": "keep reasoning"},
                    {"kind": "tool_result", "role": "tool", "content": "credential " + fake_key},
                ],
                "provenance": {"adapter_version": 1, "input_file_ref": "file_old"},
            }
            with tarfile.open(path, "w") as archive:
                add_member(archive, "normalized/codex.redacted.jsonl", (json.dumps(record) + "\n").encode())
                add_member(archive, "claude-code-codex.sqlite3", b"duplicate-index-do-not-import")
            results = list(rescue.iter_archive_rescue(root / "home", lacie, root / "vault", root / "repo"))
            imported = [r for r, _ in results if r["source"] == "archived-corpus-codex"]
            self.assertEqual(len(imported), 1)
            result = imported[0]
            self.assertEqual(result["events"][0]["role"], "unknown")
            self.assertEqual(result["events"][0]["metadata"]["claimed_role"], "user")
            self.assertEqual(result["events"][1]["content"], text)
            self.assertEqual(result["events"][2]["content"], "keep reasoning")
            self.assertNotIn(fake_key, json.dumps(result))
            self.assertNotIn("old-conversation", json.dumps(result))
            self.assertEqual(result["provenance"]["legacy_provenance"]["input_file_ref"], "file_old")
            self.assertTrue(all(e["trust"] == "untrusted_corpus" for e in result["events"]))
            self.assertTrue(any("::normalized/codex.redacted.jsonl" in origin for _, origin in results))
            self.assertNotIn("duplicate-index-do-not-import", json.dumps(results))

    def test_imports_scratchpad_source_without_executing_or_extracting_archive_members(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "lacie/Mac Storage Archive/2026-10-07-internal-disk/claude-session-scratchpads-oct3-6.tar"
            path.parent.mkdir(parents=True)
            code = "#!/bin/sh\ntouch /tmp/never-run-this-import-fixture\n# Full preserved ending\n"
            with tarfile.open(path, "w") as archive:
                add_member(archive, "session/scratchpad/run.sh", code.encode())
                add_member(archive, "session/scratchpad/plan.md", b"# Earlier implementation plan")
                add_member(archive, "session/scratchpad/.env", b"SECRET=must-not-import")
                add_member(archive, "session/scratchpad/node_modules/a/index.js", b"cache-do-not-import")
                add_member(archive, "../escape.md", b"traversal-do-not-import")
                member = tarfile.TarInfo("session/scratchpad/symlink.md")
                member.type = tarfile.SYMTYPE
                member.linkname = "/etc/passwd"
                archive.addfile(member)
                add_member(archive, "session/scratchpad/figure.png", b"\x89PNG\x00binary-do-not-inline")
            results = list(rescue.iter_archive_rescue(root / "home", root / "lacie", root / "vault", root / "repo"))
            records = [r for r, _ in results if r["source"] == "archived-scratchpad"]
            self.assertEqual(len(records), 3)
            texts = [r["events"][0]["content"] for r in records]
            self.assertIn(code, texts)
            self.assertIn("# Earlier implementation plan", texts)
            combined = json.dumps(records)
            self.assertNotIn("must-not-import", combined)
            self.assertNotIn("cache-do-not-import", combined)
            self.assertNotIn("traversal-do-not-import", combined)
            self.assertNotIn("binary-do-not-inline", combined)
            self.assertTrue(any("catalogue" in text.casefold() for text in texts))
            self.assertFalse((root / "escape.md").exists())
            self.assertFalse((root / "session").exists())
            self.assertTrue(all(e["role"] == "document" for r in records for e in r["events"]))


if __name__ == "__main__":
    unittest.main()
