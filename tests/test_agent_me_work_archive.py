import hashlib
import importlib.util
import json
import os
import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location(
    "work_archive", SCRIPTS / "agent_me_work_archive.py"
)
work = importlib.util.module_from_spec(spec)
spec.loader.exec_module(work)


class WorkArchiveTests(unittest.TestCase):
    def test_preserves_complete_work_once_with_both_origins(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "work.sqlite3"
            archive = work.WorkArchive(path)
            content = (
                "start " + "recorded implementation " * 300 + " unique-archival-ending"
            )
            record = {
                "source": "omp",
                "conversation_id": "conv_example",
                "events": [
                    {"kind": "message", "role": "assistant", "content": content}
                ],
            }
            archive.add(record, "native/session.jsonl")
            archive.add(record, "backup.tar::session.jsonl")
            report = archive.finish()
            self.assertEqual(report["counts"]["events"], 1)
            self.assertEqual(report["counts"]["duplicate_events_skipped"], 1)
            with closing(sqlite3.connect(path)) as db:
                stored = "".join(
                    r[0]
                    for r in db.execute(
                        "SELECT excerpt FROM documents ORDER BY ordinal,chunk_index"
                    )
                )
                self.assertEqual(stored, content)
                self.assertEqual(
                    db.execute("SELECT count(*) FROM record_origins").fetchone()[0], 2
                )
            hits = work.index.search(path, "unique-archival-ending", mode="lexical")
            self.assertTrue(hits["results"])
            self.assertEqual(report["document_scope"], "all_events")
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def test_resumes_candidate_without_losing_previous_text_or_double_counting(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "work.sqlite3"
            record = {
                "source": "codex",
                "conversation_id": "conv_a",
                "events": [
                    {
                        "role": "assistant",
                        "kind": "message",
                        "content": "Preserved old work",
                    }
                ],
            }
            first = work.WorkArchive(path)
            for number in range(100):
                first.add(record, f"first{number}")
            first.finish()
            resumed = work.WorkArchive(path, resume=True)
            resumed.add(record, "duplicate")
            resumed.add(
                {
                    "source": "omp",
                    "conversation_id": "conv_b",
                    "events": [
                        {
                            "role": "assistant",
                            "kind": "message",
                            "content": "Added new work",
                        }
                    ],
                },
                "second",
            )
            result = resumed.finish()
            self.assertEqual(result["counts"]["events"], 2)
            self.assertEqual(result["counts"]["documents"], 2)
            with closing(sqlite3.connect(path)) as db:
                self.assertEqual(
                    db.execute("SELECT count(*) FROM record_origins").fetchone()[0], 102
                )

    def test_parallel_tools_with_identical_arguments_keep_distinct_actions(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = work.WorkArchive(Path(directory) / "work.sqlite3")
            archive.add(
                {
                    "source": "claude-code",
                    "conversation_id": "conv_tools",
                    "events": [
                        {
                            "kind": "tool_call",
                            "role": "assistant",
                            "timestamp": "2026-01-01",
                            "content": "{}",
                            "tool": "list_files",
                        },
                        {
                            "kind": "tool_call",
                            "role": "assistant",
                            "timestamp": "2026-01-01",
                            "content": "{}",
                            "tool": "system_status",
                        },
                    ],
                },
                "session",
            )
            self.assertEqual(archive.finish()["counts"]["events"], 2)

    def test_resume_reuses_unchanged_input_but_reads_changed_input(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "source.jsonl"
            source.write_text("old input")
            os.utime(source, (1, 1))
            path = root / "output/work.sqlite3"
            record = {
                "source": "codex",
                "conversation_id": "conv_a",
                "events": [
                    {"role": "assistant", "kind": "message", "content": "Saved work"}
                ],
            }
            first = work.WorkArchive(path)
            fingerprint, _ = first.seen_file("codex", source, str(source))
            first.add(record, str(source))
            first.remember_file(fingerprint, record)
            first.finish()
            resumed = work.WorkArchive(path, resume=True)
            self.assertTrue(resumed.seen_file("codex", source, str(source))[1])
            source.write_text("changed input")
            os.utime(source, (resumed.started_at + 10, resumed.started_at + 10))
            self.assertFalse(resumed.seen_file("codex", source, str(source))[1])
            self.assertEqual(resumed.finish()["counts"].get("unchanged_inputs_reused", 0), 1)

    def test_catalogue_mirror_reuses_already_verified_content(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            original, mirror = root / "original.jsonl", root / "mirror.jsonl"
            original.write_text("identical input")
            mirror.write_text("identical input")
            os.utime(mirror, (1, 1))
            catalogue = root / "CATALOG.json"
            catalogue.write_text(
                json.dumps(
                    {
                        "files": {
                            "mirror.jsonl": {
                                "size": mirror.stat().st_size,
                                "sha256": hashlib.sha256(
                                    mirror.read_bytes()
                                ).hexdigest(),
                            }
                        }
                    }
                )
            )
            archive = work.WorkArchive(
                root / "output/work.sqlite3", catalogue=catalogue
            )
            record = {
                "source": "codex",
                "conversation_id": "conv_a",
                "events": [
                    {"role": "assistant", "kind": "message", "content": "Saved work"}
                ],
            }
            fingerprint, seen = archive.seen_file("codex", original, str(original))
            self.assertFalse(seen)
            archive.add(record, str(original))
            archive.remember_file(fingerprint, record)
            self.assertTrue(archive.seen_file("codex", mirror, str(mirror))[1])
            report = archive.finish()
            self.assertEqual(report["counts"].get("catalogue_declared_mirrors_reused", 0), 1)
            self.assertEqual(report["counts"]["events"], 1)

    def test_secret_redaction_and_owner_roles_remain_separate(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "work.sqlite3"
            archive = work.WorkArchive(path)
            archive.add(
                {
                    "source": "codex",
                    "conversation_id": "conv_example",
                    "events": [
                        {
                            "kind": "message",
                            "role": "user",
                            "content": "My project is Iris",
                        },
                        {
                            "kind": "message",
                            "role": "assistant",
                            "content": "api_key=" + "x" * 30,
                        },
                    ],
                },
                "session.jsonl",
            )
            report = archive.finish()
            with closing(sqlite3.connect(path)) as db:
                rows = db.execute(
                    "SELECT role,excerpt FROM documents ORDER BY ordinal"
                ).fetchall()
            self.assertEqual([r[0] for r in rows], ["user", "assistant"])
            self.assertNotIn("x" * 30, rows[1][1])
            self.assertEqual(report["roles"], {"user": 1, "assistant": 1})
            self.assertFalse(report["promotion_side_effects"])
            self.assertEqual(json.loads(json.dumps(report))["quick_check"], "ok")


if __name__ == "__main__":
    unittest.main()
