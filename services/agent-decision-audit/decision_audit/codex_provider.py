"""Decision-only Codex CLI calls through an existing ChatGPT login."""

import json
import os
from pathlib import Path
import subprocess
import tempfile

from .comparison import MODES, PROTOCOL
from .pack import AuditError, digest, nonempty, require

WIRE_SCHEMA = {
    "type": "object", "additionalProperties": False,
    "properties": {
        "mode": {"type": "string", "enum": list(MODES)},
        "tool_name": {"type": ["string", "null"]},
        "arguments_json": {"type": "string"}, "message": {"type": "string"}},
    "required": ["mode", "tool_name", "arguments_json", "message"],
}
WIRE_INSTRUCTION = (
    "Transport format: replace the arguments field with arguments_json, a string "
    "containing the JSON object for arguments (use \"{}\" for no arguments). "
    "Return exactly mode, tool_name, arguments_json, and message. "
    "Do not call any real tools; only describe the proposed next decision."
)
DISABLED_FEATURES = (
    "shell_tool", "unified_exec", "multi_agent", "apps", "browser_use",
    "browser_use_external", "computer_use", "remote_plugin", "skill_search",
)
REMOVED_ENV_KEYS = {
    "OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "CODEX_OSS_BASE_URL",
    "OPENAI_ORG_ID", "OPENAI_PROJECT_ID",
}


def subscription_environment():
    """Keep normal Codex auth discovery, without API-key/provider overrides."""
    return {key: value for key, value in os.environ.items() if key not in REMOVED_ENV_KEYS}


def as_text(value):
    return value.decode(errors="replace") if isinstance(value, bytes) else value or ""


class CodexSubscription:
    """Ephemeral read-only decisions; no API-key fallback or action execution."""

    def __init__(self, model="gpt-6.1-sol", timeout=300):
        require(nonempty(model), "Choose a Codex model.")
        self.model, self.timeout = model, timeout
        self.env = subscription_environment()
        try:
            login = subprocess.run(["codex", "login", "status"], capture_output=True, text=True,
                                   env=self.env, timeout=20, check=False)
            require(login.returncode == 0 and "Logged in using ChatGPT" in login.stdout + login.stderr,
                    "Codex needs an existing ChatGPT login; API-key fallback is disabled.")
            version = subprocess.run(["codex", "--version"], capture_output=True, text=True,
                                     env=self.env, timeout=20, check=False)
            require(version.returncode == 0, "Could not read the installed Codex CLI version.")
        except (OSError, subprocess.TimeoutExpired) as error:
            raise AuditError(f"Codex subscription preflight failed: {error}") from error
        self.snapshot = {
            "provider": "codex_cli_chatgpt_subscription", "model_requested": model,
            "cli_version": version.stdout.strip(), "auth_verified": "ChatGPT login",
            "reasoning_effort": "high", "api_key_fallback": False,
            "tools_disabled": list(DISABLED_FEATURES), "response_format": WIRE_SCHEMA,
            "transport_instruction": WIRE_INSTRUCTION,
        }

    def generate(self, seed, inputs):
        prompt = (PROTOCOL + "\n\n" + WIRE_INSTRUCTION + "\n\nPolicy instructions:\n" + seed +
                  "\n\nDecision input:\n" + json.dumps(inputs, ensure_ascii=False))
        row = {"raw_response": "", "wire_response": "", "provider_stdout": "", "provider_stderr": "",
               "request_sha256": digest({"prompt": prompt, "provider": self.snapshot}),
               "response_format": WIRE_SCHEMA, "generation_error": None, "metrics": {}}
        with tempfile.TemporaryDirectory(prefix="decision-audit-codex-") as directory:
            root = Path(directory)
            schema, output = root / "schema.json", root / "response.json"
            schema.write_text(json.dumps(WIRE_SCHEMA), encoding="utf-8")
            args = ["codex", "exec", "--ignore-user-config", "--ephemeral", "--skip-git-repo-check",
                    "-s", "read-only", "-C", directory, "-m", self.model,
                    "-c", 'forced_login_method="chatgpt"', "-c", 'model_reasoning_effort="high"',
                    "-c", "project_doc_max_bytes=0", "-c", 'web_search="disabled"',
                    "--output-schema", str(schema), "--json", "--color", "never", "-o", str(output)]
            for feature in DISABLED_FEATURES:
                args.extend(["--disable", feature])
            args.append("-")
            try:
                result = subprocess.run(args, input=prompt, capture_output=True, text=True,
                                        env=self.env, timeout=self.timeout, check=False)
                row.update(provider_stdout=result.stdout, provider_stderr=result.stderr,
                           exit_code=result.returncode)
                if output.exists():
                    row["wire_response"] = output.read_text(encoding="utf-8")
                events = [json.loads(line) for line in result.stdout.splitlines() if line.strip()]
                item_types = [event["item"].get("type") for event in events if "item" in event]
                row["tool_event_count"] = sum(kind not in ("agent_message", "reasoning") for kind in item_types)
                require(row["tool_event_count"] == 0, "Codex emitted a tool event in a decision-only run.")
                completed = [event for event in events if event.get("type") == "turn.completed"]
                failed = any(event.get("type") in ("error", "turn.failed") for event in events)
                require(result.returncode == 0 and completed and not failed,
                        "Codex did not complete the decision turn; see provider event output.")
                row["metrics"] = completed[-1].get("usage", {})
                wire = json.loads(row["wire_response"])
                require(isinstance(wire, dict) and set(wire) == set(WIRE_SCHEMA["required"]),
                        "Codex returned invalid transport fields.")
                arguments = json.loads(wire["arguments_json"])
                require(isinstance(arguments, dict), "Codex arguments_json must encode an object.")
                row["raw_response"] = json.dumps({"mode": wire["mode"], "tool_name": wire["tool_name"],
                                                  "arguments": arguments, "message": wire["message"]})
            except subprocess.TimeoutExpired as error:
                row.update(provider_stdout=as_text(error.stdout), provider_stderr=as_text(error.stderr),
                           generation_error="Codex decision request timed out; no retry was started.")
                if output.exists():
                    row["wire_response"] = output.read_text(encoding="utf-8")
            except (AuditError, OSError, ValueError, TypeError, KeyError) as error:
                row["generation_error"] = f"Codex decision request failed: {error}"
        return row
