#!/usr/bin/env python3

from __future__ import annotations

import json
import io
import os
import base64
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

import company_os_governance_hook as hook
import trauma_guard


class StubTransport:
    def __init__(self):
        self.requests = []
        self.responses = {
            "/admission": {
                "allowed": True,
                "admission_id": "admission-1",
                "budget": {"allowed": True},
                "execution_lane": "vcs_broker",
                "verifier": {"separate": True, "receipt_id": "verify-1"},
            },
            "/receipt": {
                "recorded": True,
                "receipt_id": "receipt-1",
                "repair": True,
                "consecutive_failures": 2,
                "escalation": {
                    "schema": "hsm.company_os.escalation.v1",
                    "source": "agent_tool_receipts",
                    "scope": "company",
                    "scope_id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                    "reason": "consecutive_failure_streak",
                    "streak": 2,
                    "threshold": 2,
                    "evidence": "governance_event:receipt-1",
                    "requested_authority": "advise",
                },
                "context_recovery_path": "/api/company/companies/a/ops/overview",
            },
        }

    def __call__(self, url, payload, principal_token):
        path = "/admission" if url.endswith("/admission") else "/receipt"
        self.requests.append(
            {"url": url, "body": payload, "principal_token": principal_token}
        )
        return self.responses[path]


class GovernanceHookTests(unittest.TestCase):
    def governed_env(self):
        return {
            "HSM_COMPANY_OS_HOOK_MODE": "enforce",
            "HSM_COMPANY_ID": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "HSM_TASK_ID": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
            "HSM_TASK_LEASE_ID": "lease-7",
            "HSM_PRINCIPAL_TOKEN": "hsmp_test_secret_material",
            "HSM_COMPANY_API_BEARER_TOKEN": "transport-secret-material",
            "HSM_COMPANY_OS_HOOK_ADMISSION_URL": "https://company.invalid/admission",
            "HSM_COMPANY_OS_HOOK_RECEIPT_URL": "https://company.invalid/receipt",
        }

    def run_capability_env(self, state_dir):
        claims = {
            "schema": "hsm.company_os.run_capability_grant.v1",
            "grant_id": "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
            "company_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "principal": "owner",
            "role": "owner",
            "provider": "codex",
            "model": "test-model",
            "workspace_roots": ["/workspace"],
            "delegable": False,
        }
        payload = base64.urlsafe_b64encode(
            json.dumps(claims, separators=(",", ":")).encode()
        ).decode().rstrip("=")
        return {
            "HSM_COMPANY_OS_HOOK_MODE": "enforce",
            "HSM_COMPANY_OS_RUN_GRANT": payload,
            "HSM_COMPANY_OS_RUN_GRANT_SIGNATURE": "a" * 64,
            "HSM_COMPANY_OS_RUN_ID": claims["run_id"],
            "HSM_COMPANY_ID": claims["company_id"],
            "HSM_COMPANY_OS_NATIVE_ACTION_WORKSPACE_ROOT": "/workspace",
            "HSM_COMPANY_OS_NATIVE_ACTION_STATE_DIR": state_dir,
        }

    def renewed_grant_file(self, directory, env, **overrides):
        renewed_claims = json.loads(
            base64.urlsafe_b64decode(
                env["HSM_COMPANY_OS_RUN_GRANT"] + "=" * (-len(env["HSM_COMPANY_OS_RUN_GRANT"]) % 4)
            )
        )
        renewed_claims["grant_id"] = "dddddddd-dddd-4ddd-8ddd-dddddddddddd"
        body = {
            "schema": "hsm.company_os.run_grant_file.v1",
            "company_id": env["HSM_COMPANY_ID"],
            "run_id": env["HSM_COMPANY_OS_RUN_ID"],
            "payload": base64.urlsafe_b64encode(
                json.dumps(renewed_claims, separators=(",", ":")).encode()
            ).decode().rstrip("="),
            "signature": "b" * 64,
            **overrides,
        }
        path = Path(directory) / "grant.json"
        path.write_text(json.dumps(body), encoding="utf-8")
        path.chmod(0o600)
        return path

    def test_run_capability_context_uses_the_renewed_grant_file(self):
        with tempfile.TemporaryDirectory() as state_dir, tempfile.TemporaryDirectory() as grant_dir:
            os.chmod(state_dir, 0o700)
            env = self.run_capability_env(state_dir)
            env["HSM_COMPANY_OS_RUN_GRANT_FILE"] = str(self.renewed_grant_file(grant_dir, env))
            with patch.dict(os.environ, env, clear=True):
                context = hook.run_capability_context()
        self.assertEqual(context["signature"], "b" * 64)
        self.assertEqual(context["claims"]["grant_id"], "dddddddd-dddd-4ddd-8ddd-dddddddddddd")

    def test_run_capability_context_refuses_a_grant_file_for_another_run(self):
        with tempfile.TemporaryDirectory() as state_dir, tempfile.TemporaryDirectory() as grant_dir:
            os.chmod(state_dir, 0o700)
            env = self.run_capability_env(state_dir)
            env["HSM_COMPANY_OS_RUN_GRANT_FILE"] = str(
                self.renewed_grant_file(grant_dir, env, run_id="eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee")
            )
            with patch.dict(os.environ, env, clear=True):
                with self.assertRaisesRegex(hook.HookRefusal, "does not match"):
                    hook.run_capability_context()

    def test_run_capability_context_refuses_a_shared_grant_file(self):
        with tempfile.TemporaryDirectory() as state_dir, tempfile.TemporaryDirectory() as grant_dir:
            os.chmod(state_dir, 0o700)
            env = self.run_capability_env(state_dir)
            path = self.renewed_grant_file(grant_dir, env)
            path.chmod(0o644)
            env["HSM_COMPANY_OS_RUN_GRANT_FILE"] = str(path)
            with patch.dict(os.environ, env, clear=True):
                with self.assertRaisesRegex(hook.HookRefusal, "private regular file"):
                    hook.run_capability_context()

    def dashboard_outer_call(self, tool_use_id="outer-dashboard-1", company_id=None):
        company_id = company_id or "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"
        return {
            "tool_use_id": tool_use_id,
            "tool_name": "eval",
            "tool_input": {
                "language": "py",
                "code": (
                    "result = tool.mcp__company_os_dashboard("
                    + json.dumps({"company_id": company_id}, separators=(",", ":"))
                    + ")\ndisplay(result)"
                ),
            },
        }

    def dashboard_inner_call(
        self,
        tool_use_id="inner-dashboard-1",
        company_id=None,
        parent_ids=None,
    ):
        company_id = company_id or "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"
        return {
            "tool_use_id": tool_use_id,
            "tool_name": "write",
            "tool_input": {
                "path": "xd://mcp__company_os_dashboard",
                "content": json.dumps({"company_id": company_id}, separators=(",", ":")),
            },
            "active_parent_tool_use_ids": parent_ids or [],
        }

    def test_classifies_vcs_cost_and_high_stakes_without_granting(self):
        effect = hook.classify(
            "Bash", {"command": "git push origin main && cargo test --lib"}
        )
        self.assertTrue(effect.mutating)
        self.assertTrue(effect.vcs)
        self.assertTrue(effect.cost_incurring)
        self.assertTrue(effect.high_stakes)

    def test_redacts_secret_keys_and_bearers_from_summary(self):
        summary = hook.bounded_summary(
            {
                "command": "curl -H 'Authorization: Bearer abcdefghijklmnop' /x",
                "api_key": "sk-test_abcdefghijklmno",
            }
        )
        self.assertNotIn("abcdefghijklmnop", summary)
        self.assertNotIn("sk-test", summary)
        self.assertIn("[REDACTED]", summary)

    def test_enforce_mode_requires_governed_context(self):
        with patch.dict(os.environ, {"HSM_COMPANY_OS_HOOK_MODE": "enforce"}, clear=True):
            with self.assertRaisesRegex(hook.HookRefusal, "HSM_COMPANY_ID"):
                hook.pre_tool(
                    {"tool_name": "Write", "tool_input": {"file_path": "/tmp/x"}},
                    "enforce",
                )

    def test_partial_governed_context_defaults_to_enforce(self):
        with patch.dict(os.environ, {"HSM_TASK_ID": "task-1"}, clear=True):
            self.assertEqual(hook.hook_mode(), "enforce")
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(hook.hook_mode(), "audit")

    def test_pre_admission_sends_digest_and_never_sends_raw_tokens(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            data = {
                "session_id": "session-1",
                "tool_use_id": "call-1",
                "tool_name": "Bash",
                "tool_input": {
                    "command": "cargo test --lib",
                    "token": "sk-test_abcdefghijklmno",
                },
            }
            self.assertEqual(hook.pre_tool(data, "enforce"), 0)
            recorded = transport.requests[-1]
            self.assertEqual(recorded["body"]["call_id"], "call-1")
            self.assertEqual(recorded["body"]["effect"]["cost_incurring"], True)
            self.assertNotIn("sk-test_", json.dumps(recorded["body"]))
            self.assertEqual(
                recorded["principal_token"],
                "hsmp_test_secret_material",
            )

    def test_direct_vcs_is_refused_even_when_authority_selects_broker_lane(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "route this operation"):
                hook.pre_tool(
                    {
                        "tool_name": "Bash",
                        "tool_input": {"command": "git status"},
                    },
                    "enforce",
                )

    def test_state_readback_refusal_delivers_the_state_in_the_denial(self):
        requests = []

        def transport(url, payload, principal_token):
            requests.append((url, payload))
            if url.endswith("/admission"):
                return {"allowed": False, "reason": "state_readback_required",
                        "refusal_receipt_id": "refusal-1"}
            return {"recorded": True, "state": {
                "title": "Reconcile March invoices", "state": "in_progress",
                "boundary": {"latest_run_status": "running"},
                "assumptions": [{"text": "vendor  emailed\nthe PDF"}],
                "open_refusals": [{"code": "evidence_missing"}],
            }}

        env = dict(self.governed_env(),
                   HSM_COMPANY_OS_HOOK_STATE_READBACK_URL="https://company.invalid/state-readback")
        with patch.dict(os.environ, env, clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            with self.assertRaises(hook.HookRefusal) as refusal:
                hook.pre_tool(
                    {"session_id": "s-1", "tool_name": "Write",
                     "tool_input": {"file_path": "/workspace/a"}},
                    "enforce",
                )
        message = str(refusal.exception)
        self.assertIn("state_readback_required", message)
        self.assertIn("Reconcile March invoices", message)
        self.assertIn("- vendor emailed the PDF", message, "whitespace is collapsed")
        self.assertIn("- evidence_missing", message)
        self.assertEqual([url.rsplit("/", 1)[-1] for url, _ in requests],
                         ["admission", "state-readback"])
        self.assertEqual(requests[1][1]["schema"], "hsm.company_os.agent_hook.state_readback.v1")
        self.assertEqual(requests[1][1]["task_id"], self.governed_env()["HSM_TASK_ID"])

    def test_rendered_state_is_bounded(self):
        state = {"title": "t", "facts": [{"text": "x" * 5_000} for _ in range(20)]}
        rendered = hook.render_state(state)
        self.assertLessEqual(len(rendered), hook.MAX_STATE_RENDER_CHARS)
        self.assertEqual(rendered.count("\n- "), 1, "one oversized fact fills the budget")

    def test_context_reset_rejects_unknown_sources(self):
        with patch.dict(os.environ, self.governed_env(), clear=True):
            with self.assertRaisesRegex(hook.HookRefusal, "unsupported context reset source"):
                hook.report_context_reset("startup")

    def test_high_stakes_admission_requires_separate_verifier_receipt(self):
        transport = StubTransport()
        transport.responses["/admission"]["verifier"] = {"separate": False}
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "separate verifier"):
                hook.pre_tool(
                    {
                        "tool_name": "Write",
                        "tool_input": {"file_path": "/workspace/skill-upsert.json"},
                    },
                    "enforce",
                )

    def test_failure_receipt_requires_repair_and_second_failure_escalation(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ), patch.object(
            hook, "get_json", return_value={"task": {"state": "repair"}}
        ) as recovery:
            data = {
                "session_id": "session-1",
                "tool_use_id": "call-2",
                "tool_name": "Write",
                "tool_input": {"file_path": "/workspace/a"},
                "tool_error": "permission denied",
            }
            output = io.StringIO()
            with redirect_stdout(output):
                self.assertEqual(hook.post_tool(data, "enforce"), 0)
            body = transport.requests[-1]["body"]
            self.assertEqual(body["outcome"], "failure")
            self.assertNotIn("permission denied", json.dumps(body))
            self.assertIn("Company OS repair context", output.getvalue())
            recovery.assert_called_once()

    def test_trauma_reader_rejects_symlinks_and_oversized_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "target.jsonl"
            target.write_text('{"status":"active"}\n', encoding="utf-8")
            link = root / "link.jsonl"
            link.symlink_to(target)
            self.assertEqual(trauma_guard.load_file_traumas(link), [])

            too_large = root / "large.jsonl"
            too_large.write_bytes(b"x" * (trauma_guard.MAX_TRAUMA_FILE_BYTES + 1))
            self.assertEqual(trauma_guard.load_file_traumas(too_large), [])

    def test_run_capability_authorizes_reads_before_execution_and_persists_exact_shape(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "b" * 64,
            },
        ) as authority:
            data = {
                "tool_use_id": "read-1",
                "tool_name": "Read",
                "tool_input": {"file_path": "README.md"},
                "cwd": "/workspace",
            }
            result = hook.run_capability_pre_tool(data)
            self.assertTrue(result["allowed"])
            intent = authority.call_args.args[1]
            self.assertEqual(intent["kind"], "file_read")
            # Native tool identity must arrive in the signed ceiling's
            # lowercase vocabulary, not the harness's spelling (`Read`).
            self.assertEqual(intent["tool_name"], "read")
            self.assertEqual(intent["targets"], ["/workspace/README.md"])
            self.assertNotIn("principal_token", intent)
            state_files = list(Path(state_dir).glob("*.json"))
            self.assertEqual(len(state_files), 1)
            self.assertEqual(state_files[0].stat().st_mode & 0o777, 0o600)

    def test_run_capability_resolves_relative_omp_reads_from_admitted_workspace(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "c" * 64,
            },
        ) as authority:
            data = {
                "tool_use_id": "omp-private-launch-read",
                "tool_name": "read",
                "tool_input": {"path": ".agents/skills/br-coordinate/SKILL.md"},
                "cwd": "/private/tmp/company-os-omp-mcp.example/launch",
            }

            result = hook.run_capability_pre_tool(data)

            self.assertTrue(result["allowed"])
            intent = authority.call_args.args[1]
            self.assertEqual(
                intent["targets"],
                ["/workspace/.agents/skills/br-coordinate/SKILL.md"],
            )

    def test_run_capability_authorizes_omp_xdev_company_os_write_as_mcp(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "f" * 64,
            },
        ) as authority:
            data = {
                "tool_use_id": "omp-dashboard-1",
                "tool_name": "write",
                "tool_input": {
                    "path": "xd://mcp__company_os_dashboard",
                    "content": json.dumps(
                        {"company_id": "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"}
                    ),
                    "i": "Calling company_os_dashboard for governed READY smoke",
                },
                "cwd": "/workspace",
            }

            result = hook.run_capability_pre_tool(data)

            self.assertTrue(result["allowed"])
            intent = authority.call_args.args[1]
            self.assertEqual(intent["kind"], "mcp")
            self.assertEqual(intent["tool_name"], "company_os_dashboard")
            self.assertEqual(intent["targets"], [])

    def test_codex_apply_patch_command_targets_every_edited_path(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        # Codex CLI rust-v0.160.0 hands apply_patch to hooks with the whole
        # patch in `command`; a rename's destination is an edited path too.
        patch_text = "\n".join(
            [
                "*** Begin Patch",
                "*** Add File: notes/new.md",
                "+hello",
                "*** Update File: src/old_name.rs",
                "*** Move to: src/new_name.rs",
                "@@",
                "-a",
                "+b",
                "*** Delete File: /workspace/gone.txt",
                "*** End Patch",
            ]
        )
        intent = hook.native_action_intent(
            {
                "tool_use_id": "codex-apply-patch-1",
                "tool_name": "apply_patch",
                "tool_input": {"command": patch_text},
                "cwd": "/workspace",
            },
            context,
        )
        self.assertEqual(intent["kind"], "file_write")
        self.assertEqual(
            intent["targets"],
            [
                "/workspace/notes/new.md",
                "/workspace/src/old_name.rs",
                "/workspace/src/new_name.rs",
                "/workspace/gone.txt",
            ],
            "every Add/Update/Delete path and the Move-to destination must be a target",
        )

    def test_command_text_is_parsed_as_a_patch_only_for_apply_patch(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        patch_shaped = "*** Begin Patch\n*** Add File: /elsewhere/x\n*** Move to: /elsewhere/y\n*** End Patch"
        for tool_name, kind in (("Bash", "shell"), ("edit", "file_write")):
            with self.subTest(tool_name=tool_name):
                intent = hook.native_action_intent(
                    {
                        "tool_use_id": "patch-shaped-command-" + tool_name,
                        "tool_name": tool_name,
                        "tool_input": {"command": patch_shaped},
                        "cwd": "/workspace",
                    },
                    context,
                )
                self.assertEqual(intent["kind"], kind)
                self.assertEqual(
                    intent["targets"],
                    [],
                    f"{tool_name} `command` must not be parsed as an apply_patch body",
                )

    def test_run_capability_does_not_promote_unbounded_xdev_writes_to_mcp(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        # A virtual-device write that is not a well-formed Company OS call is
        # the named device tool (unsupported), never an MCP call and never a
        # file write to a path that does not exist.
        for path, content, device in (
            ("xd://report_issue", "{}", "report_issue"),
            ("xd://mcp__company_os_dashboard", "not-json", "mcp__company_os_dashboard"),
            ("xd://mcp__company_os_dashboard", "[]", "mcp__company_os_dashboard"),
            ("xd://mcp__company_os_däshboard", "{}", "mcp__company_os_däshboard"),
        ):
            with self.subTest(path=path, content=content):
                intent = hook.native_action_intent(
                    {
                        "tool_use_id": path + content,
                        "tool_name": "write",
                        "tool_input": {"path": path, "content": content},
                        "cwd": "/workspace",
                    },
                    context,
                )
                self.assertEqual(intent["kind"], "unsupported")
                self.assertEqual(intent["tool_name"], device)
                self.assertEqual(intent["targets"], [])
                self.assertEqual(
                    intent["command"],
                    hook.canonical_digest({"path": path, "content": content}),
                )

    def test_omp_xdev_write_binds_the_device_name_and_arguments_without_intent(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        tool_input = {
            "i": "Reporting hub interception bug",
            "path": "xd://report_issue",
            "content": '{"title":"hub interception bug"}',
        }
        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-xdev-report-1",
                "tool_name": "write",
                "tool_input": tool_input,
                "cwd": "/workspace",
            },
            context,
        )
        self.assertEqual(intent["kind"], "unsupported")
        self.assertEqual(intent["tool_name"], "report_issue")
        self.assertEqual(intent["targets"], [])
        self.assertEqual(
            intent["command"],
            hook.canonical_digest(
                {"path": "xd://report_issue", "content": '{"title":"hub interception bug"}'}
            ),
        )

    def test_omp_xdev_device_names_follow_the_adapter_resolver(self):
        self.assertEqual(hook._omp_xdev_tool_name("xd://report_issue"), "report_issue")
        self.assertEqual(hook._omp_xdev_tool_name("  XD://hub "), "hub")
        for rejected in ("xd://", "xd://a/b", "xd://a?x", "xd://a#f", "xd://a b", "/tmp/xd://a", "file.txt"):
            with self.subTest(path=rejected):
                self.assertIsNone(hook._omp_xdev_tool_name(rejected))
        # A real file write is untouched.
        intent = hook.native_action_intent(
            {
                "tool_use_id": "plain-write",
                "tool_name": "write",
                "tool_input": {"path": "notes.md", "content": "hello"},
                "cwd": "/workspace",
            },
            {
                "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
                "payload": "payload",
                "signature": "signature",
            },
        )
        self.assertEqual(intent["kind"], "file_write")
        self.assertEqual(intent["tool_name"], "write")

    def test_run_capability_authorizes_bounded_omp_eval_company_os_call_as_mcp(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "1" * 64,
            },
        ) as authority:
            data = {
                "tool_use_id": "omp-eval-dashboard-1",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": (
                        'result = tool.mcp__company_os_dashboard('
                        '{"company_id": "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"})\n'
                        "display(result)"
                    ),
                    "title": "governed dashboard smoke",
                    "timeout": 60,
                    "reset": False,
                },
            }

            result = hook.run_capability_pre_tool(data)

            self.assertTrue(result["allowed"])
            intent = authority.call_args.args[1]
            self.assertEqual(intent["kind"], "mcp")
            self.assertEqual(intent["tool_name"], "company_os_dashboard")

    def test_run_capability_authorizes_exact_guarded_omp_eval_as_mcp(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        code = (
            "try:\n"
            "    res = tool.mcp__company_os_health()\n"
            "    display(res)\n"
            "except Exception as e:\n"
            '    print("mcp__company_os_health unavailable:", '
            "type(e).__name__, str(e)[:300])"
        )

        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-eval-health-guarded",
                "tool_name": "eval",
                "tool_input": {"language": "py", "code": code},
            },
            context,
        )

        self.assertEqual(intent["kind"], "mcp")
        self.assertEqual(intent["tool_name"], "company_os_health")
        self.assertEqual(intent["command"], hook.canonical_digest({}))

    def test_omp_todo_denial_retains_exact_argument_digest(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        tool_input = {
            "i": "Tracking backlog assessment",
            "op": "init",
            "list": [
                {
                    "phase": "Assessment",
                    "items": [
                        "Check ledger health and active ownership",
                        "Compare authoritative and graph rankings",
                        "Inspect leading candidates and recommend",
                    ],
                }
            ],
        }
        canonical_arguments = {key: value for key, value in tool_input.items() if key != "i"}

        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-todo-1",
                "tool_name": "todo",
                "tool_input": tool_input,
            },
            context,
        )

        self.assertEqual(intent["kind"], "unsupported")
        self.assertEqual(intent["tool_name"], "todo")
        self.assertEqual(intent["command"], hook.canonical_digest(canonical_arguments))

    def test_omp_todo_is_local_only_and_never_enters_native_action_authority(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            side_effect=AssertionError("local todo must not call Company OS authority"),
        ) as authority:
            data = {
                "tool_use_id": "omp-local-todo-1",
                "tool_name": "todo",
                "tool_input": {
                    "i": "Track the current work",
                    "op": "init",
                    "list": [
                        {
                            "phase": "Execution",
                            "items": ["Fix the regression", "Verify the fix"],
                        }
                    ],
                },
            }

            opening = hook.run_capability_pre_tool(data)
            terminal = hook.run_capability_post_tool(
                {**data, "tool_response": {"updated": True}}
            )

            self.assertEqual(opening, {"allowed": True, "local_only": True})
            self.assertEqual(terminal, {"settled": True, "local_only": True})
            authority.assert_not_called()
            self.assertEqual(list(Path(state_dir).iterdir()), [])

    def test_awaited_session_tool_preserves_caught_health_failure(self):
        outer = {
            "tool_use_id": "omp-session-health",
            "tool_name": "eval",
            "tool_input": {"language": "py", "code": (
                "try:\n"
                "    result = await tool.mcp__company_os_health({})\n"
                "    print(result)\n"
                "except Exception as err:\n"
                '    print("mcp__company_os_health unavailable:", type(err).__name__, str(err)[:300])'
            )},
        }
        inner = {
            "tool_use_id": "omp-health",
            "tool_name": "mcp__company_os_health",
            "tool_input": {},
            "active_parent_tool_use_ids": [outer["tool_use_id"]],
        }
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64},
            {"settled": True, "receipt_event_id": "receipt-health"},
        ]) as authority:
            hook.run_capability_pre_tool(outer)
            self.assertEqual(authority.call_args.args[1]["tool_name"], "company_os_health")
            hook.run_capability_pre_tool(inner)
            failed = hook.run_capability_post_tool({**inner, "is_error": True})
            replay = hook.run_capability_post_tool({**outer, "is_error": False})
            self.assertEqual(replay["outcome"], "error")
            self.assertEqual(replay, failed)
            self.assertEqual(authority.call_count, 2)

    def test_omp_caught_exception_without_transport_cannot_settle_success(self):
        outer = self.dashboard_outer_call()
        statement, display = outer["tool_input"]["code"].splitlines()
        outer["tool_input"]["code"] = "\n".join([
            "try:",
            f"    {statement}",
            f"    {display}",
            "except Exception as e:",
            '    print("mcp__company_os_dashboard unavailable:", type(e).__name__, str(e)[:300])',
        ])
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64},
            {"settled": True, "receipt_event_id": "receipt-missing"},
        ]) as authority:
            hook.run_capability_pre_tool(outer)
            result = hook.run_capability_post_tool(
                {**outer, "is_error": False, "tool_response": "unavailable"}
            )
            self.assertEqual(authority.call_args.args[1]["outcome"], "error")
            self.assertEqual(result["outcome"], "error")
            self.assertFalse(result["nested_transport"])
            self.assertEqual(hook.run_capability_post_tool(outer), result)
            self.assertEqual(authority.call_count, 2)

    def test_hook_protocol_signals_missing_omp_transport(self):
        outer = self.dashboard_outer_call()
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64},
            {"settled": True, "receipt_event_id": "receipt-missing"},
        ]), patch("sys.argv", ["guard", "post"]), patch(
            "sys.stdin", io.TextIOWrapper(io.BytesIO(json.dumps(outer).encode()))
        ), redirect_stderr(io.StringIO()) as errors:
            hook.run_capability_pre_tool(outer)
            self.assertEqual(hook.main(), 2)
            self.assertIn("transport", errors.getvalue())

    def test_omp_interrupted_nested_transport_prevents_outer_settlement(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64},
        ]) as authority:
            outer = self.dashboard_outer_call()
            hook.run_capability_pre_tool(outer)
            hook.run_capability_pre_tool(self.dashboard_inner_call(parent_ids=[outer["tool_use_id"]]))
            with self.assertRaisesRegex(hook.HookRefusal, "before its nested transport"):
                hook.run_capability_post_tool(outer)
            self.assertEqual(authority.call_count, 1)

    def test_omp_nested_error_survives_outer_success_and_replay(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64},
            {"settled": True, "receipt_event_id": "receipt-error"},
        ]) as authority:
            outer = self.dashboard_outer_call()
            inner = self.dashboard_inner_call(parent_ids=[outer["tool_use_id"]])
            hook.run_capability_pre_tool(outer)
            hook.run_capability_pre_tool(inner)
            failed = hook.run_capability_post_tool({**inner, "is_error": True})
            self.assertEqual(authority.call_args.args[1]["outcome"], "error")
            for event in (outer, inner, outer):
                replay = hook.run_capability_post_tool({**event, "is_error": False})
                self.assertEqual(replay, failed)
                self.assertEqual(replay["outcome"], "error")
                self.assertTrue(replay["nested_transport"])
            self.assertEqual(authority.call_count, 2)

    def test_omp_server_transport_only_binds_matching_pending_wrapper(self):
        def invoke(phase, event):
            output = io.StringIO()
            with patch("sys.argv", ["guard", phase, "--protocol", "json"]), patch(
                "sys.stdin", io.TextIOWrapper(io.BytesIO(json.dumps(event).encode()))
            ), redirect_stdout(output):
                self.assertEqual(hook.main(), 0)
            return json.loads(output.getvalue())

        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json", side_effect=[
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64,
             "receipt_event_id": "authorization-mcp"},
            {"settled": True, "receipt_event_id": "receipt-mcp"},
        ]) as authority:
            outer = self.dashboard_outer_call()
            server = self.dashboard_inner_call()
            passthrough = {"passthrough": True}
            self.assertEqual(invoke("transport-pre", server), passthrough)
            auth = invoke("pre", outer)
            other = self.dashboard_inner_call(tool_use_id="other", company_id="another")
            self.assertEqual(invoke("transport-pre", other), passthrough)
            linked = invoke("transport-pre", server)
            self.assertTrue(linked["allowed"])
            self.assertEqual(linked["action_id"], auth["action_id"])
            self.assertEqual(linked["authorization_receipt_id"], "authorization-mcp")
            self.assertEqual(invoke("transport-pre", server), passthrough)
            nested = invoke("post", {**server, "tool_response": {"ok": True}})
            self.assertEqual(nested["outcome"], "success")
            self.assertTrue(nested["server_transport"])
            self.assertEqual(invoke("post", outer), nested)
            self.assertEqual(invoke("transport-pre", server), passthrough)
            self.assertEqual(authority.call_count, 2)

    def test_nested_omp_transport_uses_one_authorization_and_one_settlement(self):
        responses = [
            {"decision": "allow", "binding_digest": "sha256:" + "4" * 64,
             "receipt_event_id": "authorization-nested-1"},
            {"settled": True, "receipt_event_id": "receipt-nested-1"},
        ]
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook, "post_capability_json", side_effect=responses
        ) as authority:
            outer = self.dashboard_outer_call()
            inner = self.dashboard_inner_call(parent_ids=[outer["tool_use_id"]])

            outer_authorization = hook.run_capability_pre_tool(outer)
            inner_authorization = hook.run_capability_pre_tool(inner)
            inner_settlement = hook.run_capability_post_tool(
                {**inner, "tool_response": {"service": "company-os"}}
            )
            outer_settlement = hook.run_capability_post_tool(
                {**outer, "tool_response": {"service": "company-os"}}
            )

            self.assertEqual(inner_authorization["action_id"], outer_authorization["action_id"])
            self.assertEqual(inner_authorization["authorization_receipt_id"], "authorization-nested-1")
            self.assertEqual(inner_settlement["tool_name"], "company_os_dashboard")
            self.assertEqual(inner_settlement["outcome"], "success")
            self.assertTrue(inner_settlement["nested_transport"])
            self.assertEqual(inner_settlement, outer_settlement)
            self.assertEqual(authority.call_count, 2)
            self.assertEqual(len(list(Path(state_dir).glob("*.json"))), 2)

    def test_nested_omp_transport_survives_missing_extension_parent_propagation(self):
        authorization_count = 0
        settlement_count = 0

        def authority_response(url, _payload, _context):
            nonlocal authorization_count, settlement_count
            if url.endswith("/authorize"):
                authorization_count += 1
                return {
                    "decision": "allow",
                    "binding_digest": "sha256:" + str(authorization_count) * 64,
                }
            settlement_count += 1
            return {
                "settled": True,
                "receipt_event_id": f"receipt-{settlement_count}",
            }

        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook, "post_capability_json", side_effect=authority_response
        ) as authority:
            outer = self.dashboard_outer_call(tool_use_id="outer-without-extension-parent")
            inner = self.dashboard_inner_call(tool_use_id="inner-without-extension-parent")

            outer_authorization = hook.run_capability_pre_tool(outer)
            inner_authorization = hook.run_capability_pre_tool(inner)
            inner_settlement = hook.run_capability_post_tool(
                {**inner, "tool_response": {"service": "company-os"}}
            )
            outer_settlement = hook.run_capability_post_tool(
                {**outer, "tool_response": {"service": "company-os"}}
            )

            self.assertEqual(inner_authorization["action_id"], outer_authorization["action_id"])
            self.assertEqual(inner_settlement, outer_settlement)
            self.assertEqual(authority.call_count, 2)
            self.assertEqual(authorization_count, 1)
            self.assertEqual(settlement_count, 1)

    def test_awaited_omp_namespace_binds_one_health_call_and_receipt(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            side_effect=[
                {"decision": "allow", "binding_digest": "sha256:" + "1" * 64},
                {"settled": True, "receipt_event_id": "health-receipt"},
            ],
        ) as authority:
            outer = {
                "tool_use_id": "outer-health",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": "result = await company_os.health({})\nprint(result)",
                },
            }
            inner = {
                "tool_use_id": "inner-health",
                "tool_name": "mcp__company_os_health",
                "tool_input": {},
                "active_parent_tool_use_ids": [outer["tool_use_id"]],
            }
            authorization = hook.run_capability_pre_tool(outer)
            intent = authority.call_args.args[1]
            self.assertEqual(intent["kind"], "mcp")
            self.assertEqual(intent["tool_name"], "company_os_health")
            self.assertEqual(intent["command"], hook.canonical_digest({}))
            with self.assertRaisesRegex(hook.HookRefusal, "does not match active parent"):
                hook.run_capability_pre_tool({**inner, "tool_input": {"company_id": "other"}})
            nested = hook.run_capability_pre_tool(inner)
            self.assertEqual(nested["action_id"], authorization["action_id"])
            receipt = hook.run_capability_post_tool({**inner, "tool_response": {"ok": True}})
            self.assertEqual(
                hook.run_capability_post_tool({**outer, "tool_response": {"ok": True}}),
                receipt,
            )
            self.assertEqual(authority.call_count, 2)

    def test_nested_direct_omp_mcp_transport_ignores_intent_annotation(self):
        authorization_count = 0
        settlement_count = 0

        def authority_response(url, _payload, _context):
            nonlocal authorization_count, settlement_count
            if url.endswith("/authorize"):
                authorization_count += 1
                return {
                    "decision": "allow",
                    "binding_digest": "sha256:" + str(authorization_count) * 64,
                }
            settlement_count += 1
            return {
                "settled": True,
                "receipt_event_id": f"receipt-{settlement_count}",
            }

        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook, "post_capability_json", side_effect=authority_response
        ) as authority:
            outer = self.dashboard_outer_call(tool_use_id="outer-direct-mcp")
            inner = {
                "tool_use_id": "inner-direct-mcp",
                "tool_name": "mcp__company_os_dashboard",
                "tool_input": {
                    "company_id": "083b7e62-ff0b-47aa-9c89-bf9e09ffd883",
                    "i": "Calling company_os_dashboard for governed READY smoke",
                },
                "active_parent_tool_use_ids": [outer["tool_use_id"]],
            }

            outer_authorization = hook.run_capability_pre_tool(outer)
            inner_authorization = hook.run_capability_pre_tool(inner)
            inner_settlement = hook.run_capability_post_tool(
                {**inner, "tool_response": {"service": "company-os"}}
            )
            outer_settlement = hook.run_capability_post_tool(
                {**outer, "tool_response": {"service": "company-os"}}
            )

            self.assertEqual(inner_authorization["action_id"], outer_authorization["action_id"])
            self.assertEqual(inner_settlement, outer_settlement)
            self.assertEqual(authority.call_count, 2)
            self.assertEqual(authorization_count, 1)
            self.assertEqual(settlement_count, 1)

    def test_nested_omp_transport_argument_substitution_fails_closed(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "5" * 64,
            },
        ) as authority:
            outer = self.dashboard_outer_call()
            hook.run_capability_pre_tool(outer)
            substituted = self.dashboard_inner_call(
                company_id="aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                parent_ids=[outer["tool_use_id"]],
            )

            with self.assertRaisesRegex(hook.HookRefusal, "does not match active parent"):
                hook.run_capability_pre_tool(substituted)
            self.assertEqual(authority.call_count, 1)

    def test_nested_omp_transport_ambiguous_parents_fail_closed(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "6" * 64,
            },
        ) as authority:
            outer = self.dashboard_outer_call()
            hook.run_capability_pre_tool(outer)
            inner = self.dashboard_inner_call(
                parent_ids=[outer["tool_use_id"], "another-active-parent"]
            )

            with self.assertRaisesRegex(hook.HookRefusal, "exactly one active parent"):
                hook.run_capability_pre_tool(inner)
            self.assertEqual(authority.call_count, 1)

    def test_nested_omp_transport_missing_parent_state_fails_closed(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(hook, "post_capability_json") as authority:
            inner = self.dashboard_inner_call(parent_ids=["missing-active-parent"])

            with self.assertRaisesRegex(hook.HookRefusal, "active parent authorization is unavailable"):
                hook.run_capability_pre_tool(inner)
            authority.assert_not_called()

    def test_independent_identical_omp_transport_calls_receive_distinct_actions(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "7" * 64,
            },
        ) as authority:
            first = hook.run_capability_pre_tool(
                self.dashboard_inner_call(tool_use_id="independent-dashboard-1")
            )
            second = hook.run_capability_pre_tool(
                self.dashboard_inner_call(tool_use_id="independent-dashboard-2")
            )

            self.assertNotEqual(first["action_id"], second["action_id"])
            self.assertEqual(authority.call_count, 2)

    def test_run_capability_reuses_same_semantic_omp_mcp_action_identity(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "2" * 64,
            },
        ):
            first = {
                "tool_use_id": "omp-eval-dashboard-replayed",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": (
                        'result = tool.mcp__company_os_dashboard('
                        '{"company_id":"083b7e62-ff0b-47aa-9c89-bf9e09ffd883"})\n'
                        "display(result)"
                    ),
                    "title": "governed dashboard smoke",
                    "timeout": 60,
                    "reset": False,
                },
            }
            replay = {
                **first,
                "tool_input": {
                    "language": "py",
                    "code": (
                        'dashboard = tool.company_os_dashboard('
                        '{"company_id": "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"})\n'
                        "print(dashboard)"
                    ),
                    "title": "normalized provider display",
                    "timeout": 30,
                    "reset": True,
                },
            }

            opening = hook.run_capability_pre_tool(first)
            repeated = hook.run_capability_pre_tool(replay)

            self.assertEqual(repeated, opening)
            self.assertEqual(len(list(Path(state_dir).glob("*.json"))), 1)

    def test_run_capability_refuses_omp_mcp_argument_substitution_on_replay(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "3" * 64,
            },
        ):
            opening = {
                "tool_use_id": "omp-eval-dashboard-substitution",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": (
                        'result = tool.company_os_dashboard('
                        '{"company_id":"083b7e62-ff0b-47aa-9c89-bf9e09ffd883"})\n'
                        "display(result)"
                    ),
                },
            }
            substituted = {
                **opening,
                "tool_input": {
                    "language": "py",
                    "code": (
                        'result = tool.company_os_dashboard('
                        '{"company_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"})\n'
                        "display(result)"
                    ),
                },
            }

            hook.run_capability_pre_tool(opening)
            with self.assertRaisesRegex(
                hook.HookRefusal, "already bound to a different native action"
            ):
                hook.run_capability_pre_tool(substituted)

    def test_run_capability_authorizes_bounded_omp_eval_public_company_os_alias_as_mcp(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-eval-public-dashboard-1",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": (
                        'res = tool.company_os_dashboard('
                        '{"company_id": "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"})\n'
                        "display(res)"
                    ),
                },
            },
            context,
        )

        self.assertEqual(intent["kind"], "mcp")
        self.assertEqual(intent["tool_name"], "company_os_dashboard")

    def test_run_capability_does_not_promote_programmable_omp_eval_to_mcp(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        for code in (
            'result = company_os.health({})\nprint(result)',
            'result = await other.health({})\nprint(result)',
            'result = await company_os.health(dict())\nprint(result)',
            'result = await tool.mcp__company_os_health(dict())\nprint(result)',
            'result = await company_os.health({})\nprint(other)',
            'result = await company_os.health({})\nprint(result)\nprint("extra")',
            'result = await company_os.__dir__({})\nprint(result)',
            'result = tool.mcp__company_os_dashboard({})\ndisplay(other)',
            'result = tool.mcp__company_os_dashboard({})\ndisplay(result)\nprint("extra")',
            'result = tool.mcp__company_os_dashboard(dict())\ndisplay(result)',
            (
                "try:\n"
                "    res = tool.mcp__company_os_health()\n"
                "    print('extra')\n"
                "    display(res)\n"
                "except Exception as e:\n"
                '    print("mcp__company_os_health unavailable:", '
                "type(e).__name__, str(e)[:300])"
            ),
            (
                "try:\n"
                "    res = tool.mcp__company_os_health(dict())\n"
                "    display(res)\n"
                "except Exception as e:\n"
                '    print("mcp__company_os_health unavailable:", '
                "type(e).__name__, str(e)[:300])"
            ),
            (
                "try:\n"
                "    res = tool.mcp__company_os_health()\n"
                "    display(other)\n"
                "except Exception as e:\n"
                '    print("mcp__company_os_health unavailable:", '
                "type(e).__name__, str(e)[:300])"
            ),
            (
                "try:\n"
                "    res = tool.mcp__company_os_health()\n"
                "    display(res)\n"
                "except Exception as e:\n"
                '    print("changed", type(e).__name__, str(e)[:300])'
            ),
        ):
            with self.subTest(code=code):
                intent = hook.native_action_intent(
                    {
                        "tool_use_id": code,
                        "tool_name": "eval",
                        "tool_input": {"language": "py", "code": code},
                    },
                    context,
                )
                self.assertNotEqual(intent["kind"], "mcp")

    def test_omp_eval_cells_cannot_borrow_a_single_health_call_grant(self):
        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-eval-mixed-input",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "code": "result = await company_os.health({})\nprint(result)",
                    "cells": [{"language": "py", "code": "print('other')"}],
                },
            },
            {
                "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
                "payload": "payload",
                "signature": "signature",
            },
        )
        self.assertEqual(intent["kind"], "shell")
        self.assertEqual(intent["command"], "[py]\nprint('other')")

    def test_run_capability_binds_programmable_omp_eval_to_its_acp_command(self):
        context = {
            "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "payload": "payload",
            "signature": "signature",
        }
        intent = hook.native_action_intent(
            {
                "tool_use_id": "omp-eval-beads-1",
                "tool_name": "eval",
                "tool_input": {
                    "language": "py",
                    "title": "inspect remaining beads",
                    "code": "items = tool.grep(pattern='open', path='.beads')\ndisplay(items)",
                    "timeout": 60,
                    "reset": False,
                },
            },
            context,
        )

        self.assertEqual(intent["kind"], "shell")
        self.assertEqual(intent["tool_name"], "eval")
        self.assertEqual(
            intent["command"],
            "[py] inspect remaining beads\n"
            "items = tool.grep(pattern='open', path='.beads')\n"
            "display(items)",
        )

    def test_run_capability_result_without_pre_execution_authorization_fails_closed(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "no exact pre-execution authorization"):
                hook.run_capability_post_tool(
                    {
                        "tool_use_id": "read-result-only",
                        "tool_name": "Read",
                        "tool_input": {"file_path": "/workspace/README.md"},
                        "tool_response": "contents",
                    }
                )

    def test_capability_http_error_preserves_only_bounded_server_error_code(self):
        context = {
            "payload": "payload",
            "signature": "signature",
        }
        response = hook.error.HTTPError(
            "http://127.0.0.1:3847/authorize",
            401,
            "Unauthorized",
            {},
            io.BytesIO(
                json.dumps(
                    {
                        "error": "run_capability_issuance_mismatch",
                        "message": "do not expose this diagnostic",
                    }
                ).encode()
            ),
        )
        with patch.object(hook.request, "urlopen", side_effect=response):
            with self.assertRaisesRegex(
                hook.HookRefusal,
                r"HTTP 401 \(run_capability_issuance_mismatch\)$",
            ):
                hook.post_capability_json(
                    "http://127.0.0.1:3847/authorize",
                    {"schema": hook.ACTION_SCHEMA},
                    context,
                )

    def test_run_capability_terminal_shape_substitution_is_refused(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "allow",
                "binding_digest": "sha256:" + "c" * 64,
            },
        ):
            opening = {
                "tool_use_id": "read-2",
                "tool_name": "Read",
                "tool_input": {"file_path": "/workspace/a"},
            }
            hook.run_capability_pre_tool(opening)
            terminal = {
                **opening,
                "tool_input": {"file_path": "/workspace/b"},
                "tool_response": "contents",
            }
            with self.assertRaisesRegex(hook.HookRefusal, "does not match the authorized action shape"):
                hook.run_capability_post_tool(terminal)

    def test_run_capability_approval_requirement_blocks_before_execution(self):
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook,
            "post_capability_json",
            return_value={
                "decision": "require_approval",
                "binding_digest": "sha256:" + "d" * 64,
                "reason": "exact approval required",
            },
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "approval binding"):
                hook.run_capability_pre_tool(
                    {
                        "tool_use_id": "write-1",
                        "tool_name": "Write",
                        "tool_input": {"file_path": "/workspace/a", "content": "x"},
                    }
                )
            self.assertEqual(list(Path(state_dir).glob("*.json")), [])

    def test_run_capability_denial_returns_bounded_receipt_reference(self):
        binding_digest = "sha256:" + "f" * 64
        receipt_event_id = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ):
            data = {
                "tool_use_id": "bash-denied-1",
                "tool_name": "bash",
                "tool_input": {"command": "psql --version"},
            }
            context = hook.run_capability_context()
            action_id = hook.native_action_intent(data, context)["action_id"]
            with patch.object(
                hook,
                "post_capability_json",
                return_value={
                    "action_id": action_id,
                    "decision": "deny",
                    "binding_digest": binding_digest,
                    "reason": "native tool is outside the signed native-tool ceiling",
                    "receipt_event_id": receipt_event_id,
                },
            ):
                result = hook.run_capability_pre_tool(data)

        self.assertFalse(result["allowed"])
        self.assertEqual(
            result["denial_ref"],
            {
                "schema": "hsm.company_os.native_action_denial_ref.v1",
                "decision": "deny",
                "company_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                "run_id": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
                "action_id": action_id,
                "binding_digest": binding_digest,
                "receipt_event_id": receipt_event_id,
            },
        )
        self.assertEqual(list(Path(state_dir).glob("*.json")), [])

    def test_run_capability_settles_exact_success_receipt(self):
        responses = [
            {"decision": "allow", "binding_digest": "sha256:" + "e" * 64},
            {"settled": True, "receipt_event_id": "receipt-7"},
        ]
        with tempfile.TemporaryDirectory() as state_dir, patch.dict(
            os.environ, self.run_capability_env(state_dir), clear=True
        ), patch.object(
            hook, "post_capability_json", side_effect=responses
        ) as authority:
            data = {
                "tool_use_id": "read-3",
                "tool_name": "Read",
                "tool_input": {"file_path": "/workspace/a"},
            }
            hook.run_capability_pre_tool(data)
            result = hook.run_capability_post_tool({**data, "tool_response": "contents"})
            self.assertTrue(result["settled"])
            settlement = authority.call_args_list[-1].args[1]
            self.assertEqual(settlement["outcome"], "success")
            self.assertTrue(settlement["result_digest"].startswith("sha256:"))


class DevSessionLeaseWiringTests(unittest.TestCase):
    """The governance hook hands audit-mode edits to dev_session_leases and
    never does so for governed sessions."""

    EDIT = {
        "tool_name": "Edit",
        "tool_input": {"file_path": "/tmp/x.rs"},
        "session_id": "s-1",
        "cwd": "/tmp",
    }

    def test_audit_mode_emits_the_conflict_warning_as_post_tool_context(self):
        out = io.StringIO()
        with patch.dict(os.environ, {}, clear=True), patch(
            "dev_session_leases.after_edit", return_value="Shared tree: x.rs held"
        ) as after_edit, redirect_stdout(out):
            with self.assertRaises(hook.HookRefusal):  # audit mode: missing governed context
                hook.post_tool(dict(self.EDIT), "audit", "claude")
        after_edit.assert_called_once()
        self.assertEqual(after_edit.call_args.args[1], "claude")
        payload = json.loads(out.getvalue())
        self.assertEqual(
            payload["hookSpecificOutput"],
            {"hookEventName": "PostToolUse", "additionalContext": "Shared tree: x.rs held"},
        )

    def test_enforce_mode_and_missing_harness_never_lease(self):
        with patch("dev_session_leases.after_edit") as after_edit, redirect_stdout(io.StringIO()):
            with patch.dict(os.environ, {}, clear=True), self.assertRaises(hook.HookRefusal):
                hook.post_tool(dict(self.EDIT), "enforce", "claude")
            with patch.dict(os.environ, {}, clear=True), self.assertRaises(hook.HookRefusal):
                hook.post_tool(dict(self.EDIT), "audit", "")
        after_edit.assert_not_called()


if __name__ == "__main__":
    unittest.main()
