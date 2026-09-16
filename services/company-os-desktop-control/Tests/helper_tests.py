"""Only rejection paths and read-only health: this test never submits valid input."""
import json
import subprocess
import sys
import tempfile
from pathlib import Path

helper = sys.argv[1]
base = {"schema": "hsm.company_os.desktop_native.v1", "allowed_bundle_ids": []}

def call(**kwargs):
    result = subprocess.run([helper], input=json.dumps(base | kwargs), text=True,
                            capture_output=True, timeout=20)
    return result.returncode, json.loads(result.stdout)

code, result = call(operation="execute", request={"operation": "key", "key": "Hyper+Q"}, observation={})
assert code != 0 and result["error"].startswith("invalid_key:"), result
code, result = call(operation="execute", request={"operation": "key", "key": "Meta+Q", "postcondition": {"kind": "window_title_contains", "value": "Done"}}, observation={})
assert code != 0 and result["error"].startswith("unsupported_postcondition:"), result
code, result = call(operation="observe", target_bundle_id="com.apple.TextEdit")
assert code != 0 and result["error"].startswith("app_not_allowed:"), result
with tempfile.TemporaryDirectory() as directory:
    stop = Path(directory) / "stop"
    stop.touch()
    code, result = call(operation="observe", target_bundle_id="com.apple.TextEdit", stop_file=str(stop))
    assert code != 0 and result["error"].startswith("stopped:"), result
code, result = call(operation="health")
assert code == 0 and result["status"] in {"healthy", "permissions_required"}, result
assert result["apps"] == [], "Discovery must be restricted to allowed apps"
assert isinstance(result["permissions"]["accessibility"], bool), result
assert isinstance(result["permissions"]["screen_recording"], bool), result
print("PASS: executable invalid-key/allowlist/stop rejection and read-only health")
print(json.dumps(result, sort_keys=True))
