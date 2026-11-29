# Linux workspace pilot package 0

Package 0 provides a read-only preflight and a disposable Docker/Squid network
lab. It does not enable networked agent execution or alter the existing secured
profile. The implementation plan is
[`docs/plans/2026-11-27-linux-workspace-security-pilot.md`](../../docs/plans/2026-11-27-linux-workspace-security-pilot.md).

Tracking: epic `hsm-linux-workspace-security-pilot-1aqy`, package 0
`hsm-linux-workspace-security-pilot-1aqy.1`. Packages 1 through 5 are sequentially
dependent on the preceding package. Package 0 remains open until its Linux
acceptance gate is evidenced.

## Local validation

From the repository root:

```sh
python3 -m unittest discover -s scripts/linux-workspace-pilot -p 'test_*.py' -v
python3 scripts/linux-workspace-pilot/mutation_check.py --out /absolute/new/mutation-report.json
bash scripts/linux-workspace-pilot/preflight.sh --out /absolute/new/preflight.json
```

The first command tests report decisions and safety checks, not Linux packet
filtering. DNS tests open UDP/TCP sockets on ephemeral loopback ports and use no
external resolver. The mutation checker uses an isolated source copy, observes failing
assertions with checks removed, restores the copy, and reruns the tests. It
never patches this shared checkout.

Replay definitions also live in `tests/mutations/linux-pilot-native-host/` and
`tests/mutations/linux-pilot-network-verdict/`, with DNS checks in
`tests/mutations/linux-pilot-dns-peer/` and `tests/mutations/linux-pilot-dns-rebind/`.
The local checker applies these
same patches in its isolated copy. Once the implementation is committed, the
repository's standard `scripts/regression-mutation-check.sh` can replay them on
a clean checkout; that shared-tree runner has not been run against uncommitted
pilot files.

Preflight exits 0 for `environment_ready`, 2 for `blocked`, and 1 for invalid
input/report paths. Every report retains `package_0_gate: pending`; environment
readiness alone never proves task completion or security enforcement. Output
files are created privately with mode 0600 and never overwritten. Parent
directories must already exist.

## Select and record the Linux baseline

Use a dedicated Ubuntu 24.04 x86_64 VM. The local Mac and its Docker client
cannot provide native Linux evidence. This tooling never provisions or connects
to a VM, restarts Docker, installs packages, or downloads container images.

Copy `infrastructure/linux-workspace-pilot/manifest.json` into protected evidence
storage outside disposable checkouts. Its null values deliberately prevent a
readiness pass. Fill these from reviewed artifacts and the selected host:

- `runtime.revision`: full Git revision for the selected source baseline.
- `runtime.sha256`: SHA-256 of the exact native runtime binary, not its filename.
- `probe_image.reference`: preloaded Python 3 image reference pinned by digest.
  `probe_image.id`: the corresponding local image ID, including `sha256:`.
- `versions.docker`: exact `docker --host unix:///var/run/docker.sock version
  --format '{{.Server.Version}}'` output.
- `versions.squid` and `versions.tetragon`: first successful stdout line of
  `squid -v` and `tetragon --version`, respectively.
- `loopback_ports`: the actual approved API, Console, Postgres, and credential
  gateway ports. Missing listeners and wildcard/public bindings both block.

Run from a checkout of that baseline, against the selected binary:

```sh
sudo bash scripts/linux-workspace-pilot/preflight.sh \
  --manifest /absolute/evidence/manifest.json \
  --runtime /absolute/reviewed/hsm_console \
  --out /absolute/evidence/preflight-before.json
```

Preflight records the actual kernel, BTF availability, free disk, selected
versions, live Docker chain/backend evidence, listeners, Git revision and dirty
paths, manifest digest, and runtime hash. Docker probes always target the local
Unix socket, regardless of the caller's Docker context. Commands are read-only;
raw daemon environments, remotes, credential files, and stderr are not exported.
The version/hash match records artifact identity; it does not assert a human
review occurred. Review and retain that provenance before running agent tasks.

## Run the disposable network lab on Linux

The lab requires root and native `docker`, `squid`, `iptables`, `ip6tables`,
`nft`, `ip`, and Python 3. Docker and Squid must match the pinned manifest. The
image must already exist locally; every container launch uses `--pull=never`.

The lab refuses any existing Docker containers, including stopped containers,
non-default networks, nontrivial `DOCKER-USER` policy, and Docker-native nftables
tables. This is intentionally incompatible with a running Company OS stack:
perform network feasibility first on the empty dedicated VM, clean up, then
install the baseline stack. Never delete existing workloads to get past refusal.

```sh
sudo python3 scripts/linux-workspace-pilot/network_proof.py \
  --disposable-host \
  --manifest /absolute/evidence/manifest.json \
  --out /absolute/evidence/network-before.json
```

`--disposable-host` is an operator assertion that this VM is dedicated to the
lab. It does not bypass the daemon checks. The lab creates uniquely named
containers and networks using fixture subnets `198.18.241.0/24`,
`172.30.241.0/24`, `10.241.0.0/24`, `fd41:241::/64`, `fd42:241::/64`, and
`fd43:241::/64`; these ranges must be
unused. It starts its own foreground Squid process with an ephemeral synthetic
credential. No existing service is restarted or reconfigured.

Temporary firewall rules match only the owned workspace bridge. The unguarded
phase permits that bridge's forwarding so it can demonstrate real IPv4/IPv6
fixture reachability; the guarded phase inserts drop rules before those control
rules. The route, interface, and target remain identical between paired probes.
It also tests a second host listener, Docker embedded DNS, successful CONNECT,
bad credentials, an unapproved hostname, a private target, a literal-IP target,
and an unauthorized port. The allowed CONNECT must carry the fixture response,
not merely return HTTP 200. ECONNREFUSED, malformed responses, proxy 503, and
failed positive controls cannot count as a successful denial.

The lab owns an authoritative UDP/TCP DNS server on the workspace bridge. It
has no recursive forwarding and serves only the fixture's `.example.test`
names. Both Squid and Docker's embedded resolver use this server. The guarded
DNS probe uses a fresh name to avoid mistaking a cached response for forwarded
traffic; the authority is also exercised by successful proxy requests.

DNS policy cases include public/private A answers in both orders, a public A
with a private AAAA answer, a hostname returning public on its first A lookup
and private on subsequent A lookups, and a hostname explicitly switched to
private after a successful public tunnel. One-second answer TTLs and bounded
Squid cache TTLs let the expiry case demand an observed fresh private answer.
The second-lookup race may safely retain the original public address or refuse;
it must never connect to the private address.

The private IPv4 and IPv6 endpoints are live containers, verified before the
guard. Fixture servers count accepted TCP connections, including connections
closed before an HTTP request. Reports contain the actual DNS answer sequence,
public/private response markers, expiry attempts, and before/after private
connection counts. A 403 is insufficient if the private endpoint accepted a
connection, or if the resolver never received the required mixed/rebound data.
These are runnable Squid/Linux proof cases; local socket tests validate the
fixtures and report judge, not Squid's enforcement of those cases.

Cleanup terminates its Squid process and removes only recorded owned rules,
containers, and networks. Any cleanup error prevents a pass and is retained in
the report; inspect the dedicated VM before trying another run. Do not reuse
this lab setup as the production firewall installer.

After the first successful lab, perform an operator-controlled Docker restart
on that same dedicated empty VM, then run:

```sh
sudo python3 scripts/linux-workspace-pilot/network_proof.py \
  --disposable-host \
  --manifest /absolute/evidence/manifest.json \
  --after-restart /absolute/evidence/network-before.json \
  --out /absolute/evidence/network-after.json
```

This requires a previous passing report with the same manifest/harness source
digests and a changed
daemon process/boot identity. It proves repeatability after restart, not
continuous enforcement through an active Docker restart. Package 2 must prove
that lifecycle property with admission and quarantine in place.

## Remaining package 0 acceptance evidence

Even `lab_passed` is only a feasibility result. The following remain required:

1. Native Linux preflight, network lab, and after-restart evidence on the selected
   artifact/host combination. No such Linux run has occurred in this change.
2. An existing native Company OS task completes on the reviewed baseline with
   server-recorded task/run/tool evidence before any pilot permissions change.
3. An approved existing staged shell build runs without networking; its staged
   writes leave the real workspace unchanged. Retain the real runtime receipts.
   The network lab invokes Docker directly and is not evidence for this wiring.
4. Execute the implemented mixed-DNS/rebinding cases through real Squid on
   Linux, proving the actual connected address is policy-checked. Fixture and
   judge tests on this Mac cannot establish that runtime property.
5. Select and review the version/runtime/image pins. No digest is fabricated in
   the checked-in manifest, and an unconfigured manifest cannot pass preflight.

The current lab uses a synthetic plaintext payload over CONNECT and a special
benchmark-address fixture exception. It does not establish HTTPS inspection,
public internet policy, production Squid identity integration, Tetragon event
coverage, native-task correctness, or the full package 0 gate. Missing DNS
control reachability is a blocked proof, not permission to drop that check.

## Beads local evidence and pending Linux gate

The scoped `linux-workspace-pilot-package0` label requires
`package0_local_checks`, `bv_drift`, and `package0_linux_acceptance` for closure
from either `open` or `in_progress`. The policy adds requirements for this pilot;
it does not remove existing gates. Record local evidence with the exact target:

```sh
node scripts/beads-verification-gates.mjs record hsm-linux-workspace-security-pilot-1aqy.1 \
  --gate package0_local_checks --status pass --provider local-package0 \
  --evidence /absolute/evidence/local-checks.json --to closed
node scripts/beads-verification-gates.mjs drift hsm-linux-workspace-security-pilot-1aqy.1 --to closed
br gate list hsm-linux-workspace-security-pilot-1aqy.1 --json --no-auto-import --no-auto-flush
```

No Linux acceptance result is recorded until its real runtime checks pass.
Local evidence cannot satisfy that missing gate. The recording helper now
surfaces structured Beads validation errors rather than hiding them behind
SQLite warnings. The old failure was a missing matching workflow rule, not a
successful gate write or evidence that SQLite durability failed.

Reference behavior was checked against official
[Docker firewall documentation](https://docs.docker.com/engine/network/packet-filtering-firewalls/),
[Docker backend documentation](https://docs.docker.com/engine/network/firewall-nftables/),
and [Squid access controls](https://www.squid-cache.org/Doc/config/http_access/).
