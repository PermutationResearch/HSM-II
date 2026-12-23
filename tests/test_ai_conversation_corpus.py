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
            "SECRET_KEY_BASE={}": "SECRET_KEY_BASE=[redacted]",
            "ENCRYPTION_KEY={}": "ENCRYPTION_KEY=[redacted]",
            "JWT_SIGNING_KEY={}": "JWT_SIGNING_KEY=[redacted]",
            "RAILS_MASTER_KEY={}": "RAILS_MASTER_KEY=[redacted]",
            "MY_PASSWORD_HASH={}": "MY_PASSWORD_HASH=[redacted]",
            '{{"password_digest": "{}"}}': '{"password_digest": "[redacted]"}',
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
            "primary_key=customer_identifier",
            "sort_key=created_at_desc",
            "cache_key=prefix-12345678",
            "public_key_path=/etc/ssl/certs/host.pem",
            "encryption_key_id=alias/backups-2026",
        ):
            with self.subTest(text=text):
                report = self.module.RedactionReport()
                self.assertEqual(
                    self.module.redact_text(text, report), text, "a non-secret setting was redacted"
                )
                self.assertEqual(report.total, 0)

    def test_redacts_vendor_token_shapes(self):
        # Every sample is assembled at runtime so no token-shaped literal is committed.
        body = "aB3dE6gH9jK2mN5pQ8sT1vW4xZ7cF0hL" * 3
        hexes = "0123456789abcdef" * 4
        samples = {
            "stripe_key": [
                "sk_" + "live_" + body[:28],
                "rk_" + "live_" + body[:28],
                "sk_" + "test_" + body[:28],
                "whsec" + "_" + body[:32],
            ],
            "huggingface_token": ["hf" + "_" + body[:34]],
            "replicate_token": ["r8" + "_" + body[:37]],
            "groq_key": ["gsk" + "_" + body[:52]],
            "xai_key": ["xai" + "-" + body[:60]],
            "perplexity_key": ["pplx" + "-" + body[:48]],
            "npm_token": ["npm" + "_" + body[:36]],
            "sendgrid_key": ["SG" + "." + body[:22] + "." + body[:43]],
            "supabase_token": ["sbp" + "_" + hexes[:40]],
            "google_oauth_token": ["ya29" + "." + body[:60]],
            "telegram_bot_token": ["1234567890" + ":AA" + body[:33]],
            "jwt": [self._unsigned_jwt({"role": "service_role", "ref": body[:20]})],
            # Older rules, listed so a wrong skip hint cannot silently disable one.
            "openai_key": ["sk" + "-" + body[:40]],
            "github_token": ["ghp" + "_" + body[:36], "github" + "_pat_" + body[:40]],
            "aws_access_key": ["AKIA" + "Q7ZK2M9XB4T6WN8P", "ASIA" + "Q7ZK2M9XB4T6WN8P"],
            "slack_token": ["xoxb" + "-" + "123456789012-" + body[:24]],
            "google_api_key": ["AIza" + body[:35]],
            "gitlab_token": ["glpat" + "-" + body[:24]],
        }
        for label, values in samples.items():
            for value in values:
                with self.subTest(label=label, prefix=value[:6]):
                    report = self.module.RedactionReport()
                    redacted = self.module.redact_text("output was {} here".format(value), report)
                    self.assertEqual(
                        redacted,
                        "output was [redacted:{}] here".format(label),
                        "vendor token survived redaction",
                    )
                    self.assertEqual(report.as_dict(), {label: 1})
                    self.assertEqual(self.module.scan_text(redacted), {})

    @staticmethod
    def _unsigned_jwt(claims):
        import base64

        def segment(value):
            raw = json.dumps(value, separators=(",", ":")).encode("utf-8")
            return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")

        return ".".join(
            (segment({"alg": "HS256", "typ": "JWT"}), segment(claims), "s1gNaTuRe" * 5)
        )

    def test_redacts_private_key_block_that_was_cut_before_its_end_marker(self):
        header = "-----BEGIN OPENSSH " + "PRIVATE KEY-----"
        footer = "-----END OPENSSH " + "PRIVATE KEY-----"
        body = ["b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAE" + str(index) * 12 for index in range(3)]
        cases = {
            "\n".join([header] + body + [footer]): "[redacted:private_key]",
            "\n".join([header] + body) + "\n[output truncated]": "[redacted:private_key]\n[output truncated]",
            "\\n".join([header] + body) + '\\n" }': '[redacted:private_key]\\n" }',
            header + " is the first line of a key file": (
                "[redacted:private_key] is the first line of a key file"
            ),
        }
        for text, expected in cases.items():
            with self.subTest(expected=expected):
                self.assertEqual(
                    self.module.redact_text(text, self.module.RedactionReport()),
                    expected,
                    "private key material survived redaction",
                )

    def test_redacts_private_key_assignments_and_escaped_json_credentials(self):
        hex_key = "0x" + "9f3c1e7a" * 8
        fake_secret = "abcdefgh" + "12345678"
        cases = {
            "PRIVATE_KEY={}".format(hex_key): "PRIVATE_KEY=[redacted]",
            'wallet_private_key: "{}"'.format(hex_key): 'wallet_private_key: "[redacted]"',
            '{{\\"client_secret\\": \\"{}\\"}}'.format(fake_secret): (
                '{\\"client_secret\\": \\"[redacted]\\"}'
            ),
            '\\"GITHUB_TOKEN\\":\\"{}\\",\\"n\\":1'.format(fake_secret): (
                '\\"GITHUB_TOKEN\\":\\"[redacted]\\",\\"n\\":1'
            ),
        }
        for text, expected in cases.items():
            with self.subTest(expected=expected):
                self.assertEqual(
                    self.module.redact_text(text, self.module.RedactionReport()),
                    expected,
                    "credential value survived redaction",
                )

    def test_redacts_values_stored_under_credential_named_keys(self):
        fake_secret = "abcdefgh" + "12345678"
        report = self.module.RedactionReport()
        value = self.module.redact_value(
            {
                "token": fake_secret,
                "OPENROUTER_API_KEY": fake_secret,
                "env": {"HF_TOKEN": fake_secret, "walletPrivateKey": fake_secret},
                "max_tokens": 4096,
                "token_count": 42,
                "tokens": [1, 2],
                "tokenizer": "cl100k_base",
            },
            report,
        )
        self.assertEqual(
            value,
            {
                "token": "[redacted]",
                "OPENROUTER_API_KEY": "[redacted]",
                "env": {"HF_TOKEN": "[redacted]", "walletPrivateKey": "[redacted]"},
                "max_tokens": 4096,
                "token_count": 42,
                "tokens": [1, 2],
                "tokenizer": "cl100k_base",
            },
            "a value under a credential-named key was kept, or a plain setting was redacted",
        )
        self.assertEqual(report.as_dict(), {"sensitive_key": 4})

    @staticmethod
    def _with_luhn_check_digit(prefix):
        for digit in "0123456789":
            candidate = prefix + digit
            total = 0
            for index, character in enumerate(reversed(candidate)):
                number = int(character)
                if index % 2 == 1:
                    number = number * 2 - 9 if number > 4 else number * 2
                total += number
            if total % 10 == 0:
                return candidate
        raise AssertionError("no check digit for {}".format(prefix))

    def test_redacts_personal_contact_details_and_identity_numbers(self):
        sin = self._with_luhn_check_digit("27346158")
        card = self._with_luhn_check_digit("453201511283036")
        cases = {
            "write to jane.tenant@gmail.com today": ("write to [redacted:email] today", "email"),
            "<m.tremblay+bail@videotron.ca>": ("<[redacted:email]>", "email"),
            "Message-ID: <{}@mail.gmail.com>".format("CAF7x" * 16): (
                "Message-ID: <[redacted:email]>",
                "email",
            ),
            "ssh ops@build.corp.internal": ("ssh [redacted:email]", "email"),
            "T.514-632-8841 / C.+438 221 9034": ("T.[redacted:phone] / C.+[redacted:phone]", "phone"),
            'line one\\n514-632-8841\\nline three': (
                'line one\\n[redacted:phone]\\nline three',
                "phone",
            ),
            'addr\\nH2X 1Y4': ('addr\\n[redacted:postal_code]', "postal_code"),
            "call 514-632-8841 now": ("call [redacted:phone] now", "phone"),
            "cell (438) 221-9034.": ("cell [redacted:phone].", "phone"),
            "tel: +1 450.661.2207": ("tel: [redacted:phone]", "phone"),
            "unit 4, H2X 1Y4, Montreal": ("unit 4, [redacted:postal_code], Montreal", "postal_code"),
            "code postal j4b-5e9": ("code postal [redacted:postal_code]", "postal_code"),
            "NAS {} {} {}".format(sin[:3], sin[3:6], sin[6:]): ("NAS [redacted:sin]", "sin"),
            "card {} {} {} {}".format(card[:4], card[4:8], card[8:12], card[12:]): (
                "card [redacted:card_number]",
                "card_number",
            ),
            "pan={}".format(card): ("pan=[redacted:card_number]", "card_number"),
        }
        for text, (expected, label) in cases.items():
            with self.subTest(label=label, expected=expected):
                report = self.module.RedactionReport()
                redacted = self.module.redact_text(text, report)
                self.assertEqual(redacted, expected, "personal info survived redaction")
                self.assertEqual(report.as_dict(), {label: redacted.count("[redacted:")})
                self.assertEqual(self.module.scan_text(redacted), {})

    def test_keeps_text_that_only_resembles_personal_info(self):
        sin = self._with_luhn_check_digit("27346158")
        wrong_sin = sin[:8] + str((int(sin[8]) + 1) % 10)
        card = self._with_luhn_check_digit("453201511283036")
        wrong_card = card[:15] + str((int(card[15]) + 1) % 10)
        for text in (
            "git clone git@github.com:example/repo.git",
            "Co-authored-by: Bot <noreply@anthropic.com>",
            "docs use user@example.com",
            "ssh admin@printer.local",
            'srcset="icon@2x.png 2x"',
            "npm install react@18.3.1 && pip install a@b",
            "background: #E0E0E0; color: #A1B2C3",
            "at 2026-09-11T10:22:33.123Z took 1757586153123 ms",
            "range 100-200-3000x and id 7-514-632-8841",
            "NAS {} {} {}".format(wrong_sin[:3], wrong_sin[3:6], wrong_sin[6:]),
            "card {} {} {} {}".format(wrong_card[:4], wrong_card[4:8], wrong_card[8:12], wrong_card[12:]),
            "sha 4e3b1c9a7f2d4b1a8c6e0f3a5d7b9c1e2f4a6b8c",
        ):
            with self.subTest(text=text):
                report = self.module.RedactionReport()
                self.assertEqual(
                    self.module.redact_text(text, report), text, "ordinary text was redacted"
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


if __name__ == "__main__":
    unittest.main()
