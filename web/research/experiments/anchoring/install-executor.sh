#!/bin/bash
# Owner-run bootstrap. No passwords or private keys are accepted as arguments.
set -euo pipefail

source_dir="$(cd "$(dirname "$0")" && pwd)"
install_dir='/usr/local/libexec/hsm-anchoring'
state_dir='/Library/Application Support/HSMAnchoring'
executor_user='_hsm_anchor'

if [[ "${1:-}" != '--install-as-root' ]]; then
  [[ "$(id -u)" != 0 ]] || { echo 'Start this script as the owner, not root.' >&2; exit 1; }
  build_dir="$(mktemp -d /private/tmp/hsm-anchor-install.XXXXXX)"
  trap 'rm -rf "$build_dir"; /usr/bin/sudo -k' EXIT
  /usr/bin/swiftc -module-cache-path "$build_dir/modules" "$source_dir/touch-id-owner.swift" -o "$build_dir/owner"
  /usr/bin/codesign --force --sign - --identifier com.hsm.anchoring.owner "$build_dir/owner"
  "$build_dir/owner" enroll > "$build_dir/owner-public.pem"
  node_path="$(command -v node)"
  "$node_path" --input-type=module -e 'if (Number(process.versions.node.split(".")[0]) < 24) process.exit(1)'
  printf 'Installing isolated executor and pinning the enrolled public key. Administrator authorization follows.\n'
  /usr/bin/sudo /bin/bash "$source_dir/install-executor.sh" --install-as-root "$(id -un)" "$node_path" "$build_dir"
  printf 'Installed. No experiment has run. Configure trusted provider profiles before staging.\n'
  exit 0
fi

[[ "$(id -u)" == 0 && "$#" == 4 ]] || { echo 'Administrator installation required.' >&2; exit 1; }
owner_user="$2"
node_path="$3"
build_dir="$4"
[[ "$owner_user" =~ ^[a-zA-Z][a-zA-Z0-9_-]*$ ]] || { echo 'Invalid owner account.' >&2; exit 1; }
[[ ! -e "$install_dir" && ! -e "$state_dir" && ! -e /etc/sudoers.d/hsm-anchoring ]] || {
  echo 'Refusing to replace an existing executor installation.' >&2; exit 1;
}
inbox='/Users/Shared/HSMAnchoringInbox'
[[ ! -e "$inbox" ]] || { echo 'Inbox already exists; inspect ownership before installation.' >&2; exit 1; }
if /usr/bin/id "$executor_user" >/dev/null 2>&1; then
  echo 'Executor account already exists; inspect it rather than replacing it.' >&2; exit 1
fi
owner_uid="$(/usr/bin/id -u "$owner_user")"
executor_uid="$(/usr/bin/python3 - <<'PY'
import subprocess
occupied = set()
for kind, field in [('Users', 'UniqueID'), ('Groups', 'PrimaryGroupID')]:
    rows = subprocess.check_output(['/usr/bin/dscl', '.', '-list', '/' + kind, field], text=True)
    occupied.update(int(row.split()[-1]) for row in rows.splitlines() if row.split())
print(next(uid for uid in range(452, 500) if uid not in occupied))
PY
)"

/usr/bin/dscl . -create "/Groups/$executor_user"
/usr/bin/dscl . -create "/Groups/$executor_user" PrimaryGroupID "$executor_uid"
/usr/bin/dscl . -create "/Users/$executor_user"
/usr/bin/dscl . -create "/Users/$executor_user" UniqueID "$executor_uid"
/usr/bin/dscl . -create "/Users/$executor_user" PrimaryGroupID "$executor_uid"
/usr/bin/dscl . -create "/Users/$executor_user" NFSHomeDirectory "$state_dir"
/usr/bin/dscl . -create "/Users/$executor_user" UserShell /usr/bin/false
/usr/bin/dscl . -create "/Users/$executor_user" Password '*'
/usr/bin/dscl . -create "/Users/$executor_user" IsHidden 1
/usr/bin/install -d -o root -g wheel -m 755 "$install_dir"
/usr/bin/install -d -o "$executor_user" -g "$executor_user" -m 700 "$state_dir"
/usr/bin/install -d -o root -g wheel -m 1777 "$inbox"
for module in executor.mjs executor-store.mjs replay.mjs protocol.mjs runner.mjs report.mjs; do
  /usr/bin/install -o root -g wheel -m 644 "$source_dir/$module" "$install_dir/$module"
done
/usr/bin/install -o root -g wheel -m 755 "$node_path" "$install_dir/node"
/usr/bin/install -o root -g wheel -m 755 "$build_dir/owner" "$install_dir/owner"
/usr/bin/install -o root -g wheel -m 644 "$build_dir/owner-public.pem" "$install_dir/owner-public.pem"
cat > "$install_dir/execute" <<'SH'
#!/bin/sh
exec /usr/bin/env -i HOME='/Library/Application Support/HSMAnchoring' PATH=/usr/bin:/bin /usr/local/libexec/hsm-anchoring/node /usr/local/libexec/hsm-anchoring/executor.mjs "$@"
SH
/bin/chmod 755 "$install_dir/execute"

"$install_dir/node" --input-type=module - "$install_dir" "$executor_uid" "$owner_uid" <<'JS'
import { createHash, createPublicKey } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
const [directory, executorUid, ownerUid] = process.argv.slice(2);
const key = createPublicKey(readFileSync(directory + '/owner-public.pem'));
if (key.asymmetricKeyType !== 'ec' || key.asymmetricKeyDetails.namedCurve !== 'prime256v1') throw Error('Expected P-256 owner key');
const runtime_files = ['node', 'execute', 'owner', 'executor.mjs', 'executor-store.mjs', 'replay.mjs', 'protocol.mjs', 'runner.mjs', 'report.mjs'];
const digest = value => createHash('sha256').update(value).digest('hex');
const files = runtime_files.map(name => ({ name, sha256: digest(readFileSync(directory + '/' + name)) }));
const runtime_sha256 = digest(JSON.stringify(files));
writeFileSync(directory + '/config.json', JSON.stringify({ executor_uid: Number(executorUid), submitter_uid: Number(ownerUid), runtime_files, runtime_sha256, profiles: [] }, null, 2), { mode: 0o640, flag: 'wx' });
JS
/usr/sbin/chown "root:$executor_user" "$install_dir/config.json"
/usr/bin/install -d -o root -g wheel -m 755 /etc/sudoers.d
root_scratch="$(/usr/bin/mktemp -d /private/tmp/hsm-anchor-root.XXXXXX)"
trap 'rm -rf "$root_scratch"' EXIT
sudoers_file="$root_scratch/sudoers"
printf '%s ALL = (%s) NOPASSWD: %s/execute *\n' "$owner_user" "$executor_user" "$install_dir" > "$sudoers_file"
/usr/sbin/visudo -cf "$sudoers_file"
/usr/bin/install -o root -g wheel -m 440 "$sudoers_file" /etc/sudoers.d/hsm-anchoring
printf 'Executor account: %s (uid %s). Provider profiles are empty; execution fails closed.\n' "$executor_user" "$executor_uid"
