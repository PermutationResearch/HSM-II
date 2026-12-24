# vibemon vs microvm (Blood port): feature checklist

- vibemon paths are relative to `~/hsm-stack/vibemon`; evidence paths to `tools/microvm`.
- **Size** = effort to port: S <500, M 500–2,000, L >2,000 vibemon lines. Line figures are rough, from whole-file `wc -l`; files are shared between rows, so do not add them up.
- **Mac?**: `Mac` = possible on one Mac with Apple's Virtualization framework (VZ); `Mac*` = possible but differently or with a limit stated; `Linux` = needs Linux/KVM host; `multi` = only useful across machines; `cloud` = needs an outside service. "Mac" claims about VZ APIs that microvm does not call yet are from general knowledge, untested.
- HTTP endpoint rows are `no` when no such endpoint exists, even if the CLI has the underlying action (noted). microvm has no server at all.
- Method: read docs, routes and port source; nothing built or run.
- Totals: 246 rows, yes 17 / partly 17 / no 212. Capability rows (129): 17 / 17 / 95. HTTP endpoint and drop-in rows (117): all no.

## Machine lifecycle

| feature                               | what it does (vibemon source)                                                               | in Blood | evidence                                                                               | size (lines) | Mac?                                               |
| ------------------------------------- | ------------------------------------------------------------------------------------------- | -------- | -------------------------------------------------------------------------------------- | ------------ | -------------------------------------------------- |
| Create machine                        | Fork a sandbox from a template snapshot (`node/src/sandbox/mod.rs`)                         | yes      | main.blood:41, stay.blood:64                                                           | M (~1.5k)    | Mac                                                |
| One-shot run                          | Cold boot, run, discard; VMM `--agent-exec` (`vmm/src/config.rs`)                           | yes      | main.blood:22,167-206                                                                  | S            | Mac                                                |
| Kill                                  | Destroy running or paused sandbox (`driver/src/lifecycle.rs`)                               | yes      | stay.blood:145                                                                         | S            | Mac                                                |
| Memory pause                          | Save RAM+disk to disk, free memory (`node/src/sandbox/mod.rs`)                              | yes      | stay.blood:132, native/vm.m:193                                                        | M            | Mac* (state opens only on the saving Mac)          |
| Resume                                | Restore paused sandbox (`node/src/sandbox/mod.rs`)                                          | yes      | stay.blood:107-116, native/vm.m:183                                                    | M            | Mac                                                |
| Filesystem-only pause / reboot resume | Keep disk, drop RAM, cold boot later (`docs/src/concepts/sandboxes.md`)                     | no       | —                                                                                      | M (~300)     | Mac                                                |
| Fresh entropy, clock after restore    | Reseed guest RNG, set time (`agent/src/entropy.rs`)                                         | yes      | native/guest.c:158-168, stay.blood:267-272                                             | S            | Mac                                                |
| Timeouts / max lifetime               | Per-sandbox deadline, extend, refresh (`driver/src/lifecycle/background.rs`)                | partly   | main.blood:34,62 (per command only; a kept machine never expires)                      | S (~300)     | Mac                                                |
| Auto-pause on timeout                 | Pause instead of kill (`driver/src/lifecycle/background.rs`)                                | no       | —                                                                                      | S            | Mac                                                |
| Auto-resume                           | Wake on traffic or connect (`driver/src/ingress/hold.rs`)                                   | partly   | stay.blood:107-114 (`exec` only)                                                       | S (~170)     | Mac                                                |
| Fork running machine (N children)     | One snapshot, 1–100 copies (`driver/src/api/sandboxes.rs`)                                  | partly   | stay.blood:138,182 (snapshot then `start --from`, one at a time)                       | M            | Mac                                                |
| Copy-on-write RAM forks               | Children share template pages, delta pause (`vmm/src/memory.rs`, `vmm/src/snapshot/mod.rs`) | no       | — (VZ loads the whole state file)                                                      | L (~3k)      | Linux / own VMM; not with VZ                       |
| Metadata and env vars on a machine    | Tags, envs at create (`driver/src/api/sandboxes/dto.rs`)                                    | no       | —                                                                                      | S            | Mac                                                |
| Per-machine CPU/memory                | vCPUs and RAM size (`driver/src/builds/start.rs`)                                           | yes      | main.blood:30-32,51-53                                                                 | S            | Mac                                                |
| Disk size limit                       | Sized sparse rootfs (`node/src/build/pipeline.rs`)                                          | no       | — (image as supplied)                                                                  | S            | Mac                                                |
| Idempotent create                     | `Idempotency-Key` (`driver/src/api/sandboxes.rs`)                                           | no       | —                                                                                      | S            | Mac                                                |
| List and state filter                 | running/paused, metadata filter, pagination (`driver/src/api/sandboxes/listing.rs`)         | partly   | stay.blood:159-179 (no filters)                                                        | S (~250)     | Mac                                                |
| Survive server restart                | Adopt surviving VMMs (`node/src/sandbox/mod.rs`)                                            | partly   | stay.blood:81-103 (detached keeper per machine; unpaused machines lost on Mac restart) | S            | Mac                                                |
| Idle-memory reclaim                   | zram pager, resident target (`vmm/src/pager.rs`, `--mem-target-mib`)                        | no       | —                                                                                      | L (~1.5k)    | Linux / own VMM; VZ balloon is a weaker substitute |
| KSM / hugepages                       | Page dedup, huge-page forks (`vmm/src/os/hugemem.rs`)                                       | no       | —                                                                                      | M            | Linux                                              |

## Exec, files, PTY

| feature                                 | what it does (vibemon source)                                               | in Blood | evidence                                                            | size     | Mac? |
| --------------------------------------- | --------------------------------------------------------------------------- | -------- | ------------------------------------------------------------------- | -------- | ---- |
| Exec, separate stdout/stderr, exit code | (`agent/src/envd/process.rs`, `agent/src/main.rs`)                          | yes      | stay.blood:190-223, native/guest.c:110-134                          | M        | Mac  |
| Command timeout and cancel              | Kill on deadline or disconnect (`agent/src/envd/process.rs`)                | yes      | stay.blood:199-206,302-305                                          | S        | Mac  |
| Concurrent processes                    | Many at once, registry by pid/tag (`agent/src/envd/process.rs`, 968)        | no       | stay.blood:311 refuses a second                                     | M (~1k)  | Mac  |
| Background process + reattach           | Start, disconnect, Connect later (`agent/src/envd/server.rs`)               | partly   | native/guest.c:126-127 (left running; no reattach, no later output) | S        | Mac  |
| List processes / send signal            | (`agent/src/envd/server.rs:673-711`)                                        | no       | —                                                                   | S        | Mac  |
| Stdin streaming / close                 | (`agent/src/envd/server.rs:689,711`)                                        | no       | native/guest.c:171-180 (host input only means stop)                 | S        | Mac  |
| PTY / interactive shell, resize, attach | (`agent/src/proto.rs:131-143`)                                              | no       | —                                                                   | M (~800) | Mac  |
| Env, cwd, user per command              | (`agent/src/envd/users.rs`, `paths.rs`)                                     | no       | native/guest.c:48,56 fixed env, `/work`, host uid                   | S (~300) | Mac  |
| Root / sudo in guest                    | Default user with sudo (`node/src/build/provision.rs`)                      | no       | native/guest.c:56 always drops to user                              | S        | Mac  |
| File read/write API                     | Upload, download, multipart, gzip, compose (`agent/src/envd/files.rs`, 887) | no       | — (only the shared folder)                                          | M        | Mac  |
| Filesystem ops API                      | stat, list, mkdir, move, remove (`agent/src/envd/filesystem.rs`)            | no       | —                                                                   | S (~300) | Mac  |
| Directory watch                         | inotify streams and pollers (`agent/src/envd/watch.rs`)                     | no       | —                                                                   | M (~500) | Mac  |
| Signed file URLs                        | Token-signed download/upload (`agent/src/envd/auth.rs`)                     | no       | —                                                                   | S        | Mac  |
| Host folder shared into guest           | virtio-fs `--fs-dir`/`--volume` (`vmm/src/virtio/fs.rs`)                    | partly   | native/vm.m:64-66, main.blood:23-26 (one folder, fixed at `/work`)  | S in VZ  | Mac  |
| Output limit / backpressure             | Window flow control (`node/src/gc4/stream.rs`)                              | partly   | main.blood:83 (8 MiB cap on `run`); `exec` streams                  | S        | Mac  |

## Networking and ports

| feature                             | what it does (vibemon source)                                                          | in Blood | evidence                              | size          | Mac?                                                            |
| ----------------------------------- | -------------------------------------------------------------------------------------- | -------- | ------------------------------------- | ------------- | --------------------------------------------------------------- |
| Guest internet (NAT)                | User-mode NAT on Mac, TAP+NAT on Linux (`vmm/src/virtio/net/user.rs`, `node/src/net/`) | no       | native/vm.m:1-3 no network device     | S with VZ NAT | Mac                                                             |
| No-network mode                     | `allowInternetAccess=false` (`node/src/egress/policy.rs`)                              | yes      | native/vm.m (no NIC); cli.test.mjs:94 | S             | Mac                                                             |
| Reach guest ports from host         | Tunnels over agent channel, no inbound NAT (`agent/src/tunnel.rs`, `tcp_connect`)      | no       | —                                     | M (~600)      | Mac (virtio socket)                                             |
| Ingress URL routing                 | `<port>-<id>.<domain>` or headers (`driver/src/ingress/`)                              | no       | —                                     | M (~1.6k)     | Mac                                                             |
| TLS + h2 listener                   | Wildcard cert (`driver/src/ingress/listener.rs`)                                       | no       | —                                     | S             | Mac                                                             |
| WebSocket passthrough               | (`driver/src/ingress/proxy.rs`)                                                        | no       | —                                     | S             | Mac                                                             |
| Traffic access token                | Private ports (`driver/src/ingress/policy.rs`)                                         | no       | —                                     | S             | Mac                                                             |
| Host masking / HTTPS upstream ports | `maskRequestHost`, `httpsPorts` (`driver/src/ingress/target.rs`)                       | no       | —                                     | S             | Mac                                                             |
| Egress CIDR allow/deny              | Packet filter (`vmm/src/virtio/net/user/filter.rs`, 884)                               | no       | —                                     | M             | Mac* (needs own user-space net stack behind VZ file-handle NIC) |
| Egress domain allow                 | DNS-learned or SNI/Host match (`node/src/egress/sniff.rs`)                             | no       | —                                     | M             | Mac* (same)                                                     |
| Always-denied private ranges        | Protect host and LAN (`node/src/egress/policy.rs`)                                     | no       | — (moot without NIC)                  | S             | Mac*                                                            |
| HTTPS header rules (MITM)           | Inject headers via node CA (`node/src/egress/mitm.rs`)                                 | no       | —                                     | M (~450)      | Linux in vibemon; Mac* possible                                 |
| SOCKS5 egress proxy                 | (`node/src/egress/socks.rs`)                                                           | no       | —                                     | S             | Linux in vibemon; Mac* possible                                 |
| Live policy update                  | `set_net_policy`, iptables swap (`node/src/egress/vmm_control.rs`)                     | no       | —                                     | S             | Mac*                                                            |
| Linux TAP pool, conntrack           | (`node/src/egress/linux.rs`, `node/src/net/conntrack.rs`)                              | no       | —                                     | L (~2k)       | Linux                                                           |

## Templates

| feature                                 | what it does (vibemon source)                                                  | in Blood | evidence                                                            | size               | Mac?                              |
| --------------------------------------- | ------------------------------------------------------------------------------ | -------- | ------------------------------------------------------------------- | ------------------ | --------------------------------- |
| Bring a disk image                      | Raw ext4 rootfs (`--rootfs`, `vmm/src/virtio/block.rs`)                        | yes      | main.blood:28, native/vm.m:67-71, native/guest.c:200-207            | S                  | Mac                               |
| Writable persistent disk                | CoW block overlay over base (`vmm/src/disk_overlay.rs`, 1063)                  | partly   | native/vm.m:68 read-only; native/guest.c:203-205 tmpfs upper in RAM | S with APFS clone  | Mac                               |
| Snapshot as template                    | Running state → named template (`driver/src/builds/snapshots.rs`)              | yes      | stay.blood:138,182; main.blood:36                                   | S                  | Mac* (not portable to other Macs) |
| OCI image pull                          | Own registry client, layer cache (`node/src/oci/`, ~2.1k)                      | no       | —                                                                   | L                  | Mac                               |
| Registry auth (basic, ECR, GCR), mirror | (`node/src/oci/auth.rs`)                                                       | no       | —                                                                   | S (~400)           | Mac / cloud for ECR, GCR          |
| Unpack layers in guest                  | ext4 built inside a VM (`agent/src/unpack.rs`)                                 | no       | —                                                                   | M (~700)           | Mac                               |
| Provisioning (distro init, user, envd)  | systemd/OpenRC setup (`node/src/build/provision.rs`, `agent/src/provision.rs`) | no       | —                                                                   | M (~1.1k)          | Mac                               |
| Build steps RUN/COPY/ENV/WORKDIR/USER   | (`node/src/build/steps.rs`, `pipeline.rs`)                                     | no       | —                                                                   | L (~2.1k)          | Mac                               |
| Dockerfile builds                       | Via `e2b template create` (`docs/src/concepts/templates.md`)                   | no       | —                                                                   | S once steps exist | Mac                               |
| Step cache                              | Chained layer keys, LRU (`node/src/build/cache.rs`)                            | no       | —                                                                   | M (~660)           | Mac                               |
| Start and ready commands                | Snapshot with service already up (`node/src/build/pipeline.rs`)                | partly   | stay.blood:138 (by hand: exec, then snapshot; no ready probe)       | S                  | Mac                               |
| Names, aliases, tags                    | (`driver/src/builds/names.rs`, `driver/src/store/templates.rs`)                | partly   | stay.blood:33-41 (plain snapshot names)                             | M                  | Mac                               |
| Public templates / system bare aliases  | Cross-team sharing (`driver/src/store/templates.rs`)                           | no       | —                                                                   | S                  | multi-user                        |
| Template deletion + artifact GC         | (`driver/src/builds/artifacts.rs`, `node/src/artifacts/`)                      | partly   | stay.blood:152 (`forget`, no GC or in-use check)                    | S                  | Mac                               |
| Concurrent builds, build logs           | (`driver/src/builds/supervisor.rs`, `node/src/build/log.rs`)                   | no       | —                                                                   | M                  | Mac                               |
| Default template `base`                 | (`templates/base/template.py`)                                                 | no       | —                                                                   | S                  | Mac                               |
| Template `code-interpreter-v1`          | Jupyter kernels (`templates/code-interpreter/`)                                | no       | —                                                                   | M                  | Mac                               |
| Template `desktop`                      | noVNC desktop (`templates/desktop/`)                                           | no       | —                                                                   | M                  | Mac                               |
| Template `mcp-gateway`                  | Docker + MCP gateway on :50005 (`templates/mcp-gateway/`)                      | no       | —                                                                   | M                  | Mac                               |
| Template `cuda`                         | CUDA runtime (`templates/cuda/`)                                               | no       | —                                                                   | S                  | Linux + NVIDIA                    |
| Template `ubuntu-systemd`               | Reference image (`templates/ubuntu-systemd/`)                                  | no       | —                                                                   | S                  | Mac                               |

## Snapshots and volumes

| feature                                             | what it does (vibemon source)                                         | in Blood | evidence                                             | size        | Mac?                                                           |
| --------------------------------------------------- | --------------------------------------------------------------------- | -------- | ---------------------------------------------------- | ----------- | -------------------------------------------------------------- |
| Full snapshot of running machine                    | Keeps running afterwards (`vmm/src/snapshot/mod.rs`, 2724)            | yes      | stay.blood:355-373, native/vm.m:193-205              | done via VZ | Mac                                                            |
| Disk-only snapshot                                  | `memory:false` (`vmm/src/disk_snapshot.rs`)                           | no       | —                                                    | S           | Mac                                                            |
| Snapshot delete                                     | (`driver/src/api/templates.rs`)                                       | yes      | stay.blood:152                                       | S           | Mac                                                            |
| Volumes (named, persistent)                         | Host directory mounted by many sandboxes (`node/src/volumes.rs`, 731) | partly   | main.blood:24 (one `--dir` folder; no named volumes) | M           | Mac                                                            |
| Multiple volume mounts at chosen paths              | virtio-fs tags (`vmm/src/virtio/fs.rs`)                               | no       | native/vm.m:64 one tag                               | S in VZ     | Mac                                                            |
| Bucket mounts `vmonS3Mounts` (ro/overlay/writeback) | Host proxy, credentials stay on host (`node/src/s3fs/`, ~3.3k)        | no       | —                                                    | L           | Mac + cloud; VZ has no custom FS backend, so guest FUSE or NFS |
| Object-store volumes                                | Volume = S3 prefix (`cloud/src/s3.rs`)                                | no       | —                                                    | L           | cloud                                                          |
| Published templates in object store                 | (`node/src/artifacts/published.rs`)                                   | no       | —                                                    | S           | cloud                                                          |
| Portable paused sandboxes                           | Upload pause, resume elsewhere (`node/src/paused_store.rs`)           | no       | —                                                    | M           | multi + cloud; VZ memory state cannot move                     |
| Lazy resume (disk and RAM on demand)                | (`node/src/lazy_resume.rs`, `vmm/src/virtio/block_remote.rs`)         | no       | —                                                    | L (~2.3k)   | multi; disk via VZ NBD Mac*, RAM paging Linux                  |

## Auth, teams, operations

| feature                                                       | what it does (vibemon source)                                                | in Blood | evidence                                                          | size      | Mac?                               |
| ------------------------------------------------------------- | ---------------------------------------------------------------------------- | -------- | ----------------------------------------------------------------- | --------- | ---------------------------------- |
| Team API keys                                                 | `X-API-Key: e2b_…` (`driver/src/auth.rs`, `store/keys.rs`)                   | no       | —                                                                 | M (~800)  | Mac                                |
| Users, CLI login, JWT + refresh                               | (`driver/src/api/login.rs`, `store/users.rs`)                                | no       | —                                                                 | S (~400)  | Mac                                |
| Admin token                                                   | `X-Admin-Token` (`driver/src/auth.rs`)                                       | no       | —                                                                 | S         | Mac                                |
| envd access token                                             | Per-sandbox auth (`agent/src/envd/auth.rs`)                                  | no       | — (socket in an owner-only folder)                                | S         | Mac                                |
| Sandbox self-keepalive                                        | Guest extends its own lifetime (`driver/src/auth.rs`)                        | no       | —                                                                 | S         | Mac                                |
| Volume tokens                                                 | Per-volume JWT (`driver/src/api/volumes.rs`)                                 | no       | —                                                                 | S         | Mac                                |
| Teams, limits, blocking                                       | (`driver/src/store/teams.rs`, `lifecycle/limits.rs`)                         | no       | —                                                                 | M (~800)  | Mac (little use for one developer) |
| Encrypted stored data / team secrets                          | AES-GCM under cluster secret (`driver/src/crypto.rs`, `store/secrets.rs`)    | no       | — (saved state is plain files, owner-only)                        | M         | Mac                                |
| `vmon admin` create/list/delete-team                          | (`src/admin.rs`)                                                             | no       | —                                                                 | S         | Mac                                |
| `vmon admin` create-api-key / create-user / add-member        | (`src/admin.rs`)                                                             | no       | —                                                                 | S         | Mac                                |
| `vmon admin` set-limits/block/unblock/set-system/unset-system | (`src/admin.rs`)                                                             | no       | —                                                                 | S         | Mac                                |
| Logs per sandbox                                              | Console + agent, searchable, kept 7 days (`node/src/logs.rs`)                | no       | native/vm.m:160 console to /dev/null                              | S (~250)  | Mac                                |
| Metrics per sandbox                                           | CPU/mem samples (`node/src/metrics.rs`, `agent/src/envd/metrics.rs`)         | no       | —                                                                 | S (~330)  | Mac                                |
| Lifecycle events                                              | Kept 30 days (`driver/src/store/events.rs`)                                  | no       | —                                                                 | M (~520)  | Mac                                |
| Webhooks                                                      | Signed delivery with retries (`driver/src/webhooks.rs`, `store/webhooks.rs`) | no       | —                                                                 | M (~1.1k) | Mac                                |
| Serve config: flags and `VMON_*` env                          | roles, listeners, TLS, assets, capacity (`src/serve.rs`)                     | partly   | stay.blood:28 `MICROVM_HOME`, main.blood:119-124 `MICROVM_KERNEL` | S         | Mac                                |
| Machine-readable CLI output                                   | (`src/admin.rs` prints tab lines)                                            | yes      | main.blood:77,160-166 `list --json`                               | S         | Mac                                |

## E2B control-plane API (all need the server; upstream `spec/e2b/`)

Source files: `driver/src/api/*.rs`. Size is the handler only, assuming a server and store exist.

| endpoint                                    | what it does (source)                                     | in Blood | evidence / CLI equivalent       | size     | Mac?  |
| ------------------------------------------- | --------------------------------------------------------- | -------- | ------------------------------- | -------- | ----- |
| E2B SDK/CLI drop-in                         | Official SDKs run unmodified (`e2e/`, `spec/e2b/`)        | no       | README.md "Not carried over"    | L (>15k) | Mac   |
| GET /health                                 | liveness (`driver/src/api/mod.rs`)                        | no       | —                               | S        | Mac   |
| GET /teams                                  | teams + API key (`api/teams.rs`)                          | no       | —                               | S        | Mac   |
| GET /teams/{id}/metrics                     | team aggregates (`api/teams.rs`)                          | no       | —                               | S        | Mac   |
| GET /teams/{id}/metrics/max                 | max over window (`api/teams.rs`)                          | no       | —                               | S        | Mac   |
| GET /sandboxes                              | v1 list (`api/sandboxes.rs`)                              | no       | CLI `list`                      | S        | Mac   |
| POST /sandboxes                             | v1 create (`api/sandboxes.rs`)                            | no       | CLI `start`                     | M        | Mac   |
| POST /v2/sandboxes                          | create (`api/sandboxes.rs`)                               | no       | CLI `start`                     | M        | Mac   |
| GET /v2/sandboxes                           | list with filters (`api/sandboxes/listing.rs`)            | no       | CLI `list`                      | S        | Mac   |
| GET /sandboxes/metrics                      | batch latest (`api/sandboxes.rs`)                         | no       | —                               | S        | Mac   |
| GET /sandboxes/{id}                         | detail (`api/sandboxes.rs`)                               | no       | —                               | S        | Mac   |
| DELETE /sandboxes/{id}                      | kill (`api/sandboxes.rs`)                                 | no       | CLI `stop`                      | S        | Mac   |
| GET /sandboxes/{id}/logs                    | v1 logs (`api/sandboxes.rs`)                              | no       | —                               | S        | Mac   |
| GET /v2/sandboxes/{id}/logs                 | paged logs (`api/sandboxes.rs`)                           | no       | —                               | S        | Mac   |
| GET /sandboxes/{id}/metrics                 | series (`api/sandboxes.rs`)                               | no       | —                               | S        | Mac   |
| POST /sandboxes/{id}/pause                  | pause (`api/sandboxes.rs`)                                | no       | CLI `pause`                     | S        | Mac   |
| POST /sandboxes/{id}/resume                 | resume (`api/sandboxes.rs`)                               | no       | CLI `resume`                    | S        | Mac   |
| POST /sandboxes/{id}/fork                   | N children (`api/sandboxes.rs`)                           | no       | CLI `snapshot` + `start --from` | S        | Mac   |
| POST /sandboxes/{id}/connect                | v1 connect (`api/sandboxes.rs`)                           | no       | CLI `resume`                    | S        | Mac   |
| POST /v2/sandboxes/{id}/connect             | connect/resume (`api/sandboxes.rs`)                       | no       | CLI `resume`                    | S        | Mac   |
| POST /sandboxes/{id}/timeout                | set end (`api/sandboxes.rs`)                              | no       | —                               | S        | Mac   |
| PUT /sandboxes/{id}/network                 | replace egress policy (`api/sandboxes.rs`)                | no       | —                               | S        | Mac*  |
| POST /sandboxes/{id}/refreshes              | extend (`api/sandboxes.rs`)                               | no       | —                               | S        | Mac   |
| POST /sandboxes/{id}/snapshots              | snapshot as template (`api/sandboxes.rs`)                 | no       | CLI `snapshot`                  | S        | Mac   |
| GET /snapshots                              | list snapshot templates (`api/sandboxes.rs`)              | no       | CLI `list`                      | S        | Mac   |
| POST /v3/templates                          | request build (`api/templates.rs`)                        | no       | —                               | S        | Mac   |
| GET /v2/templates                           | list (`api/templates.rs`)                                 | no       | —                               | S        | Mac   |
| GET /templates                              | v1 list (`api/templates.rs`)                              | no       | —                               | S        | Mac   |
| GET /templates/{id}                         | detail + builds (`api/templates.rs`)                      | no       | —                               | S        | Mac   |
| DELETE /templates/{id}                      | delete (`api/templates.rs`)                               | no       | CLI `forget`                    | S        | Mac   |
| PATCH /templates/{id}                       | public toggle (`api/templates.rs`)                        | no       | —                               | S        | Mac   |
| PATCH /v2/templates/{id}                    | public toggle (`api/templates.rs`)                        | no       | —                               | S        | Mac   |
| GET /templates/{id}/files/{hash}            | upload link (`api/templates.rs`)                          | no       | —                               | S        | Mac   |
| PUT /templates/{id}/files/{hash}/upload     | signed upload (`api/templates.rs`, `builds/files.rs`)     | no       | —                               | S        | Mac   |
| POST /v2/templates/{id}/builds/{buildID}    | start build (`api/templates.rs`, `builds/start.rs`)       | no       | —                               | M        | Mac   |
| GET /templates/{id}/builds/{buildID}/status | status (`api/templates.rs`)                               | no       | —                               | S        | Mac   |
| GET /templates/{id}/builds/{buildID}/logs   | logs (`api/templates.rs`)                                 | no       | —                               | S        | Mac   |
| POST /templates/tags                        | assign (`api/templates.rs`)                               | no       | —                               | S        | Mac   |
| DELETE /templates/tags                      | remove (`api/templates.rs`)                               | no       | —                               | S        | Mac   |
| GET /templates/{id}/tags                    | list (`api/templates.rs`)                                 | no       | —                               | S        | Mac   |
| GET /templates/aliases/{alias}              | ownership check (`api/templates.rs`)                      | no       | —                               | S        | Mac   |
| GET /volumes                                | list (`api/volumes.rs`)                                   | no       | —                               | S        | Mac   |
| POST /volumes                               | create (`api/volumes.rs`)                                 | no       | —                               | S        | Mac   |
| GET /volumes/{id}                           | detail + token (`api/volumes.rs`)                         | no       | —                               | S        | Mac   |
| DELETE /volumes/{id}                        | delete (`api/volumes.rs`)                                 | no       | —                               | S        | Mac   |
| GET /volumecontent/{id}/path                | stat (`api/volumes.rs`, `node/src/volumes.rs`)            | no       | —                               | S        | Mac   |
| PATCH /volumecontent/{id}/path              | update metadata (same)                                    | no       | —                               | S        | Mac   |
| DELETE /volumecontent/{id}/path             | remove (same)                                             | no       | —                               | S        | Mac   |
| GET /volumecontent/{id}/dir                 | list (same)                                               | no       | —                               | S        | Mac   |
| POST /volumecontent/{id}/dir                | mkdir (same)                                              | no       | —                               | S        | Mac   |
| GET /volumecontent/{id}/file                | download (same)                                           | no       | —                               | S        | Mac   |
| PUT /volumecontent/{id}/file                | upload (same)                                             | no       | —                               | S        | Mac   |
| GET /secrets                                | list (`api/secrets.rs`)                                   | no       | —                               | S        | Mac   |
| POST /secrets                               | create (`api/secrets.rs`)                                 | no       | —                               | S        | Mac   |
| GET /secrets/{id}                           | get (`api/secrets.rs`)                                    | no       | —                               | S        | Mac   |
| POST /secrets/{id}                          | new version (`api/secrets.rs`)                            | no       | —                               | S        | Mac   |
| DELETE /secrets/{id}                        | delete (`api/secrets.rs`)                                 | no       | —                               | S        | Mac   |
| GET /api-keys                               | list (`api/keys.rs`)                                      | no       | —                               | S        | Mac   |
| POST /api-keys                              | create (`api/keys.rs`)                                    | no       | —                               | S        | Mac   |
| PATCH /api-keys/{id}                        | rename (`api/keys.rs`)                                    | no       | —                               | S        | Mac   |
| DELETE /api-keys/{id}                       | delete (`api/keys.rs`)                                    | no       | —                               | S        | Mac   |
| GET /events/sandboxes                       | team events (`api/events.rs`)                             | no       | —                               | S        | Mac   |
| GET /events/sandboxes/{id}                  | sandbox events (`api/events.rs`)                          | no       | —                               | S        | Mac   |
| GET /events/webhooks                        | list (`api/webhooks.rs`)                                  | no       | —                               | S        | Mac   |
| POST /events/webhooks                       | create (`api/webhooks.rs`)                                | no       | —                               | S        | Mac   |
| GET /events/webhooks/{id}                   | get (`api/webhooks.rs`)                                   | no       | —                               | S        | Mac   |
| PATCH /events/webhooks/{id}                 | update (`api/webhooks.rs`)                                | no       | —                               | S        | Mac   |
| DELETE /events/webhooks/{id}                | delete (`api/webhooks.rs`)                                | no       | —                               | S        | Mac   |
| GET /events/webhooks/{id}/deliveries        | delivery log (`api/webhooks.rs`)                          | no       | —                               | S        | Mac   |
| GET /events/webhooks/{id}/stats             | stats (`api/webhooks.rs`)                                 | no       | —                               | S        | Mac   |
| GET /docs/api/cli                           | login page (`api/login.rs`)                               | no       | —                               | S        | Mac   |
| POST /docs/api/cli                          | login submit (`api/login.rs`)                             | no       | —                               | S        | Mac   |
| POST /auth/token                            | refresh (`api/login.rs`)                                  | no       | —                               | S        | Mac   |
| POST /auth/revoke                           | revoke (`api/login.rs`)                                   | no       | —                               | S        | Mac   |
| POST,DELETE /access-tokens…                 | 410 gone (`api/login.rs`)                                 | no       | —                               | S        | Mac   |
| GET /nodes                                  | list nodes (`api/nodes.rs`)                               | no       | —                               | S        | multi |
| GET /nodes/{id}                             | node detail (`api/nodes.rs`)                              | no       | —                               | S        | multi |
| POST /nodes/{id}                            | ready/draining/unhealthy (`api/nodes.rs`)                 | no       | —                               | S        | multi |
| DELETE /admin/teams/{id}                    | delete team (`api/admin.rs`)                              | no       | —                               | S        | Mac   |
| POST /admin/teams/{id}/sandboxes/kill       | kill all (`api/sandboxes.rs`)                             | no       | —                               | S        | Mac   |
| POST /admin/teams/{id}/builds/cancel        | cancel builds (`api/templates.rs`)                        | no       | —                               | S        | Mac   |
| POST /admin/teams/{id}/api-keys             | mint key (`api/admin.rs`)                                 | no       | —                               | S        | Mac   |
| DELETE /admin/teams/{id}/api-keys/{keyID}   | delete key (`api/admin.rs`)                               | no       | —                               | S        | Mac   |
| GET /admin/sandboxes/running-counts         | counts (`api/sandboxes.rs`)                               | no       | —                               | S        | Mac   |
| GET /admin/sandboxes/{id}                   | team + state (`api/sandboxes.rs`)                         | no       | —                               | S        | Mac   |
| POST /admin/sandboxes/{id}/migrate          | move to node (`api/sandboxes.rs`, `lifecycle/migrate.rs`) | no       | —                               | M        | multi |
| GET /admin/sandboxes                        | all sandboxes (`api/sandboxes.rs`)                        | no       | —                               | S        | Mac   |
| GET /admin/teams                            | all teams (`api/teams.rs`)                                | no       | —                               | S        | Mac   |
| GET /admin/cluster                          | members + history (`api/nodes.rs`)                        | no       | —                               | S        | multi |
| /clusters/{id}/rigs… (5 ops)                | answers 501 (`api/admin.rs:29-33`)                        | no       | —                               | S        | n/a   |

## envd (in-guest, port 49983; `agent/src/envd/`)

| endpoint                               | what it does (source)                                    | in Blood | evidence                    | size | Mac?               |
| -------------------------------------- | -------------------------------------------------------- | -------- | --------------------------- | ---- | ------------------ |
| process.Process/Start                  | run with streamed output (`server.rs:818`, `process.rs`) | no       | CLI `exec` (stay.blood:190) | M    | Mac                |
| process.Process/Connect                | reattach (`server.rs:834`)                               | no       | —                           | S    | Mac                |
| process.Process/List                   | list (`server.rs:673`)                                   | no       | —                           | S    | Mac                |
| process.Process/Update                 | PTY resize (`server.rs:679`)                             | no       | —                           | S    | Mac                |
| process.Process/SendInput              | stdin (`server.rs:689`)                                  | no       | —                           | S    | Mac                |
| process.Process/StreamInput            | stdin stream (`server.rs:458`)                           | no       | —                           | S    | Mac                |
| process.Process/CloseStdin             | EOF (`server.rs:711`)                                    | no       | —                           | S    | Mac                |
| process.Process/SendSignal             | TERM/KILL (`server.rs:697`)                              | no       | —                           | S    | Mac                |
| filesystem.Filesystem/Stat             | (`server.rs:719`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/MakeDir          | (`server.rs:727`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/Move             | (`server.rs:735`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/ListDir          | with depth (`server.rs:744`)                             | no       | —                           | S    | Mac                |
| filesystem.Filesystem/Remove           | (`server.rs:752`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/WatchDir         | stream (`server.rs:849`, `watch.rs`)                     | no       | —                           | M    | Mac                |
| filesystem.Filesystem/CreateWatcher    | (`server.rs:760`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/GetWatcherEvents | (`server.rs:774`)                                        | no       | —                           | S    | Mac                |
| filesystem.Filesystem/RemoveWatcher    | (`server.rs:782`)                                        | no       | —                           | S    | Mac                |
| GET /health                            | (`server.rs:297`)                                        | no       | —                           | S    | Mac                |
| GET /metrics                           | (`server.rs:303`, `metrics.rs`)                          | no       | —                           | S    | Mac                |
| GET /envs                              | (`server.rs:311`)                                        | no       | —                           | S    | Mac                |
| POST /init                             | envs, token, user, clock, mounts, CA (`init.rs`)         | no       | —                           | M    | Mac                |
| GET /files                             | download (`files.rs`)                                    | no       | —                           | S    | Mac                |
| POST /files                            | upload (`files.rs`)                                      | no       | —                           | S    | Mac                |
| POST /files/compose                    | join parts (`files.rs`)                                  | no       | —                           | S    | Mac                |
| POST /freeze, /unfreeze                | freeze cgroups before pause (`pause.rs`)                 | no       | —                           | S    | Mac                |
| POST /fsfreeze, /fsthaw                | freeze filesystem (`server.rs:335`)                      | no       | —                           | S    | Mac                |
| POST /collapse                         | huge-page collapse (`server.rs:354`)                     | no       | —                           | S    | Linux host benefit |

## Cluster and cloud

| feature                                   | what it does (vibemon source)                                       | in Blood | evidence | size      | Mac?                         |
| ----------------------------------------- | ------------------------------------------------------------------- | -------- | -------- | --------- | ---------------------------- |
| Node/driver roles, node API `/node/v1`    | Split processes (`node/src/server.rs`, `api.rs`)                    | no       | —        | M (~1k)   | multi                        |
| Gossip membership, multi-address          | (`cluster/src/gossip/`, `addrs.rs`)                                 | no       | —        | L (~3.4k) | multi                        |
| Raft KV (all durable state)               | (`cluster/src/kv/`)                                                 | no       | —        | L (~6.5k) | multi                        |
| Redis-protocol KV listener                | (`cluster/src/kv/resp.rs`)                                          | no       | —        | M (~700)  | multi                        |
| Placement / admission                     | arch, capacity, features (`driver/src/scheduler.rs`)                | no       | —        | M (~770)  | multi                        |
| Failover, orphan handling                 | (`driver/src/lifecycle/background.rs`)                              | no       | —        | S         | multi                        |
| Drain and migrate                         | (`driver/src/lifecycle/migrate.rs`, `node/src/sandbox/handover.rs`) | no       | —        | M (~1.5k) | multi; VZ memory cannot move |
| Peer artifact transfer                    | sparse copy (`node/src/artifacts/`)                                 | no       | —        | L (~2k)   | multi                        |
| Cloud workload identity + request signing | AWS/GCP (`cloud/src/aws.rs`, `google.rs`)                           | no       | —        | M (~900)  | cloud                        |
| S3 client                                 | (`cloud/src/s3.rs`)                                                 | no       | —        | M (~1.5k) | cloud                        |

## UI (dashboard at `/dashboard/`, needs the admin API)

| feature                                           | what it does (vibemon source)                    | in Blood | evidence | size                | Mac?         |
| ------------------------------------------------- | ------------------------------------------------ | -------- | -------- | ------------------- | ------------ |
| Sign in with admin token                          | (`ui/src/App.tsx`)                               | no       | —        | S                   | Mac          |
| Overview charts                                   | fleet activity (`ui/src/pages/Overview.tsx`)     | no       | —        | M (~500)            | multi mostly |
| Sandboxes list, filter, create, pause/resume/kill | (`ui/src/pages/Sandboxes.tsx`)                   | no       | CLI only | S (~470)            | Mac          |
| Sandbox detail, set timeout                       | (`ui/src/pages/SandboxDetail.tsx`)               | no       | —        | S                   | Mac          |
| Browser terminal                                  | (`ui/src/pages/sandbox/Terminal.tsx`)            | no       | —        | S (~200, needs PTY) | Mac          |
| File browser: preview, upload, rename, delete     | (`ui/src/pages/sandbox/Files.tsx`)               | no       | —        | S (~400)            | Mac          |
| Logs and metrics views                            | (`ui/src/pages/sandbox/Logs.tsx`, `Metrics.tsx`) | no       | —        | S                   | Mac          |
| Nodes, drain                                      | (`ui/src/pages/Nodes.tsx`, `NodeDetail.tsx`)     | no       | —        | S                   | multi        |
| Teams, kill all                                   | (`ui/src/pages/Teams.tsx`)                       | no       | —        | S                   | multi-user   |

## VMM internals

| feature                               | what it does (vibemon source)                                            | in Blood    | evidence                                                         | size        | Mac?                                                |
| ------------------------------------- | ------------------------------------------------------------------------ | ----------- | ---------------------------------------------------------------- | ----------- | --------------------------------------------------- |
| Hypervisor + machine model            | KVM/HVF/WHP, boot, GIC (`vmm/src/hv/`, `arch/`, `vmm.rs`)                | yes (by VZ) | native/vm.m:54-72                                                | replaced    | Mac                                                 |
| virtio blk, fs, console, rng          | (`vmm/src/virtio/`)                                                      | yes (by VZ) | native/vm.m:59-78                                                | replaced    | Mac                                                 |
| virtio net                            | (`vmm/src/virtio/net.rs`)                                                | no          | —                                                                | S with VZ   | Mac                                                 |
| x86_64 guests, Windows host           | (`vmm/src/vmm_windows.rs`, `arch/x86_64/`)                               | no          | README.md Setup: Apple Silicon only                              | L           | x86: Linux/Windows (Rosetta runs x86 programs only) |
| PCI transport, UEFI boot              | (`vmm/src/virtio/pci.rs`, `--boot-mode uefi`)                            | no          | —                                                                | M           | Mac* (VZ has EFI)                                   |
| NVIDIA GPU passthrough (VFIO)         | (`vmm/src/devices/vfio.rs`, `node/src/gpu.rs`)                           | no          | —                                                                | L (~3.5k)   | Linux                                               |
| VMM process sandbox / jail            | seccomp, Landlock, cgroups, uid drop (`vmm/src/jail.rs`, `sandbox.rs`)   | no          | — (Apple's VM process is system-confined)                        | L           | Linux                                               |
| VMM control socket                    | ping, info, pause, snapshot, metrics, extend (`vmm/src/control.rs:1353`) | partly      | stay.blood:289-343 (run, ask, halt, pause, snapshot)             | M           | Mac                                                 |
| Self-terminate deadline / owner lease | `--timeout-secs`, `--owner-lease-secs` (`vmm/src/config.rs`)             | partly      | native/vm.m `mv_run` wait with `seconds`; none for kept machines | S           | Mac                                                 |
| Own guest kernel build                | netfilter, BPF, overlay, Docker support (`kernel/`)                      | no          | README.md Setup: borrows vibemon's release kernel                | M (scripts) | Mac (builds in Docker)                              |
| Kernel download fallback              | pinned, SHA-checked (`node/src/assets.rs`)                               | no          | main.blood:119-124 refuses if absent                             | S           | Mac                                                 |
| Guest agent                           | exec, fs, net, tunnels, mounts (`agent/`)                                | partly      | native/guest.c (run, wake, stop only)                            | L (~8k)     | Mac                                                 |
