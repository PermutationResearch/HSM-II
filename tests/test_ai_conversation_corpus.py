import importlib.util
import hashlib
import json
import stat
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "ai_conversation_corpus.py"

try:
    from compression import zstd as _zstd  # noqa: F401  (Python 3.14+)
    HAS_STDLIB_ZSTD = True
except ImportError:
    HAS_STDLIB_ZSTD = False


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
                "note": "key {} at /Users/example/work".format(fake_openai_key),
                "compound": (
                    "api_key=prefix-{}-suffix Bearer {}".format(
                        fake_openai_key, fake_openai_key
                    )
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

    def test_redacts_credentials_named_by_any_prefix(self):
        fake_secret = "abcdefgh" + "12345678"
        cases = {
            "token={}": "token=[redacted]",
            "GITHUB_TOKEN={}": "GITHUB_TOKEN=[redacted]",
            'export REFRESH_TOKEN="{}"': 'export REFRESH_TOKEN="[redacted]"',
            "CLIENT_SECRET={}": "CLIENT_SECRET=[redacted]",
            '{{"client_secret": "{}"}}': '{"client_secret": "[redacted]"}',
            "DATABASE_PASSWORD={}": "DATABASE_PASSWORD=[redacted]",
            "STRIPE_API_KEY={}": "STRIPE_API_KEY=[redacted]",
            "AWS_SECRET_ACCESS_KEY={}": "AWS_SECRET_ACCESS_KEY=[redacted]",
        }
        for template, expected in cases.items():
            with self.subTest(template=template):
                redacted = self.module.redact_text(
                    template.format(fake_secret), self.module.RedactionReport()
                )
                self.assertEqual(redacted, expected, "credential value survived redaction")

    def test_keeps_settings_whose_names_only_mention_tokens_or_secrets(self):
        for text in (
            "max_tokens=128000000",
            '"token_count": 123456789',
            "tokenizer=cl100k_base",
            "password_reset_url=https://example.com/reset",
        ):
            with self.subTest(text=text):
                report = self.module.RedactionReport()
                self.assertEqual(
                    self.module.redact_text(text, report), text, "a non-secret setting was redacted"
                )
                self.assertEqual(report.total, 0)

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

    def test_claude_code_sessions_run_in_a_temp_folder_are_not_owner_text(self):
        # A `claude -p` started from inside the Claude desktop app records the desktop's
        # entrypoint, so the folder it ran in is the only sign it was a script's replay.
        sessions = {
            ("-private-tmp-claude-501-run-ws-abc", "replay", "/private/tmp/claude-501/run/ws-abc"): "replayed prompt",
            ("-private-var-folders-xy-T-eval-1", "nocwd", None): "probe prompt",
            ("-Users-someone-proj", "owner", "/Users/someone/proj"): "typed by the owner",
        }
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for (folder, name, cwd), text in sessions.items():
                row = {"type": "user", "uuid": name, "sessionId": name, "entrypoint": "claude-desktop",
                       "message": {"role": "user", "content": text}, **({"cwd": cwd} if cwd else {})}
                path = root / folder / "{}.jsonl".format(name)
                path.parent.mkdir()
                path.write_text(json.dumps(row) + "\n", encoding="utf-8")
            records = list(self.module.normalize_source("claude-code", root, self.module.RedactionReport()))

        roles = {record["events"][0]["content"]: record["events"][0]["role"] for record in records}
        self.assertEqual(
            roles,
            {"replayed prompt": "unverified_user", "probe prompt": "unverified_user", "typed by the owner": "user"},
            "a session that ran in a system temp folder was a script's run, not the owner typing",
        )

    def test_claude_code_labels_harness_injected_user_rows(self):
        def user_row(uuid, text, **flags):
            return {"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}, **flags}

        rows = [
            user_row("typed", "I prefer short answers."),
            user_row("shell", "<bash-input>ls</bash-input>"),
            user_row("skill-body", [{"type": "text", "text": "I usually cite primary sources."}], isMeta=True),
            user_row("compaction", "This session is being continued from a previous conversation.", isCompactSummary=True),
            user_row("subagent", "<task-notification>I completed the audit.</task-notification>"),
            user_row("reminder", "<system-reminder>Use the plan tool.</system-reminder>"),
            user_row("stdout", "<local-command-stdout>ok</local-command-stdout>"),
            user_row("interrupt", [{"type": "text", "text": "[Request interrupted by user]"}]),
        ]
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            (sessions / "session.jsonl").write_text(
                "".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8"
            )
            records = list(
                self.module.normalize_source("claude-code", sessions, self.module.RedactionReport())
            )

        roles = [event["role"] for event in records[0]["events"]]
        self.assertEqual(
            roles,
            ["user", "user", "harness", "harness", "harness", "harness", "harness", "harness"],
            "only text the owner typed may carry the user role",
        )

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

    @unittest.skipUnless(HAS_STDLIB_ZSTD, "needs Python 3.14+ compression.zstd")
    def test_codex_reads_compressed_rollouts(self):
        from compression import zstd

        rows = [
            {"type": "session_meta", "payload": {"id": "thread-zst", "source": "vscode"}},
            {
                "type": "response_item",
                "timestamp": "2026-10-06T08:00:01Z",
                "payload": {"type": "message", "id": "turn", "role": "user", "content": [{"type": "input_text", "text": "I prefer concise answers."}]},
            },
        ]
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            path = sessions / "rollout-2026-10-06T08-00-00-thread.jsonl.zst"
            path.write_bytes(zstd.compress("".join(json.dumps(row) + "\n" for row in rows).encode()))
            expected_digest = hashlib.sha256(path.read_bytes()).hexdigest()
            records = list(self.module.normalize_source("codex", sessions, self.module.RedactionReport()))

        self.assertEqual(len(records), 1, "a compressed rollout is a session like any other")
        self.assertEqual([event["content"] for event in records[0]["events"]], ["I prefer concise answers."])
        self.assertEqual(records[0]["provenance"]["input_sha256"], expected_digest)

    def test_codex_forked_thread_keeps_its_own_identity(self):
        rows = [
            {"type": "session_meta", "payload": {"id": "child-thread", "source": "vscode", "forked_from_id": "parent-thread"}},
            # A fork replays its parent's history, including the parent's session_meta.
            {"type": "session_meta", "payload": {"id": "parent-thread", "source": "vscode"}},
            {"type": "event_msg", "timestamp": "2026-01-01T00:00:01Z", "payload": {"type": "user_message", "message": "continue"}},
        ]
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            (sessions / "rollout-2026-01-01T00-00-00-child.jsonl").write_text(
                "".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8"
            )
            records = list(self.module.normalize_source("codex", sessions, self.module.RedactionReport()))

        self.assertEqual(records[0]["conversation_id"], self.module.hash_ref("conv", "child-thread"))

    def test_codex_labels_subagent_threads_and_injected_context(self):
        def rollout(source, user_blocks):
            return [
                {"type": "session_meta", "payload": {"id": "thread-" + str(source), "source": source}},
                {
                    "type": "response_item",
                    "timestamp": "2026-01-01T00:00:01Z",
                    "payload": {"type": "message", "id": "turn", "role": "user", "content": user_blocks},
                },
            ]

        def text(value):
            return {"type": "input_text", "text": value}

        top_level = rollout(
            "vscode",
            [
                text("# AGENTS.md instructions for the repo\nUse the plan tool."),
                text("<environment_context>\n  <cwd>/tmp</cwd>\n</environment_context>"),
                text("I prefer concise answers."),
            ],
        )
        guardian = rollout(
            {"subagent": "other"},
            [text("The following is the Codex agent history.\n\nRemember: You're an auditor.")],
        )
        with tempfile.TemporaryDirectory() as directory:
            sessions = Path(directory)
            for name, rows in (("rollout-top.jsonl", top_level), ("rollout-guardian.jsonl", guardian)):
                (sessions / name).write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
            records = list(self.module.normalize_source("codex", sessions, self.module.RedactionReport()))

        owner_text = [
            event["content"]
            for record in records
            for event in record["events"]
            if event["role"] == "user"
        ]
        self.assertEqual(owner_text, ["I prefer concise answers."])
        harness_events = sum(
            event["role"] == "harness" for record in records for event in record["events"]
        )
        self.assertEqual(harness_events, 2, "injected context and the subagent prompt are harness text")

    def test_pi_brain_user_text_is_not_trusted_as_the_owner(self):
        def session(identifier, source, text):
            return {
                "id": identifier,
                "source": source,
                "projectPath": "[path]",
                "messages": [
                    {"role": "user", "content": text, "timestamp": "2026-01-01T00:00:01Z"},
                    {"role": "assistant", "content": "ok", "timestamp": "2026-01-01T00:00:02Z"},
                ],
            }

        sessions = [
            # pi-brain exports Claude and Codex subagent threads as ordinary sessions,
            # so a brief an agent wrote arrives as a "user" message with no marker.
            session("anon-claude", "claude", "I'm building a cost-aware model selector."),
            session("anon-codex", "codex", "Remember: You're a technical quality auditor."),
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "sessions.jsonl"
            path.write_text("".join(json.dumps(item) + "\n" for item in sessions), encoding="utf-8")
            records = list(
                self.module.normalize_source("pi-brain", path, self.module.RedactionReport())
            )

        roles = {record["source"]: [event["role"] for event in record["events"]] for record in records}
        self.assertEqual(roles["pi-brain-claude"], ["unverified_user", "assistant"])
        self.assertEqual(roles["pi-brain-codex"], ["unverified_user", "assistant"])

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
