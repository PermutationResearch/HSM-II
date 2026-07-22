#!/bin/bash
set -euo pipefail

usage() {
  echo "usage: sudo $0 <broker-binary> <authorized-user> <database-url-file> [jj-binary] [acceptance-barrier-root]" >&2
  exit 64
}

[[ "$(uname -s)" == "Darwin" ]] || { echo "macOS is required" >&2; exit 69; }
[[ "$(id -u)" -eq 0 ]] || { echo "root is required" >&2; exit 77; }
[[ $# -ge 3 && $# -le 5 ]] || usage

broker_source="$1"
supervisor_source="$(/usr/bin/dirname "$broker_source")/hsm_vcs_broker_supervisor"
authorized_user="$2"
database_source="$3"
jj_source="${4:-}"
acceptance_barrier_root="${5:-}"
broker_user="_hsm_vcs_broker"
supervisor_user="_hsm_vcs_supervisor"
service_root="/Library/Application Support/HSM/VcsBroker"
config_root="$service_root/config"
secret_root="$service_root/secrets"
vault_root="$service_root/vault"
run_root="$service_root/run"
install_root="/usr/local/libexec"
broker_binary="$install_root/hsm-vcs-broker"
supervisor_binary="$install_root/hsm-vcs-broker-supervisor"
if [[ -x "/Library/Developer/CommandLineTools/usr/bin/git" ]]; then
  git_source="/Library/Developer/CommandLineTools/usr/bin/git"
else
  git_source="/usr/bin/git"
fi
jj_installed_source="$install_root/hsm-vcs-broker-jj-source"
config_path="$config_root/broker.json"
database_path="$secret_root/database-url"
launcher_path="$install_root/hsm-vcs-broker-launch"
plist_path="/Library/LaunchDaemons/com.hsm.vcs-broker.plist"

[[ -f "$broker_source" && ! -L "$broker_source" && -x "$broker_source" ]] || {
  echo "broker binary must be an executable non-symlink file" >&2
  exit 65
}
[[ -f "$supervisor_source" && ! -L "$supervisor_source" && -x "$supervisor_source" ]] || {
  echo "supervisor binary must be an executable non-symlink sibling of the broker binary" >&2
  exit 65
}
[[ -f "$database_source" && ! -L "$database_source" ]] || {
  echo "database URL source must be a non-symlink file" >&2
  exit 65
}
database_url="$(/bin/cat "$database_source")"
[[ -n "$database_url" ]] || { echo "database URL source is empty" >&2; exit 65; }
/usr/bin/env HSM_COMPANY_OS_DATABASE_URL="$database_url" \
  "$broker_source" --attest-database || {
    echo "database URL is not the dedicated restricted broker login" >&2
    exit 78
  }
unset database_url
if [[ -n "$jj_source" ]]; then
  [[ -f "$jj_source" && ! -L "$jj_source" && -x "$jj_source" ]] || {
    echo "jj binary must be an executable non-symlink file" >&2
    exit 65
  }
fi
if [[ -n "$acceptance_barrier_root" ]]; then
  [[ "$acceptance_barrier_root" == "$run_root/acceptance" ]] || {
    echo "acceptance barrier root must use the fixed broker run path" >&2
    exit 65
  }
fi
id "$authorized_user" >/dev/null 2>&1 || { echo "authorized user does not exist" >&2; exit 67; }
authorized_uid="$(id -u "$authorized_user")"
authorized_gid="$(id -g "$authorized_user")"
authorized_group="$(id -gn "$authorized_user")"
[[ "$authorized_group" =~ ^[A-Za-z0-9_.-]+$ ]] || {
  echo "authorized group name is not launchd-safe" >&2
  exit 65
}

create_service_user() {
  local service_user="$1"
  local primary_gid="$2"
  if id "$service_user" >/dev/null 2>&1; then
    return
  fi
  local service_uid=""
  for candidate in $(seq 450 499); do
    if ! /usr/bin/dscl . -search /Users UniqueID "$candidate" | /usr/bin/grep -q .; then
      service_uid="$candidate"
      break
    fi
  done
  [[ -n "$service_uid" ]] || { echo "no dedicated service UID is available" >&2; exit 75; }
  /usr/bin/dscl . -create "/Users/$service_user"
  /usr/bin/dscl . -create "/Users/$service_user" UniqueID "$service_uid"
  /usr/bin/dscl . -create "/Users/$service_user" PrimaryGroupID "$primary_gid"
  /usr/bin/dscl . -create "/Users/$service_user" UserShell /usr/bin/false
  /usr/bin/dscl . -create "/Users/$service_user" NFSHomeDirectory /var/empty
  /usr/bin/dscl . -create "/Users/$service_user" IsHidden 1
  /usr/bin/dscl . -create "/Users/$service_user" Password '*'
}
create_service_user "$broker_user" "$authorized_gid"
create_service_user "$supervisor_user" "$authorized_gid"
broker_uid="$(id -u "$broker_user")"
supervisor_uid="$(id -u "$supervisor_user")"
[[ "$(id -g "$broker_user")" == "$authorized_gid" ]] || {
  echo "existing broker user has the wrong primary group" >&2
  exit 78
}
[[ "$(id -g "$supervisor_user")" == "$authorized_gid" ]] || {
  echo "existing supervisor user has the wrong primary group" >&2
  exit 78
}
[[ "$broker_uid" != "$authorized_uid" && "$supervisor_uid" != "$authorized_uid" && \
   "$broker_uid" != "$supervisor_uid" ]] || {
  echo "broker, supervisor, and agent must have distinct UIDs" >&2
  exit 78
}
read_dscl_value() {
  local service_user="$1"
  local attribute="$2"
  /usr/bin/dscl . -read "/Users/$service_user" "$attribute" 2>/dev/null |
    /usr/bin/sed -n \
      -e "s/^$attribute: //p" \
      -e "s/^dsAttrTypeNative:$attribute: //p"
}
for service_user in "$broker_user" "$supervisor_user"; do
  [[ "$(read_dscl_value "$service_user" UserShell)" == "/usr/bin/false" ]] || {
    echo "$service_user must have a non-login shell" >&2; exit 78;
  }
  [[ "$(read_dscl_value "$service_user" NFSHomeDirectory)" == "/var/empty" ]] || {
    echo "$service_user must have /var/empty as its home" >&2; exit 78;
  }
  [[ "$(read_dscl_value "$service_user" IsHidden)" == "1" ]] || {
    echo "$service_user must be hidden" >&2; exit 78;
  }
  [[ "$(read_dscl_value "$service_user" Password)" == "*" ]] || {
    echo "$service_user authentication must be disabled" >&2; exit 78;
  }
  if [[ -n "$(read_dscl_value "$service_user" AuthenticationAuthority)" ]]; then
    echo "$service_user must not have an authentication authority" >&2
    exit 78
  fi
done

/usr/bin/install -d -o root -g wheel -m 0755 "$install_root"
/usr/bin/install -o root -g wheel -m 0755 "$broker_source" "$broker_binary"
/usr/bin/install -o root -g wheel -m 0755 "$supervisor_source" "$supervisor_binary"
if [[ -n "$jj_source" ]]; then
  /usr/bin/install -o root -g wheel -m 0755 "$jj_source" "$jj_installed_source"
fi

/usr/bin/install -d -o root -g wheel -m 0755 "/Library/Application Support/HSM"
/usr/bin/install -d -o "$broker_uid" -g "$authorized_gid" -m 0710 "$service_root"
/usr/bin/install -d -o "$broker_uid" -g "$authorized_gid" -m 0700 \
  "$config_root" "$secret_root" "$vault_root"
/usr/bin/install -d -o "$broker_uid" -g "$authorized_gid" -m 0700 \
  "$vault_root/repositories" "$vault_root/staging" "$vault_root/published" "$vault_root/rewinds" \
  "$vault_root/executables"
/usr/bin/install -d -o "$broker_uid" -g "$authorized_gid" -m 0710 "$run_root"
if [[ -n "$acceptance_barrier_root" ]]; then
  /usr/bin/install -d -o "$broker_uid" -g "$authorized_gid" -m 0700 \
    "$acceptance_barrier_root"
  acceptance_barrier_json="\"$acceptance_barrier_root\""
else
  acceptance_barrier_json="null"
fi
/usr/bin/install -o "$broker_uid" -g "$authorized_gid" -m 0600 \
  "$database_source" "$database_path"

git_digest="$(/usr/bin/shasum -a 256 "$git_source" | /usr/bin/awk '{print $1}')"
if [[ -n "$jj_source" ]]; then
  jj_digest="$(/usr/bin/shasum -a 256 "$jj_installed_source" | /usr/bin/awk '{print $1}')"
  jj_json="{\"source\":\"$jj_installed_source\",\"sha256\":\"$jj_digest\"}"
else
  jj_json="null"
fi

/usr/bin/install -o "$broker_uid" -g "$authorized_gid" -m 0600 /dev/null "$config_path"
/bin/cat >"$config_path" <<EOF
{
  "protocol_version": 2,
  "vault_root": "$vault_root",
  "socket_path": "$run_root/broker.sock",
  "broker_uid": $broker_uid,
  "broker_gid": $authorized_gid,
  "authorized_peer_uid": $supervisor_uid,
  "authorized_peer_gid": $authorized_gid,
  "git": {"source": "$git_source", "sha256": "$git_digest"},
  "jujutsu": $jj_json,
  "acceptance_barrier_root": $acceptance_barrier_json
}
EOF
/usr/sbin/chown "$broker_uid:$authorized_gid" "$config_path"
/bin/chmod 0600 "$config_path"

/usr/bin/install -o root -g wheel -m 0755 /dev/null "$launcher_path"
/bin/cat >"$launcher_path" <<EOF
#!/bin/bash
set -euo pipefail
database_url="\$(/bin/cat '$database_path')"
[[ -n "\$database_url" ]] || { echo "broker database URL is empty" >&2; exit 78; }
export HSM_COMPANY_OS_DATABASE_URL="\$database_url"
exec '$broker_binary' '$config_path'
EOF
/usr/sbin/chown root:wheel "$launcher_path"
/bin/chmod 0755 "$launcher_path"

/usr/bin/install -o root -g wheel -m 0644 /dev/null "$plist_path"
/bin/cat >"$plist_path" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>com.hsm.vcs-broker</string>
  <key>ProgramArguments</key><array><string>$launcher_path</string></array>
  <key>UserName</key><string>$broker_user</string>
  <key>GroupName</key><string>$authorized_group</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Background</string>
  <key>StandardOutPath</key><string>/dev/null</string>
  <key>StandardErrorPath</key><string>/dev/null</string>
  <key>Umask</key><integer>63</integer>
  <key>ThrottleInterval</key><integer>10</integer>
</dict></plist>
EOF
/usr/sbin/chown root:wheel "$plist_path"
/bin/chmod 0644 "$plist_path"
/usr/bin/plutil -lint "$plist_path"

/bin/launchctl bootout system/com.hsm.vcs-broker >/dev/null 2>&1 || true
# launchd may terminate the daemon without running Rust destructors, leaving
# the exact old Unix socket behind. After bootout, remove only a verified socket
# at the fixed broker-owned path; any other file type fails closed.
if [[ -e "$run_root/broker.sock" || -S "$run_root/broker.sock" ]]; then
  [[ -S "$run_root/broker.sock" && ! -L "$run_root/broker.sock" ]] || {
    echo "refusing to replace a non-socket broker endpoint" >&2
    exit 78
  }
  socket_uid="$(/usr/bin/stat -f '%u' "$run_root/broker.sock")"
  socket_gid="$(/usr/bin/stat -f '%g' "$run_root/broker.sock")"
  [[ "$socket_uid" == "$broker_uid" && "$socket_gid" == "$authorized_gid" ]] || {
    echo "refusing to replace a foreign-owned broker socket" >&2
    exit 78
  }
  /bin/rm -f "$run_root/broker.sock"
fi
/bin/launchctl bootstrap system "$plist_path"
/bin/launchctl enable system/com.hsm.vcs-broker
echo "installed com.hsm.vcs-broker for supervisor $supervisor_user ($supervisor_uid:$authorized_gid); agent export owner=$authorized_user ($authorized_uid:$authorized_gid)"
