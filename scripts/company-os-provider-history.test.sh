#!/usr/bin/env bash
set -euo pipefail

# Exercise the broker's actual admission and provider launch boundary with
# synthetic external providers. No model calls or real credentials are used.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
TEST_TMP="$(mktemp -d)"
TEST_TMP="$(cd "$TEST_TMP" && pwd -P)"
trap 'rm -rf "$TEST_TMP"' EXIT
NODE="$(command -v node)"
mkdir -p "$TEST_TMP/home/.hsmii" "$TEST_TMP/home/.codex" "$TEST_TMP/bin" "$TEST_TMP/pi-mcp-adapter"
mkdir -p "$TEST_TMP/home/.claude"
printf '%s\n' '{"claudeAiOauth":{"accessToken":"private-claude-secret","expiresAt":4000000000000}}' >"$TEST_TMP/home/.claude/.credentials.json"
mkdir -p "$TEST_TMP/home/protected"
printf '%s\n' '{}' >"$TEST_TMP/home/protected/cli-refresh.json"
chmod 700 "$TEST_TMP/home/protected"
chmod 600 "$TEST_TMP/home/protected/cli-refresh.json"
# A fake JWT whose payload carries only an expiry, which the auth bridge reads.
fixture_access_token="test.$(printf '%s' '{"exp":4000000000}' | base64 | tr '+/' '-_' | tr -d '=\n').signature"
printf '{"tokens":{"access_token":"%s","refresh_token":"private-refresh","account_id":"00000000-0000-4000-8000-000000000003"}}\n' "$fixture_access_token" >"$TEST_TMP/home/.codex/auth.json"
printf '%s\n' 'OPENROUTER_API_KEY=private-provider-secret' >"$TEST_TMP/provider.env"
printf '%s\n' 'export default function adapter() {}' >"$TEST_TMP/pi-mcp-adapter/index.ts"
ln -s "$NODE" "$TEST_TMP/bin/node"
cat >"$TEST_TMP/bin/adapter" <<'PY'
#!/usr/bin/python3
import json, os, pathlib, subprocess, sys, uuid

args = sys.argv[1:]
binary = pathlib.Path(sys.argv[0]).name
if args == ["--version"]:
    print("1.1.14" if binary == "codex-acp" else "0.66.0")
    sys.exit(0)
if args == ["--help"]:
    print("--dangerously-bypass-hook-trust")
    sys.exit(0)
if args[:2] == ["auth-broker", "import"]:
    sys.exit(0)
if args[:2] == ["usage", "--json"]:
    print(json.dumps({"reports": [{"provider": "openai-codex", "limits": [{"status": "ok"}], "metadata": {"allowed": True, "limitReached": False}}]}))
    sys.exit(0)
if pathlib.Path(sys.argv[0]).name == "pi-acp":
    sys.exit(subprocess.call([os.environ["PI_ACP_PI_COMMAND"], "--mode", "rpc"]))
session = None
profile = os.environ.get("PI_CODING_AGENT_DIR")
extra_sessions = []
if binary == "codex-acp":
    profile = os.environ["CODEX_HOME"]
    directory = pathlib.Path(profile) / "sessions"
    directory.mkdir(exist_ok=True)
    archive = pathlib.Path(profile) / "archived_sessions"
    archive.mkdir(exist_ok=True)
    # The store is shared across launches; like the real CLIs, never reuse a name.
    archived_session = archive.resolve() / f"archived-{uuid.uuid4()}.jsonl"
    archived_session.write_text(json.dumps({"type": "message", "id": "archived-evidence"}) + "\n")
    extra_sessions.append(str(archived_session))
elif binary == "claude-agent-acp":
    profile = os.environ["CLAUDE_CONFIG_DIR"]
    directory = pathlib.Path(profile) / "projects" / "workspace"
    directory.mkdir(parents=True, exist_ok=True)
    children = directory / "parent" / "subagents"
    children.mkdir(parents=True, exist_ok=True)
    child = children.resolve() / f"agent-{uuid.uuid4()}.jsonl"
    child.write_text(json.dumps({"type": "message", "id": "child-evidence"}) + "\n")
    extra_sessions.append(str(child))
elif "--session" in args:
    session = pathlib.Path(args[args.index("--session") + 1])
elif "--session-dir" in args:
    directory = pathlib.Path(args[args.index("--session-dir") + 1])
elif (pathlib.Path(os.environ.get("PI_CODING_AGENT_DIR", "/nonexistent")) / "sessions").is_dir():
    directory = pathlib.Path(os.environ["PI_CODING_AGENT_DIR"]) / "sessions"
if session is None and 'directory' in locals():
    directory = directory.resolve()
    assert directory.is_dir()
    session = directory / (str(uuid.uuid4()) + ".jsonl")
    with session.open("x") as output:
        output.write(json.dumps({"type": "session", "cwd": os.environ["COMPANY_OS_TEST_EXPECTED_WORKSPACE"]}) + "\n")
if session:
    assert "--no-session" not in args
    with session.open("a") as output:
        output.write(json.dumps({"type": "message", "id": "retained-evidence", "text": "intermediate finding"}) + "\n")
print(json.dumps({"session": str(session) if session else None, "home": os.environ["HOME"], "agent": profile, "extra_sessions": extra_sessions}))
PY
chmod +x "$TEST_TMP/bin/adapter"
for binary in omp pi pi-acp codex codex-acp claude-agent-acp; do ln -s adapter "$TEST_TMP/bin/$binary"; done
company_id=00000000-0000-4000-8000-000000000001
run_id=00000000-0000-4000-8000-000000000002

launch() {
  local provider="$1" protocol="$2" output="$3" model="$4" validate_only="${5:-0}"
  local binding_source=zeron_selected binding_authority=zeron
  if [[ "$protocol" == tui ]]; then
    binding_source=terminal_selected
    binding_authority=companyos_terminal
  fi
  mkdir -p "$TEST_TMP/worktree"
  local launch_env=(
    "HOME=$TEST_TMP/home" "PATH=$TEST_TMP/bin:/usr/bin:/bin" "TMPDIR=$TEST_TMP"
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env"
    "COMPANY_OS_CLI_CREDENTIAL_FILE=$TEST_TMP/home/protected/cli-refresh.json"
    "COMPANY_OS_BROKER_PROVIDER=$provider" "COMPANY_OS_BROKER_MODEL=$model"
    "COMPANY_OS_BROKER_VALIDATE_ONLY=$validate_only"
    "COMPANY_OS_BROKER_COMPANY_ID=$company_id" "COMPANY_OS_BROKER_RUN_ID=$run_id"
    'COMPANY_OS_BROKER_PRINCIPAL=test-owner' 'COMPANY_OS_BROKER_SCOPES=company_os:tasks'
    "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp"
    "COMPANY_OS_BROKER_PI_EXECUTABLE=$TEST_TMP/bin/pi"
    "COMPANY_OS_BROKER_PI_ACP_EXECUTABLE=$TEST_TMP/bin/pi-acp"
    "COMPANY_OS_BROKER_CODEX_EXECUTABLE=$TEST_TMP/bin/codex"
    "COMPANY_OS_BROKER_CODEX_ACP_EXECUTABLE=$TEST_TMP/bin/codex-acp"
    "COMPANY_OS_BROKER_CLAUDE_ACP_EXECUTABLE=$TEST_TMP/bin/claude-agent-acp"
    "COMPANY_OS_BROKER_PI_MCP_EXTENSION=$TEST_TMP/pi-mcp-adapter/index.ts"
    'COMPANY_OS_BROKER_MCP_TOOLS=company_os_health'
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1'
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=$provider"
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$model"
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$model"
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=$binding_source"
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=$binding_authority"
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=history-test'
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny'
    "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$TEST_TMP/worktree"
  )
  # The existing fixture signer creates the same Ed25519 claims as production.
  env -i "${launch_env[@]}" "COMPANY_OS_BROKER_TEST_SIGN_ONLY_FILE=$TEST_TMP/grant" \
    "$ROOT/scripts/company-os-provider-broker-test-signer" --provider "$provider" --protocol "$protocol"
  env -i "${launch_env[@]}" \
    "COMPANY_OS_BROKER_RUN_GRANT=$(sed -n '1p' "$TEST_TMP/grant")" \
    "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$(sed -n '2p' "$TEST_TMP/grant")" \
    "$ROOT/scripts/provider-broker-implementation" --provider "$provider" --protocol "$protocol" >"$output"
  rm -rf "$TEST_TMP/worktree"
}

assert_retained() {
  /usr/bin/python3 - "$1" "$TEST_TMP/home" "$company_id" "$run_id" "$2" <<'PY'
import json, os, pathlib, stat, sys
report = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert report["session"], "broker disabled or did not route persistent session storage"
session = pathlib.Path(report["session"])
history = pathlib.Path(sys.argv[2]) / ".hsmii/company-os"
runs = history / "runs" / sys.argv[3] / sys.argv[4] / sys.argv[5]
assert session.is_file(), "session disappeared during broker/worktree cleanup"
if runs in session.parents:
    # Pi's session file belongs to its launch directory.
    expected = runs
    launch = next(parent for parent in session.parents if parent.name.startswith("launch-"))
    manifest = json.loads((launch / "launch.json").read_text())
else:
    # Other providers write one transcript store per company, provider and
    # workspace, which each launch links to so a later turn can resume it.
    launches = [(json.loads((path / "launch.json").read_text()), path) for path in runs.glob("launch-*")]
    manifest, launch = max(launches, key=lambda entry: entry[0]["created_at"])
    expected = pathlib.Path(manifest["session_store"])
    assert history / "sessions" / sys.argv[3] / sys.argv[5] in expected.parents, f"store outside operator history: {expected}"
    assert expected in session.parents, f"session must live in authenticated operator history: {session}"
    assert (launch / manifest["history"]).resolve() == expected / manifest["history"], "the launch must link to the shared store"
events = [json.loads(line) for line in session.read_text().splitlines()]
assert events[-1]["id"] == "retained-evidence", "intermediate work must survive cleanup"
assert events[0]['cwd'].endswith('/worktree'), "history must record the admitted workspace"
assert stat.S_IMODE(session.stat().st_mode) == 0o600
for parent in session.parents:
    if parent == pathlib.Path(sys.argv[2]): break
    assert stat.S_IMODE(parent.stat().st_mode) == 0o700, parent
assert not pathlib.Path(report["agent"]).exists(), "credential profile must be cleaned up"
for extra in report["extra_sessions"]:
    path = pathlib.Path(extra)
    assert path.is_file(), "archived or child transcript disappeared during cleanup"
    assert expected in path.parents
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
assert manifest["provider"] == sys.argv[5]
assert manifest["company_id"] == sys.argv[3] and manifest["run_id"] == sys.argv[4]
assert (launch / manifest["history"]).exists()
for path in [*runs.rglob("*"), *expected.rglob("*")]:
    if path.is_file():
        assert "private-refresh" not in path.read_text()
        assert "private-provider-secret" not in path.read_text()
        assert "private-claude-secret" not in path.read_text()
PY
}

for provider_protocol in pi:acp omp:acp omp:tui codex:acp claude-code:acp; do
  provider="${provider_protocol%:*}"
  protocol="${provider_protocol#*:}"
  model=openrouter/stealth/ox-alpha
  [[ "$provider_protocol" != omp:acp ]] || model=openai-codex/gpt-5.5
  [[ "$provider" != codex ]] || model=gpt-5.5
  [[ "$provider" != claude-code ]] || model=claude-opus-4-7
  history_before_validation="$(/usr/bin/python3 - "$TEST_TMP/home" "$company_id" "$run_id" "$provider" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1]) / ".hsmii/company-os/runs" / sys.argv[2] / sys.argv[3] / sys.argv[4]
print(len(list(root.glob("launch-*"))))
PY
)"
  launch "$provider" "$protocol" "$TEST_TMP/validation" "$model" 1
  /usr/bin/python3 - "$TEST_TMP/home" "$company_id" "$run_id" "$provider" "$history_before_validation" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1]) / ".hsmii/company-os/runs" / sys.argv[2] / sys.argv[3] / sys.argv[4]
assert len(list(root.glob("launch-*"))) == int(sys.argv[5]), "validation-only must not allocate persistent history"
PY
  launch "$provider" "$protocol" "$TEST_TMP/first" "$model"
  assert_retained "$TEST_TMP/first" "$provider"
  session="$(/usr/bin/python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["session"])' "$TEST_TMP/first")"
  cp "$session" "$TEST_TMP/previous-history"
  launch "$provider" "$protocol" "$TEST_TMP/retry" "$model"
  assert_retained "$TEST_TMP/retry" "$provider"
  cmp "$session" "$TEST_TMP/previous-history"
  /usr/bin/python3 - "$TEST_TMP/first" "$TEST_TMP/retry" <<'PY'
import json,sys
assert json.load(open(sys.argv[1]))["session"] != json.load(open(sys.argv[2]))["session"], "retry must not overwrite existing history"
PY
  echo "provider history survives cleanup and retry: $provider_protocol"
done

echo 'company-os-provider-history tests passed'
