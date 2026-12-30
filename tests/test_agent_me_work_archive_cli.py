import hashlib
import io
import json
import os
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class WorkArchiveCliTests(unittest.TestCase):
    def test_complete_local_import_is_standalone_and_keeps_sources(self):
        kit = Path(os.environ.get("AIHISTORY_KIT", Path.home() / "ai-history-kit"))
        if not (kit / "aihistory").is_dir():
            self.skipTest("Local ai-history-kit dependency is not installed")
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            home, repo, output = base / "home", base / "repo", base / "output"

            def jsonl(path, rows):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("".join(json.dumps(row) + "\n" for row in rows))

            jsonl(
                home / ".claude/projects/project/session.jsonl",
                [
                    {
                        "type": "user",
                        "sessionId": "claude-fixture",
                        "cwd": "/workspace",
                        "timestamp": "2026-01-01T00:00:00Z",
                        "message": {"content": "Claude archive needle"},
                    },
                    {
                        "type": "assistant",
                        "sessionId": "claude-fixture",
                        "timestamp": "2026-01-01T00:00:01Z",
                        "message": {"content": "Created Claude work"},
                    },
                ],
            )
            jsonl(
                home / ".codex/sessions/rollout-2026-01-01T00-00-00-fixture.jsonl",
                [
                    {
                        "type": "session_meta",
                        "payload": {"id": "codex-fixture", "source": "cli"},
                    },
                    {
                        "type": "response_item",
                        "payload": {
                            "type": "message",
                            "role": "assistant",
                            "content": [
                                {"type": "output_text", "text": "Codex archive needle"}
                            ],
                        },
                    },
                ],
            )
            jsonl(
                home / ".omp/agent/sessions/project/session.jsonl",
                [
                    {
                        "type": "session",
                        "version": 3,
                        "id": "omp-fixture",
                        "timestamp": "2026-01-01T00:00:00Z",
                        "cwd": "/workspace",
                    },
                    {
                        "type": "message",
                        "id": "message-1",
                        "timestamp": "2026-01-01T00:00:01Z",
                        "message": {
                            "role": "user",
                            "attribution": "user",
                            "content": [{"type": "text", "text": "OMP archive needle"}],
                        },
                    },
                ],
            )
            skill = repo / "skills/example/SKILL.md"
            skill.parent.mkdir(parents=True)
            skill.write_text("# Example skill\nSaved capability needle")
            source = home / ".codex/thread_history_1.sqlite"
            db = sqlite3.connect(source)
            db.execute(
                "CREATE TABLE thread_items(thread_id TEXT,turn_id TEXT,item_id TEXT,rollout_ordinal INTEGER,created_at_ms INTEGER,item_json TEXT,item_type TEXT,PRIMARY KEY(thread_id,turn_id,item_id))"
            )
            db.execute(
                "INSERT INTO thread_items VALUES(?,?,?,?,?,?,?)",
                (
                    "thread-fixture",
                    "turn-1",
                    "item-1",
                    1,
                    1767225600000,
                    json.dumps(
                        {
                            "type": "agentMessage",
                            "id": "item-1",
                            "text": "Projection archive needle",
                        }
                    ),
                    "agentMessage",
                ),
            )
            db.commit()
            db.close()
            before = hashlib.sha256(source.read_bytes()).hexdigest()
            archives = base / "lacie/Mac Storage Archive/2026-01-02-internal-disk"
            archives.mkdir(parents=True)
            archive_name = "codex-sessions-before-2026-01-02.tar"
            # exFAT stores Finder metadata beside the real file as AppleDouble.
            (archives / ("._" + archive_name)).write_bytes(
                bytes.fromhex("0005160700020000") + bytes(4088)
            )
            payload = (
                json.dumps(
                    {
                        "type": "session_meta",
                        "payload": {"id": "tar-fixture", "source": "cli"},
                    }
                )
                + "\n"
                + json.dumps(
                    {
                        "type": "response_item",
                        "payload": {
                            "type": "message",
                            "role": "assistant",
                            "content": [
                                {"type": "output_text", "text": "tarredneedle"}
                            ],
                        },
                    }
                )
                + "\n"
            ).encode()
            with tarfile.open(archives / archive_name, "w") as archive:
                member = tarfile.TarInfo(
                    "sessions/rollout-2026-01-01T00-00-00-tar-fixture.jsonl"
                )
                member.size = len(payload)
                archive.addfile(member, io.BytesIO(payload))
            result = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "scripts/agent_me_work_archive.py"),
                    "--home",
                    str(home),
                    "--repo",
                    str(repo),
                    "--lacie",
                    str(base / "lacie"),
                    "--vault",
                    str(base / "vault"),
                    "--history-kit",
                    str(kit),
                    "--output",
                    str(output),
                ],
                capture_output=True,
                text=True,
                timeout=90,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads((output / "IMPORT.json").read_text())
            self.assertTrue(report["completed"])
            self.assertEqual(report["quick_check"], "ok")
            self.assertEqual(
                report["sha256"],
                hashlib.sha256(
                    (output / "work-index.sqlite3").read_bytes()
                ).hexdigest(),
            )
            self.assertEqual(before, hashlib.sha256(source.read_bytes()).hexdigest())
            self.assertTrue(
                (
                    output
                    / "raw-snapshots/live-codex-thread-history.sqlite3.receipt.json"
                ).is_file()
            )
            sources = {row["source"] for row in report["sources"]}
            self.assertTrue(
                {"claude-code", "codex", "omp", "codex-thread-history", "saved-work"}
                <= sources
            )
            immutable = sqlite3.connect(
                (output / "work-index.sqlite3").as_uri() + "?mode=ro&immutable=1",
                uri=True,
            )
            try:
                self.assertEqual(
                    immutable.execute("PRAGMA journal_mode").fetchone()[0], "delete"
                )
                self.assertGreater(
                    immutable.execute(
                        "SELECT count(*) FROM document_fts WHERE document_fts MATCH 'needle'"
                    ).fetchone()[0],
                    3,
                )
                self.assertEqual(
                    immutable.execute(
                        "SELECT count(*) FROM document_fts WHERE document_fts MATCH 'tarredneedle'"
                    ).fetchone()[0],
                    1,
                )
            finally:
                immutable.close()
            self.assertFalse((output / "work-index.sqlite3-wal").exists())


if __name__ == "__main__":
    unittest.main()
