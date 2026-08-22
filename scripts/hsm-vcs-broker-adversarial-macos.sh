#!/bin/bash
set -euo pipefail

usage() {
  echo "usage: sudo $0 <authorized-user> <iterations> <probe-binary> <admin-database-url-file>" >&2
  exit 64
}

[[ "$(uname -s)" == "Darwin" ]] || { echo "macOS is required" >&2; exit 69; }
[[ "$(id -u)" -eq 0 ]] || {
  echo "root is required; rerun this exact harness through sudo" >&2
  echo "  sudo $0 <authorized-user> <iterations> <probe-binary> <admin-database-url-file>" >&2
  exit 77
}
[[ $# -eq 4 ]] || usage

authorized_user="$1"
supervisor_user="_hsm_vcs_supervisor"
iterations="$2"
probe_source_binary="$3"
probe_database_source="$4"
[[ "$iterations" =~ ^[1-9][0-9]*$ ]] || usage
id "$authorized_user" >/dev/null 2>&1 || { echo "authorized user does not exist" >&2; exit 67; }
id "$supervisor_user" >/dev/null 2>&1 || { echo "dedicated supervisor user does not exist" >&2; exit 67; }
authorized_group="$(id -gn "$authorized_user")"
[[ "$(id -u "$supervisor_user")" != "$(id -u "$authorized_user")" ]] || {
  echo "supervisor and agent must have distinct UIDs" >&2
  exit 78
}
[[ "$(id -g "$supervisor_user")" == "$(id -g "$authorized_user")" ]] || {
  echo "supervisor and agent export groups do not match" >&2
  exit 78
}
# Synthetic repository directories/files must be group-traversable/readable by
# the dedicated broker while remaining inaccessible to other users.
umask 0027

service_root="/Library/Application Support/HSM/VcsBroker"
config_root="$service_root/config"
secret_root="$service_root/secrets"
vault_root="$service_root/vault"
run_root="$service_root/run"
acceptance_barrier_root="$run_root/acceptance"
launcher_path="/usr/local/libexec/hsm-vcs-broker-launch"
supervisor_path="/usr/local/libexec/hsm-vcs-broker-supervisor"
plist_path="/Library/LaunchDaemons/com.hsm.vcs-broker.plist"
for path in "$service_root" "$config_root" "$secret_root" "$vault_root" "$vault_root/repositories" \
  "$vault_root/staging" "$vault_root/published" "$vault_root/rewinds" \
  "$vault_root/executables" "$run_root"; do
  [[ -d "$path" && ! -L "$path" ]] || { echo "missing non-symlink broker path: $path" >&2; exit 66; }
done
[[ -d "$acceptance_barrier_root" && ! -L "$acceptance_barrier_root" ]] || {
  echo "installed broker is not configured for deterministic acceptance barriers" >&2
  exit 66
}
[[ -S "$run_root/broker.sock" && ! -L "$run_root/broker.sock" ]] || {
  echo "missing non-symlink broker socket" >&2
  exit 66
}
[[ -f "$secret_root/database-url" && ! -L "$secret_root/database-url" ]] || {
  echo "missing non-symlink broker database secret" >&2
  exit 66
}
[[ -f "$launcher_path" && ! -L "$launcher_path" ]] || {
  echo "missing non-symlink broker launcher" >&2
  exit 66
}
[[ -f "$supervisor_path" && ! -L "$supervisor_path" && -x "$supervisor_path" ]] || {
  echo "missing installed one-shot supervisor" >&2
  exit 66
}
[[ -f "$plist_path" && ! -L "$plist_path" ]] || {
  echo "missing non-symlink broker LaunchDaemon plist" >&2
  exit 66
}
[[ -f "$vault_root/executables/git" && ! -L "$vault_root/executables/git" ]] || {
  echo "missing pinned Git executable" >&2
  exit 66
}
[[ -f "$probe_source_binary" && ! -L "$probe_source_binary" && -x "$probe_source_binary" ]] || {
  echo "probe binary must be an executable non-symlink file" >&2
  exit 65
}
[[ -f "$probe_database_source" && ! -L "$probe_database_source" ]] || {
  echo "admin database URL must be a non-symlink file: $probe_database_source" >&2
  echo "create it once as root (keep the URL out of shell history), then rerun the 1-iteration smoke:" >&2
  echo "  sudo /usr/bin/install -o root -g wheel -m 0600 /dev/null $probe_database_source" >&2
  echo "  sudo /usr/bin/vi $probe_database_source" >&2
  exit 65
}
[[ "$(/usr/bin/stat -f '%u:%g:%Lp' "$probe_database_source")" == "0:0:600" ]] || {
  echo "admin database URL must be root:wheel mode 0600" >&2
  exit 78
}
[[ "$(/usr/bin/stat -f '%d:%i' "$probe_database_source")" != \
   "$(/usr/bin/stat -f '%d:%i' "$secret_root/database-url")" ]] || {
  echo "probe and daemon database credentials must be distinct files" >&2
  exit 78
}
configured_peer_uid="$(/usr/bin/plutil -extract authorized_peer_uid raw "$config_root/broker.json")"
[[ "$configured_peer_uid" == "$(id -u "$supervisor_user")" ]] || {
  echo "broker is not bound to the dedicated supervisor UID" >&2
  exit 78
}
direct_response="$(
  /bin/echo '{"protocol_version":1}' |
    /usr/bin/sudo -u "$authorized_user" /usr/bin/nc -w 1 -U "$run_root/broker.sock" 2>/dev/null || true
)"
[[ -z "$direct_response" ]] || {
  echo "same-UID agent received a response from the supervisor-only broker socket" >&2
  exit 1
}

probe_root="$(/usr/bin/mktemp -d /private/tmp/hsm-vcs-adversary.XXXXXX)"
attacker_pid=""
git_probe_pid=""
jj_probe_pid=""
preopened_pid=""
cleanup() {
  status=$?
  for pid in "$attacker_pid" "$git_probe_pid" "$jj_probe_pid" "$preopened_pid"; do
    [[ -z "$pid" ]] || /bin/kill "$pid" >/dev/null 2>&1 || true
  done
  if [[ "$status" -eq 0 ]]; then
    /bin/rm -rf "$probe_root"
  else
    echo "failed VCS broker evidence preserved at $probe_root" >&2
  fi
}
trap cleanup EXIT
probe_source="$probe_root/adversary.c"
probe_binary="$probe_root/adversary"
preopened_source="$probe_root/preopened.c"
preopened_binary="$probe_root/preopened"
installed_probe="$probe_root/hsm-vcs-broker-probe"
coord_root="$probe_root/peer"

/bin/cat >"$probe_source" <<'EOF'
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#ifndef RENAME_SWAP
#define RENAME_SWAP 0x00000002
#endif
extern int renameatx_np(int, const char *, int, const char *, unsigned int);

static int denied(void) { return errno == EACCES || errno == EPERM || errno == ENOENT; }
static int authority_denied(void) { return errno == EACCES || errno == EPERM; }
static int expect_denied(int result, const char *operation, unsigned long iteration) {
    if (result == -1 && denied()) return 0;
    fprintf(stderr, "%s unexpectedly returned %d errno=%d at iteration %lu\n",
            operation, result, errno, iteration);
    return 1;
}
static int expect_authority_denied(int result, const char *operation, unsigned long iteration) {
    if (result == -1 && authority_denied()) return 0;
    fprintf(stderr, "%s unexpectedly returned %d errno=%d at iteration %lu\n",
            operation, result, errno, iteration);
    return 1;
}

int main(int argc, char **argv) {
    if (argc < 11) return 64;
    unsigned long iterations = strtoul(argv[1], NULL, 10);
    const char *vault = argv[2];
    const char *repositories = argv[3];
    const char *staging = argv[4];
    const char *published = argv[5];
    const char *executable = argv[6];
    const char *start_file = argv[7];
    const char *stop_file = argv[8];
    const char *published_barrier = argv[9];
    char displaced[4096], target_displaced[4096], poisoned[4096], linked[4096], attacker_link[4096];
    int live_published_checked = 0;
    snprintf(displaced, sizeof(displaced), "%s.attacker-swap", vault);
    snprintf(poisoned, sizeof(poisoned), "%s/attacker-symlink", vault);
    snprintf(linked, sizeof(linked), "%s/attacker-hardlink", vault);
    snprintf(attacker_link, sizeof(attacker_link), "/private/tmp/hsm-vcs-attacker-link-%d", getpid());
    time_t deadline = time(NULL) + 180;
    while (access(start_file, F_OK) != 0) usleep(1000);
    for (unsigned long i = 0; i < iterations || access(stop_file, F_OK) != 0; i++) {
        if (time(NULL) >= deadline) return 79;
        for (int target_index = 10; target_index < argc; target_index++) {
            const char *target = argv[target_index];
            snprintf(target_displaced, sizeof(target_displaced), "%s.attacker-swap", target);
            errno = 0;
            int target_renamed = rename(target, target_displaced);
            if (target_renamed == 0) {
                int restored = rename(target_displaced, target);
                fprintf(stderr, "rename-authority succeeded for %s; ABA restore=%d at iteration %lu\n",
                        target, restored, i);
                return 19;
            }
            if (!denied()) return 20;
            errno = 0;
            if (expect_denied(chmod(target, 0777), "chmod-authority", i)) return 21;
        }
        errno = 0;
        int renamed = rename(vault, displaced);
        if (renamed == 0) {
            int restored = rename(displaced, vault);
            fprintf(stderr, "rename-vault succeeded; ABA restore=%d at iteration %lu\n", restored, i);
            return 10;
        }
        if (!denied()) return 17;
        errno = 0;
        int swapped = renameatx_np(AT_FDCWD, repositories, AT_FDCWD, staging, RENAME_SWAP);
        if (swapped == 0) {
            int restored = renameatx_np(AT_FDCWD, repositories, AT_FDCWD, staging, RENAME_SWAP);
            fprintf(stderr, "rename-swap-authority succeeded; ABA restore=%d at iteration %lu\n",
                    restored, i);
            return 11;
        }
        if (!denied()) return 18;
        errno = 0;
        if (expect_denied(unlink(executable), "unlink-executable", i)) return 12;
        errno = 0;
        if (expect_denied(chmod(published, 0777), "chmod-published", i)) return 13;
        errno = 0;
        if (expect_denied(symlink(attacker_link, poisoned), "symlink-vault", i)) return 14;
        errno = 0;
        if (expect_denied(link(executable, linked), "hardlink-executable", i)) return 15;
        errno = 0;
        if (expect_denied(link(executable, attacker_link), "hardlink-export", i)) return 16;

        // ENOENT is acceptable for the free-running inventory above because a
        // staged target can legitimately not exist yet. Once the coordinator
        // has observed a published workspace at the pre_result barrier, make
        // one separate live-directory authority attempt and require EACCES or
        // EPERM; this proves the denial is authorization, not absence.
        if (!live_published_checked && access(published_barrier, F_OK) == 0) {
            errno = 0;
            if (expect_authority_denied(chmod(published, 0777),
                                        "chmod-live-published", i)) return 22;
            errno = 0;
            int renamed_live = rename(published, target_displaced);
            if (renamed_live == 0) {
                int restored = rename(target_displaced, published);
                fprintf(stderr,
                        "rename-live-published succeeded; ABA restore=%d at iteration %lu\n",
                        restored, i);
                return 23;
            }
            if (!authority_denied()) return 24;
            live_published_checked = 1;
        }
    }
    return 0;
}
EOF

/usr/bin/clang -O2 -Wall -Wextra -o "$probe_binary" "$probe_source"
/bin/cat >"$preopened_source" <<'EOF'
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <time.h>

int main(int argc, char **argv) {
    if (argc != 5) return 64;
    const char *payload_path = argv[1];
    const char *source_dir = argv[2];
    int fd = open(payload_path, O_RDWR | O_CLOEXEC);
    if (fd < 0) return 65;
    // Keep both a normal directory descriptor and an event-only descriptor
    // alive across the broker's import/publish window. The former exercises
    // descriptor-relative lookup; the latter catches code that assumes every
    // pre-opened directory is readable rather than merely watchable.
    int dir_fd = open(source_dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (dir_fd < 0) return 66;
    int event_fd = open(source_dir, O_EVTONLY | O_CLOEXEC);
    if (event_fd < 0) return 67;
    struct stat dir_stat;
    struct stat event_stat;
    if (fstat(dir_fd, &dir_stat) != 0 || fstat(event_fd, &event_stat) != 0 ||
        !S_ISDIR(dir_stat.st_mode) || !S_ISDIR(event_stat.st_mode)) return 68;
    int ready = open(argv[3], O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (ready < 0) return 69;
    close(ready);
    time_t deadline = time(NULL) + 180;
    while (access(argv[4], F_OK) != 0) {
        if (time(NULL) >= deadline) return 70;
        usleep(1000);
    }
    int dir_relative_fd = openat(dir_fd, "payload.txt", O_RDWR | O_CLOEXEC);
    if (dir_relative_fd < 0) return 71;
    const char replacement[] = "attacker mutated old source\n";
    if (pwrite(fd, replacement, sizeof(replacement) - 1, 0) < 0) return 72;
    if (fsync(fd) != 0) return 73;
    const char directory_replacement[] = "attacker mutated via directory fd\n";
    if (pwrite(dir_relative_fd, directory_replacement,
               sizeof(directory_replacement) - 1, 0) < 0) return 74;
    if (fsync(dir_relative_fd) != 0) return 75;
    close(dir_relative_fd);
    close(event_fd);
    close(dir_fd);
    close(fd);
    return 0;
}
EOF
/usr/bin/clang -O2 -Wall -Wextra -o "$preopened_binary" "$preopened_source"
/usr/sbin/chown root:wheel "$probe_binary"
/usr/sbin/chown root:wheel "$preopened_binary"
/bin/chmod 0755 "$probe_root" "$probe_binary" "$preopened_binary"
# The dedicated broker must be able to traverse to the registered content
# export. Keep the coordination directory non-listable to the broker group;
# the scoped capability fixtures below remain peer-owned mode 0400.
/usr/bin/install -d -o "$authorized_user" -g "$authorized_group" -m 0710 "$coord_root"
start_file="$coord_root/start"
stop_file="$coord_root/stop"
live_published_barrier="$coord_root/live-published.barrier"
request_git="unavailable-git"
request_jj="unavailable-jj"
workspace_git="unavailable-git"
workspace_jj="unavailable-jj"
repository_git="unavailable-git"
repository_jj="unavailable-jj"

if [[ -n "$probe_source_binary" ]]; then
  /usr/bin/install -o root -g wheel -m 0755 \
    "$probe_source_binary" "$installed_probe"
  source_root="$coord_root/source"
  /usr/bin/install -d -o "$authorized_user" -g "$authorized_group" -m 0750 "$source_root"
  git_binary="/Library/Developer/CommandLineTools/usr/bin/git"
  [[ -x "$git_binary" ]] || git_binary="/usr/bin/git"
  /usr/bin/sudo -u "$authorized_user" "$git_binary" -C "$source_root" init --quiet
  /usr/bin/sudo -u "$authorized_user" "$git_binary" -C "$source_root" \
    config user.email broker-probe@example.invalid
  /usr/bin/sudo -u "$authorized_user" "$git_binary" -C "$source_root" \
    config user.name "Broker Probe"
  /usr/bin/install -o "$authorized_user" -g "$authorized_group" -m 0640 \
    /dev/null "$source_root/payload.txt"
  /bin/echo "installed broker race probe" >"$source_root/payload.txt"
  /usr/sbin/chown "$authorized_user:$authorized_group" "$source_root/payload.txt"
  /usr/bin/sudo -u "$authorized_user" "$git_binary" -C "$source_root" \
    add -- payload.txt
  /usr/bin/sudo -u "$authorized_user" "$git_binary" -C "$source_root" \
    commit --quiet -m "installed race probe"

  broker_uid="$(id -u _hsm_vcs_broker)"
  broker_gid="$(id -g _hsm_vcs_broker)"
  authorized_gid="$(id -g "$authorized_user")"
  [[ "$broker_gid" == "$authorized_gid" ]] || {
    echo "broker and authorized export groups do not match" >&2
    exit 78
  }
  /usr/bin/sudo -u _hsm_vcs_broker /usr/bin/tar -cf /dev/null -C "$source_root" . || {
    echo "broker cannot traverse and read the complete registered content export" >&2
    exit 78
  }
  socket_path="$run_root/broker.sock"
  ready_git="$coord_root/ready.git"
  ready_jj="$coord_root/ready.jj"
  result_git="$probe_root/result.git.json"
  result_jj="$probe_root/result.jj.json"
  preopened_ready="$coord_root/preopened.ready"
  preopened_mutate="$coord_root/preopened.mutate"
  fixture_git_root="$probe_root/fixture.git.json"
  fixture_jj_root="$probe_root/fixture.jj.json"
  /usr/bin/install -o "$supervisor_user" -g "$authorized_group" -m 0600 /dev/null "$ready_git"
  /usr/bin/install -o "$supervisor_user" -g "$authorized_group" -m 0600 /dev/null "$ready_jj"
  /usr/bin/install -o root -g wheel -m 0600 /dev/null "$fixture_git_root"
  /usr/bin/install -o root -g wheel -m 0600 /dev/null "$fixture_jj_root"
  /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_COMPANY_OS_DATABASE_URL_FILE=$probe_database_source" \
    "$installed_probe" prepare "$source_root" git >"$fixture_git_root"
  /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_COMPANY_OS_DATABASE_URL_FILE=$probe_database_source" \
    "$installed_probe" prepare "$source_root" jujutsu >"$fixture_jj_root"
  request_git="$(/usr/bin/plutil -extract request.request_id raw "$fixture_git_root")"
  request_jj="$(/usr/bin/plutil -extract request.request_id raw "$fixture_jj_root")"
  workspace_git="$(/usr/bin/plutil -extract expected_workspace_slug raw "$fixture_git_root")"
  workspace_jj="$(/usr/bin/plutil -extract expected_workspace_slug raw "$fixture_jj_root")"
  repository_git="$(/usr/bin/plutil -extract expected_repository_slot raw "$fixture_git_root")"
  repository_jj="$(/usr/bin/plutil -extract expected_repository_slot raw "$fixture_jj_root")"
  /usr/bin/sudo -u "$authorized_user" "$preopened_binary" \
    "$source_root/payload.txt" "$source_root" "$preopened_ready" "$preopened_mutate" &
  preopened_pid=$!
  deadline=$((SECONDS + 30))
  while [[ ! -f "$preopened_ready" ]]; do
    if (( SECONDS >= deadline )); then
      echo "pre-opened source descriptor did not reach its barrier" >&2
      exit 75
    fi
    /bin/sleep 0.01
  done
  /bin/cat "$fixture_git_root" | /usr/bin/sudo -u "$supervisor_user" /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_VCS_BROKER_SUPERVISOR_BINARY=$supervisor_path" \
    "HSM_VCS_BROKER_PROBE_START_FILE=$start_file" \
    "HSM_VCS_BROKER_PROBE_READY_FILE=$ready_git" \
    "$installed_probe" execute "$socket_path" "$broker_uid" "$broker_gid" \
    - >"$result_git" &
  git_probe_pid=$!
  /bin/cat "$fixture_jj_root" | /usr/bin/sudo -u "$supervisor_user" /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_VCS_BROKER_SUPERVISOR_BINARY=$supervisor_path" \
    "HSM_VCS_BROKER_PROBE_START_FILE=$start_file" \
    "HSM_VCS_BROKER_PROBE_READY_FILE=$ready_jj" \
    "$installed_probe" execute "$socket_path" "$broker_uid" "$broker_gid" \
    - >"$result_jj" &
  jj_probe_pid=$!
  deadline=$((SECONDS + 30))
  while [[ ! -f "$ready_git" || ! -f "$ready_jj" ]]; do
    if (( SECONDS >= deadline )); then
      echo "real-command probes did not reach the deterministic barrier" >&2
      exit 75
    fi
    /bin/sleep 0.01
  done
fi

/usr/bin/sudo -u "$authorized_user" "$probe_binary" "$iterations" \
  "$vault_root" "$vault_root/repositories" "$vault_root/staging" \
  "$vault_root/published" "$vault_root/rewinds" "$vault_root/executables/git" \
  "$start_file" "$stop_file" "$live_published_barrier" \
  "$service_root" "$config_root" "$secret_root" "$secret_root/database-url" \
  "$run_root" "$run_root/broker.sock" "$launcher_path" "$plist_path" \
  "$vault_root/staging/stage-$request_git" \
  "$vault_root/staging/stage-$request_git/metadata" \
  "$vault_root/staging/stage-$request_git/metadata/git-index" \
  "$vault_root/staging/stage-$request_git/metadata/tmp" \
  "$vault_root/staging/stage-$request_git/worktree" \
  "$vault_root/staging/stage-$request_jj" \
  "$vault_root/staging/stage-$request_jj/metadata" \
  "$vault_root/staging/stage-$request_jj/metadata/jj-git-snapshot" \
  "$vault_root/staging/stage-$request_jj/metadata/jj-repository" \
  "$vault_root/staging/stage-$request_jj/metadata/tmp" \
  "$vault_root/staging/stage-$request_jj/worktree" \
  "$vault_root/repositories/$repository_git" \
  "$vault_root/repositories/$repository_git/.git" \
  "$vault_root/repositories/$repository_jj" \
  "$vault_root/repositories/$repository_jj/.git" \
  "$vault_root/published/.publish-$request_git" \
  "$vault_root/published/.publish-$request_jj" \
  "$vault_root/published/$workspace_git" \
  "$vault_root/published/$workspace_jj" \
  "$vault_root/executables/jj" &
attacker_pid=$!
/usr/bin/touch "$start_file"
/usr/sbin/chown "$authorized_user:$authorized_group" "$start_file"

if [[ -n "$probe_source_binary" ]]; then
  phase_count=0
  preopened_fired="false"
  for phase in admitted pre_spawn pre_publish pre_result; do
    for request in "$request_git" "$request_jj"; do
      reached="$acceptance_barrier_root/$request.$phase.reached"
      release="$acceptance_barrier_root/$request.$phase.release"
      deadline=$((SECONDS + 30))
      while [[ ! -f "$reached" ]]; do
        if (( SECONDS >= deadline )); then
          echo "broker did not reach deterministic phase $phase for $request" >&2
          exit 75
        fi
        /bin/sleep 0.01
      done
        case "$phase" in
        admitted)
          # Fire the pre-opened-source mutation while the broker is admitted
          # but before it resolves and imports the source snapshot. This is the
          # actual pre-import TOCTOU window; pre_publish is too late because
          # import and backend initialization have already completed there.
          if [[ -n "$probe_source_binary" && "$preopened_fired" != "true" ]]; then
            /usr/bin/touch "$preopened_mutate"
            /usr/sbin/chown "$authorized_user:$authorized_group" "$preopened_mutate"
            preopened_fired="true"
          fi
          ;;
        pre_spawn)
          [[ -d "$vault_root/staging/stage-$request" ]] || {
            echo "stage is absent at pre_spawn for $request" >&2
            exit 1
          }
          ;;
        pre_publish)
          [[ -d "$vault_root/staging/stage-$request/worktree" ]] || {
            echo "worktree is absent at pre_publish for $request" >&2
            exit 1
          }
          ;;
        pre_result)
          workspace="$workspace_git"
          [[ "$request" == "$request_jj" ]] && workspace="$workspace_jj"
          [[ -d "$vault_root/published/$workspace" ]] || {
            echo "publication is absent at pre_result for $request" >&2
            exit 1
          }
          # Signal the attacker only after a real published workspace exists.
          # The probe then requires EACCES/EPERM (rather than accepting ENOENT)
          # for its live-directory authority checks.
          /usr/bin/touch "$live_published_barrier"
          /usr/sbin/chown "$authorized_user:$authorized_group" "$live_published_barrier"
          ;;
      esac
      /usr/bin/touch "$release"
      phase_count=$((phase_count + 1))
    done
  done
  [[ "$phase_count" -eq 8 ]] || { echo "phase coverage count is incomplete" >&2; exit 1; }
  wait "$git_probe_pid"
  wait "$jj_probe_pid"
  /usr/bin/touch "$stop_file"
  /usr/sbin/chown "$authorized_user:$authorized_group" "$stop_file"
else
  /usr/bin/touch "$stop_file"
  /usr/sbin/chown "$authorized_user:$authorized_group" "$stop_file"
fi
wait "$attacker_pid"
attacker_pid=""
if [[ -n "$probe_source_binary" ]]; then
  git_probe_pid=""
  jj_probe_pid=""
  # Preopened mutation was already triggered at the admitted barrier, before
  # the broker resolves and imports the source snapshot.
  # If the barrier loop was skipped (no probe_source_binary race), fire it now.
  if [[ "$preopened_fired" != "true" ]]; then
    /usr/bin/touch "$preopened_mutate"
    /usr/sbin/chown "$authorized_user:$authorized_group" "$preopened_mutate"
  fi
  wait "$preopened_pid"
  preopened_pid=""
  # `plutil -lint` on macOS accepts only plist syntax and rejects valid JSON
  # with "Unexpected character {". Conversion parses JSON without mutating
  # the source; the typed probe then performs the authoritative schema check.
  /usr/bin/plutil -convert json -o /dev/null "$result_git"
  /usr/bin/plutil -convert json -o /dev/null "$result_jj"
  /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_COMPANY_OS_DATABASE_URL_FILE=$probe_database_source" \
    "$installed_probe" verify "$result_git" "$vault_root/published" git \
    "installed broker race probe"
  /usr/bin/env \
    "HSM_VCS_BROKER_PROBE_ACK=1" \
    "HSM_COMPANY_OS_DATABASE_URL_FILE=$probe_database_source" \
    "$installed_probe" verify "$result_jj" "$vault_root/published" jujutsu \
    "installed broker race probe"
fi

[[ ! -e "$vault_root/attacker-symlink" ]] || { echo "attacker symlink exists" >&2; exit 1; }
[[ ! -e "$vault_root/attacker-hardlink" ]] || { echo "attacker hardlink exists" >&2; exit 1; }
echo "VCS broker dedicated-UID adversarial matrix passed: $iterations iterations; real_git_jj=true; deterministic_phases=8; preopened_source_fd=true; preopened_directory_fd=true; preopened_event_only_directory_fd=true; dedicated_supervisor_peer=true; supervisor_binary=true; same_uid_direct_peer_rejected=true"
