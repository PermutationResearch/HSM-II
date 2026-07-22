# Company OS VCS Broker on macOS

The native Git/Jujutsu lane is fail-closed behind a dedicated-identity broker. Agent processes receive a content export and a donated response channel; they never receive a capability bearer or broker repository, Git, Jujutsu, staging, executable, or publication authority.

## Security boundary

- `hsm_vcs_broker` runs as the hidden, non-login `_hsm_vcs_broker` user.
- `hsm_vcs_broker_supervisor` runs one request at a time as the distinct hidden, non-login `_hsm_vcs_supervisor` user. Its capability-bearing request arrives only on inherited stdin, and it donates a connected response channel with `SCM_RIGHTS`.
- The broker user owns mode-0700 vault, repository, staging, publication, executable, configuration, and secret directories.
- The service identities' primary group is the authorized agent user's primary group. This permits content traversal and socket reachability only; the broker admits exactly the configured supervisor UID/GID and rejects the agent UID.
- The socket parent is mode 0710 and the socket is mode 0660. The supervisor control request contains scoped IDs and a capability hash, never filesystem paths. The donated agent channel contains only the typed response.
- Control protocol v2 is mandatory. Legacy v1 and direct-agent frames are rejected before capability authorization.
- Registered sources are imported into broker-private repositories. Git and `jj` run from digest-approved broker-private executable slots under exact-path, no-network Seatbelt profiles.
- Published roots contain content only. Poisoned `.git`, `.jj`, or nested repositories in content are not VCS authority.
- There is no direct Git/`jj` fallback. Missing broker, configuration drift, ownership drift, failed recovery, or ambiguous proof stops admission.

This boundary protects against arbitrary unsandboxed agent processes running as the authorized agent user. A same-UID helper would not provide that property.

## Build and install

Apply Company OS migrations before starting the broker, then build the dedicated binary:

```bash
CARGO_INCREMENTAL=0 bash scripts/cargo-reliable.sh run --bin hsm_company_os_migrate
CARGO_INCREMENTAL=0 bash scripts/cargo-reliable.sh build --release \
  --bin hsm_vcs_broker --bin hsm_vcs_broker_supervisor
```

Put the PostgreSQL URL alone in a temporary operator-owned mode-0600 file. Install with the agent user that is allowed to connect. Pass an approved `jj` executable when Jujutsu support is required:

```bash
sudo scripts/install-hsm-vcs-broker-macos.sh \
  target/release/hsm_vcs_broker \
  "$USER" \
  /private/path/to/database-url \
  "$(command -v jj)" \
  "/Library/Application Support/HSM/VcsBroker/run/acceptance"
```

The fifth argument enables the deterministic acceptance barriers. It must be
exactly `<service-root>/run/acceptance`; without it the daemon config records
`acceptance_barrier_root: null` and the phase-complete adversarial matrix below
fails its preflight ("not configured for deterministic acceptance barriers").
It is optional only for a filesystem-denial-only install that cannot reach P0
closure.

The installer:

1. creates or validates distinct hidden `_hsm_vcs_broker` and `_hsm_vcs_supervisor` non-login users;
2. copies the daemon, one-shot supervisor, and optional `jj` source under root-owned `/usr/local/libexec`;
3. creates broker-owned private roots under `/Library/Application Support/HSM/VcsBroker`;
4. writes a strict mode-0600 configuration containing exact UID/GID, fixed paths, and executable SHA-256 approvals;
5. installs and starts the root-owned `com.hsm.vcs-broker` LaunchDaemon.

Do not place the database URL in the plist or on the installer command line. Delete the temporary source file after separately confirming the installed secret and service startup.

## Startup and recovery

Before accepting a socket connection, the daemon takes a dedicated PostgreSQL advisory lock and enumerates only incomplete authoritative publication rows through the broker-only recovery function. The function returns immutable IDs and proof fields, never capability hashes or raw paths.

Recovery reconstructs direct-child broker paths from validated request IDs and deterministic workspace slugs. It verifies owner, group, mode, device, inode, private-tree digest, backend, commit/change identity, and predecessor identity. Provable states are advanced with append-only startup-recovery events. Ambiguous state becomes `reconciliation_required`, and the daemon refuses admission until an operator resolves it. A backlog beyond the bounded startup pass also fails closed.

## Operator checks

```bash
sudo launchctl print system/com.hsm.vcs-broker
sudo ls -lde "/Library/Application Support/HSM/VcsBroker"
sudo ls -lde "/Library/Application Support/HSM/VcsBroker"/{config,secrets,vault,run}
```

Expected invariants:

- daemon effective user is `_hsm_vcs_broker`; the configured control peer is `_hsm_vcs_supervisor`; both have `/usr/bin/false` shells and distinct UIDs from the agent;
- config and database secret are mode 0600;
- vault and all authority children are mode 0700;
- rewind artifacts live only under the broker-owned `vault/rewinds` child and
  are addressed by opaque snapshot IDs; callers never submit snapshot paths;
- service root and socket parent are mode 0710;
- socket is mode 0660 and owned by the broker UID plus authorized peer group;
- launchd stdout/stderr are `/dev/null`; there is no service-writable log file
  that an agent or compromised broker can replace, truncate, or forge;
- authoritative operation diagnostics remain the immutable broker publication
  and reconciliation ledger plus `launchctl` service state;
- daemon exits instead of serving when recovery, ownership, permissions, peer checks, executable identity, capability checks, or database access fail.

## Installed adversarial gate

First create the separate root-owned admin-URL file the matrix requires. It is a
distinct credential from the daemon's own `secrets/database-url`, must be a
non-symlink `root:wheel` mode-0600 regular file, and must connect as a role that
can `SET LOCAL ROLE hsm_admin`. Writing it through a root editor keeps the URL
out of shell history:

```bash
sudo /usr/bin/install -o root -g wheel -m 0600 /dev/null /var/root/hsm-vcs-broker-admin-url
sudo /usr/bin/vi /var/root/hsm-vcs-broker-admin-url   # paste the admin DB URL on one line, save
```

Then build the opt-in socket probe and run the installed-identity matrix as root.
Run each command on its own line — do not paste the multi-line `\`-continued form,
because a terminal that does not preserve the continuations splits `sudo`/`bash`
into separate broken tokens and echoes the `Password:` prompt as a command:

```bash
CARGO_INCREMENTAL=0 bash scripts/cargo-reliable.sh build --bin hsm_vcs_broker_probe
sudo scripts/hsm-vcs-broker-adversarial-macos.sh "$USER" 1 target/debug/hsm_vcs_broker_probe /var/root/hsm-vcs-broker-admin-url
sudo scripts/hsm-vcs-broker-adversarial-macos.sh "$USER" 10000 target/debug/hsm_vcs_broker_probe /var/root/hsm-vcs-broker-admin-url
```

Run the `1`-iteration smoke first, then the `10000` matrix. `admin database URL
must be a non-symlink file` means the fourth argument path is missing, a symlink,
or was never created by the step above.

The harness creates a temporary local Git source. Root uses a separate mode-0600 admin credential to prepare two short-lived exact-scope fixtures and streams each fixture only to a process running as `_hsm_vcs_supervisor`; the agent UID receives neither the bearer nor a database credential. Git and Jujutsu requests then wait at deterministic broker phases while the agent UID concurrently attempts rename, `RENAME_SWAP`, unlink, chmod, symlink, hardlink, and direct legacy-socket access. After both requests complete, the root-owned verifier requires exact backend identity, published payload, repository slot, content/VCS evidence, and a matching immutable `completed` ledger row. Cleanup removes the complete test root.

Running the harness without the optional probe binary verifies only dedicated-UID filesystem denial; that narrower run is insufficient for P0 closure.

## Closure status

The daemon, recovery ledger, binary, and installer are necessary but do not by themselves close `hsm-e3q`. Closure still requires the full real Git/`jj` adversarial matrix, high-iteration deterministic races, broad regression, hygiene gates, and a fresh independent security approval against the current tree.
