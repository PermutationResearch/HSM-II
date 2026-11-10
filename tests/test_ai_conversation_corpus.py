import hashlib
import importlib.util
import json
import stat
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "ai_conversation_corpus.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ai_conversation_corpus", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load conversation corpus module from {MODULE_PATH}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class ConversationCorpusTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.module = load_module()

    def test_redacts_nested_keys_token_shapes_and_home_paths(self):
        report = self.module.RedactionReport()
        fake_openai_key = "sk-proj-" + ("a" * 26)
        value = self.module.redact_value(
            {
                "authorization": "Bearer abcdefghijklmnopqrstuvwxyz",
                "note": f"key {fake_openai_key} at /Users/example/work",
                "compound": (
                    f"api_key=prefix-{fake_openai_key}-suffix Bearer {fake_openai_key}"
                ),
                "token_count": 42,
            },
            report,
            home_path="/Users/example",
        )

        self.assertEqual(value["authorization"], "[redacted]")
        self.assertNotIn("sk-proj-", value["note"])
        self.assertIn("$HOME/work", value["note"])
        self.assertEqual(value["token_count"], 42)
        self.assertGreaterEqual(report.total, 3)
        self.assertEqual(self.module.scan_text(json.dumps(value)), {})

    def test_chatgpt_uses_active_branch_and_hashes_identifiers(self):
        export = [
            {
                "id": "conversation-secret-id",
                "title": "Planning",
                "create_time": 1,
                "update_time": 3,
                "current_node": "assistant-node",
                "mapping": {
                    "root": {"id": "root", "parent": None, "message": None},
                    "user-node": {
                        "id": "user-node",
                        "parent": "root",
                        "message": {
                            "id": "user-message",
                            "author": {"role": "user"},
                            "create_time": 2,
                            "content": {"content_type": "text", "parts": ["hello"]},
                        },
                    },
                    "assistant-node": {
                        "id": "assistant-node",
                        "parent": "user-node",
                        "message": {
                            "id": "assistant-message",
                            "author": {"role": "assistant"},
                            "create_time": 3,
                            "content": {"content_type": "text", "parts": ["world"]},
                        },
                    },
                    "abandoned-branch": {
                        "id": "abandoned-branch",
                        "parent": "user-node",
                        "message": {
                            "id": "abandoned-message",
                            "author": {"role": "assistant"},
                            "create_time": 2.5,
                            "content": {"content_type": "text", "parts": ["ignore"]},
                        },
                    },
                },
            }
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "conversations.json"
            path.write_text(json.dumps(export), encoding="utf-8")
            report = self.module.RedactionReport()
            records = list(self.module.normalize_source("chatgpt", path, report))

        self.assertEqual(len(records), 1)
        record = records[0]
        self.assertEqual(record["schema_version"], "hsm.ai_conversation.v1")
        self.assertNotEqual(record["conversation_id"], "conversation-secret-id")
        self.assertEqual([event["content"] for event in record["events"]], ["hello", "world"])
        self.assertTrue(all(event["trust"] == "untrusted_corpus" for event in record["events"]))
        self.assertNotIn("conversations.json", json.dumps(record["provenance"]))

    def test_streams_unicode_json_array_across_small_chunks(self):
        expected = [{"text": "é" * 20}, {"text": "done"}]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "export.json"
            path.write_text(json.dumps(expected, ensure_ascii=False), encoding="utf-8")
            actual = list(self.module.iter_json_array(path, chunk_size=7))

        self.assertEqual(actual, expected)

    def test_claude_export_preserves_messages_and_minimizes_attachments(self):
        export = [
            {
                "uuid": "claude-conversation",
                "name": "Example",
                "created_at": "2026-01-01T00:00:00Z",
                "chat_messages": [
                    {
                        "uuid": "human-message",
                        "sender": "human",
                        "text": "question",
                        "created_at": "2026-01-01T00:00:01Z",
                        "attachments": [
                            {"file_name": "notes.txt", "file_size": 12, "extracted_content": "private"}
                        ],
                    },
                    {
                        "uuid": "assistant-message",
                        "sender": "assistant",
                        "text": "answer",
                        "created_at": "2026-01-01T00:00:02Z",
                    },
                ],
            }
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "conversations.json"
            path.write_text(json.dumps(export), encoding="utf-8")
            records = list(
                self.module.normalize_source("claude-export", path, self.module.RedactionReport())
            )

        events = records[0]["events"]
        self.assertEqual([event["role"] for event in events], ["user", "assistant"])
        self.assertEqual(events[0]["metadata"]["attachments"][0]["file_name"], "notes.txt")
        self.assertNotIn("extracted_content", events[0]["metadata"]["attachments"][0])

    def test_claude_code_captures_tool_use_and_tool_result(self):
        rows = [
            {
                "type": "assistant",
                "uuid": "assistant-event",
                "timestamp": "2026-01-01T00:00:01Z",
                "message": {
                    "model": "claude-test",
                    "content": [
                        {"type": "text", "text": "working"},
                        {"type": "tool_use", "id": "tool-1", "name": "Read", "input": {"path": "/tmp/a"}},
                    ],
                },
            },
            {
                "type": "user",
                "uuid": "result-event",
                "timestamp": "2026-01-01T00:00:02Z",
                "message": {
                    "content": [{"type": "tool_result", "tool_use_id": "tool-1", "content": "done"}]
                },
            },
        ]
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            path = sessions / "session.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            expected_digest = hashlib.sha256(path.read_bytes()).hexdigest()
            records = list(
                self.module.normalize_source("claude-code", sessions, self.module.RedactionReport())
            )

        self.assertEqual([event["kind"] for event in records[0]["events"]], ["message", "tool_call", "tool_result"])
        self.assertEqual(records[0]["provenance"]["input_sha256"], expected_digest)
        self.assertTrue(records[0]["provenance"]["source_stable_at_read"])

    def test_codex_captures_modern_response_item_tool_events(self):
        rows = [
            {"type": "session_meta", "payload": {"id": "session-1", "timestamp": "2026-01-01T00:00:00Z"}},
            {"type": "event_msg", "timestamp": "2026-01-01T00:00:01Z", "payload": {"type": "user_message", "message": "do it"}},
            {"type": "response_item", "timestamp": "2026-01-01T00:00:02Z", "payload": {"type": "custom_tool_call", "id": "call-item", "call_id": "call-1", "name": "shell", "arguments": "{\"cmd\":\"pwd\"}"}},
            {"type": "response_item", "timestamp": "2026-01-01T00:00:03Z", "payload": {"type": "custom_tool_call_output", "id": "result-item", "call_id": "call-1", "output": "ok"}},
            {"type": "response_item", "timestamp": "2026-01-01T00:00:04Z", "payload": {"type": "message", "id": "assistant-item", "role": "assistant", "content": [{"type": "output_text", "text": "done"}]}},
        ]
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            path = sessions / "rollout-test.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            records = list(self.module.normalize_source("codex", sessions, self.module.RedactionReport()))

        events = records[0]["events"]
        self.assertEqual([event["kind"] for event in events], ["message", "tool_call", "tool_result", "message"])
        self.assertEqual(events[1]["metadata"]["tool_name"], "shell")

    def test_pi_brain_portable_sessions_stream_into_canonical_records(self):
        sessions = [
            {
                "id": "anon-session-one",
                "source": "codex",
                "createdAt": "2026-01-01T00:00:00Z",
                "projectPath": "[path]",
                "messages": [
                    {
                        "role": "user",
                        "content": "I prefer concise answers.",
                        "timestamp": "2026-01-01T00:00:01Z",
                    },
                    {
                        "role": "assistant",
                        "content": '{"cmd":"pwd"}',
                        "timestamp": "2026-01-01T00:00:02Z",
                        "toolName": "shell",
                        "toolCallId": "call-one",
                    },
                    {
                        "role": "tool-result",
                        "content": "done",
                        "timestamp": "2026-01-01T00:00:03Z",
                        "toolCallId": "call-one",
                    },
                ],
            },
            {
                "id": "anon-session-two",
                "source": "claude",
                "projectPath": "[path]",
                "messages": [
                    {
                        "role": "user",
                        "content": "My name is Alex.",
                        "timestamp": "2026-01-02T00:00:01Z",
                    }
                ],
            },
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "sessions.jsonl"
            path.write_text(
                "".join(json.dumps(session) + "\n" for session in sessions),
                encoding="utf-8",
            )
            expected_digest = hashlib.sha256(path.read_bytes()).hexdigest()
            records = list(
                self.module.normalize_source(
                    "pi-brain", path, self.module.RedactionReport()
                )
            )

        self.assertEqual(len(records), 2)
        self.assertEqual(records[0]["source"], "pi-brain-codex")
        self.assertEqual(records[1]["source"], "pi-brain-claude")
        self.assertEqual(
            [event["kind"] for event in records[0]["events"]],
            ["message", "tool_call", "tool_result"],
        )
        self.assertEqual(records[0]["events"][1]["metadata"]["tool_name"], "shell")
        self.assertEqual(records[0]["provenance"]["input_sha256"], expected_digest)
        self.assertTrue(records[0]["provenance"]["source_stable_at_read"])

    def test_omp_preserves_authorship_tools_and_redacted_stable_session_identity(self):
        rows = [
            {"type": "title", "title": "A project session"},
            {"type": "session", "id": "session-one", "timestamp": "2026-01-01T00:00:00Z", "cwd": "/private/project"},
            {"type": "message", "id": "owner-turn", "parentId": None, "timestamp": "2026-01-01T00:00:01Z",
             "message": {"role": "user", "attribution": "user", "content": [{"type": "text", "text": "I prefer plain answers."}]}},
            {"type": "message", "id": "agent-turn", "parentId": "owner-turn",
             "message": {"role": "user", "attribution": "agent", "content": "I prefer generated worker instructions."}},
            {"type": "message", "id": "synthetic-turn",
             "message": {"role": "user", "synthetic": True, "content": "Injected context"}},
            {"type": "message", "id": "assistant-turn", "parentId": "agent-turn",
             "message": {"role": "assistant", "model": "fixture-model", "content": [
                 {"type": "thinking", "thinking": "Consider the task"},
                 {"type": "toolCall", "id": "call-one", "name": "bash", "arguments": {"command": "pwd", "api_key": "fixture-secret-value"}},
                 {"type": "text", "text": "Finished"}]}},
            {"type": "message", "id": "tool-turn", "message": {
                "role": "toolResult", "toolCallId": "call-one", "toolName": "bash", "isError": False,
                "content": [{"type": "text", "text": "safe output"}, {"type": "image", "data": "private-image-bytes", "mimeType": "image/png"}]}},
            {"type": "compaction", "id": "summary", "summary": "Summarized harness context"},
            {"type": "custom_message", "id": "notification", "attribution": "agent", "content": "Worker completed"},
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "first.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            copy = path.with_name("renamed.jsonl")
            copy.write_bytes(path.read_bytes())
            record = list(self.module.normalize_source("omp", path, self.module.RedactionReport()))[0]
            renamed = list(self.module.normalize_source("omp", copy, self.module.RedactionReport()))[0]
            expected_sha256 = hashlib.sha256(path.read_bytes()).hexdigest()

        self.assertEqual(record["conversation_id"], renamed["conversation_id"])
        self.assertEqual(record["source"], "omp")
        self.assertEqual(record["title"], "A project session")
        events = record["events"]
        self.assertEqual([event["role"] for event in events], [
            "user", "agent", "harness", "assistant", "assistant", "assistant", "tool", "tool", "harness", "agent",
        ])
        self.assertEqual([event["kind"] for event in events[3:7]], ["reasoning", "tool_call", "message", "tool_result"])
        self.assertEqual(events[4]["metadata"]["call_id"], events[6]["metadata"]["call_id"])
        self.assertEqual(events[4]["content"]["api_key"], "[redacted]")
        self.assertNotIn("fixture-secret-value", json.dumps(record))
        self.assertNotIn("private-image-bytes", json.dumps(record))
        self.assertEqual(events[7]["kind"], "attachment")
        self.assertEqual(events[7]["metadata"]["media_type"], "image/png")
        self.assertEqual(record["provenance"]["input_sha256"], expected_sha256)
        self.assertTrue(record["provenance"]["source_stable_at_read"])
        self.assertTrue(all(event["trust"] == "untrusted_corpus" for event in events))

    def test_omp_worker_fallback_transcripts_do_not_claim_owner_authorship(self):
        rows = [
            {"recordType": "message", "role": "user", "sourceEventType": "initial_prompt", "message": {"role": "user", "content": "Review the changes"}},
            {"recordType": "stderr", "text": "Worker process failed"},
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "worker_transcript.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            records = list(self.module.normalize_source("omp", path, self.module.RedactionReport()))
        self.assertEqual(len(records), 1)
        self.assertEqual([event["role"] for event in records[0]["events"]], ["agent", "tool"])
        self.assertEqual([event["content"] for event in records[0]["events"]], ["Review the changes", "Worker process failed"])

    def test_atomic_writer_uses_private_permissions_and_verifier_is_clean(self):
        record = {
            "schema_version": "hsm.ai_conversation.v1",
            "source": "fixture",
            "conversation_id": "conv_fixture",
            "events": [
                {"kind": "message", "role": "user", "content": "safe", "trust": "untrusted_corpus"},
                {
                    "kind": "message",
                    "role": "assistant",
                    "content": {"first": "http://user", "second": "password@host"},
                    "trust": "untrusted_corpus",
                },
            ],
        }
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "normalized.jsonl"
            self.module.write_records_atomic(output, [record], overwrite=False)
            mode = stat.S_IMODE(output.stat().st_mode)
            findings = self.module.scan_file(output)

        self.assertEqual(mode, 0o600)
        self.assertEqual(findings, {})

    def test_refuses_symlink_input(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "target.json"
            link = Path(directory) / "link.json"
            target.write_text("[]", encoding="utf-8")
            link.symlink_to(target)

            with self.assertRaises(ValueError):
                self.module.normalize_source(
                    "chatgpt", link, self.module.RedactionReport()
                )


if __name__ == "__main__":
    unittest.main()
