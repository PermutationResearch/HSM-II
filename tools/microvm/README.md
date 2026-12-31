# microvm

Run a Linux machine for one command or keep it available for later commands.
On Apple Silicon the machine can also be paused and copied. On x86-64 Linux
use the [QEMU keeper](#use-a-linux-guest-with-the-keeper). The following
folder-sharing examples use Apple Virtualization.

    microvm run --dir CHECKOUT -- /work/program ARGS
    microvm run --dir CHECKOUT --rw --disk system.ext4 -- sh -c "make test"

The command sees the folder as `/work`, read-only without `--rw`, and nothing
else of the Mac. It runs as an ordinary user, or as root of the machine with
`--root`. Its exit code becomes yours; 124 means it ran out of time, 125 that
the machine failed.

Without `--disk` the machine holds no shell and no tools, so only static Linux
programs in the folder can run. `--disk` takes an ext4 image with a Linux
system in it. What is written to it is kept in memory and lost at the end, or
kept for good in the machine's own copy with `--own-disk`. The image itself
stays as it was either way. The copy takes no room until something changes, so
the image and `MICROVM_HOME` have to be on the same APFS disk.

    --net                      a network of its own, behind the Mac's address
    --share FOLDER:/PLACE[:rw] another folder; may be given again
    --env NAME=VALUE, --folder /PLACE, --input, --terminal

Without `--net` no network device is attached. With it the machine reaches the
internet and also what the Mac can reach at home or at work: there are no rules
for where it may go. Before macOS 26 all machines share one network, and copies
of one snapshot cannot use it at the same time.

## Images

    microvm run --image node:22 -- npm test
    microvm build . --as app [--arg A=1] [--target STAGE] [--file Dockerfile]
    microvm start one --image app
    microvm images [--json] [--remove NAME] [--prune]

An image comes from a registry, Docker Hub's by default, or from a Dockerfile.
Its hashes are checked, and it is unpacked inside a machine, so nothing of it
touches the Mac. Without words to run, the machine runs what the image says; its
variables, folder and user hold too. A registry that needs a login is used with
what `docker login` wrote in `~/.docker/config.json`, but not with a keychain.
This is the operator's login: a team's builds do not use it.

A build asked of the server may bring its own, as E2B's `fromImageRegistry`: a
name and password, AWS keys for ECR, or a Google service account's key. It is
read once and not kept, and the image is fetched again for each such build and
kept apart. As vibemon's, the steps of such a build run as the user `user`, who
has sudo, unless the SDK is older than 2.3.0; and a `fromTemplate` build that sets
no start or ready command runs those of the template it is from. `MICROVM_MIRROR=HOST` is asked first for Docker Hub's images that need
no login. ECR and Google were only tried against stand-ins of what they answer.

A build starts one machine for each stage and keeps the disk after every step, so
the next build goes on from the first step that changed. `--prune` throws these
away. Known are FROM (also stages), RUN (also `<<END`), COPY and ADD of files,
patterns and archives, `--from`, `--chown`, ENV, ARG, WORKDIR, USER, SHELL, CMD,
ENTRYPOINT and `.dockerignore`. LABEL, EXPOSE, VOLUME, STOPSIGNAL and HEALTHCHECK
have no effect. Secrets, `--chmod`, ONBUILD and ADD of an address are refused.
An extended attribute of an archive that the guest's file system takes no such
name of, such as the `com.apple.provenance` that a Mac's tar writes on every
file, is passed over (vibemon fails there, and never unpacks what a Mac packed). A
`--mount=type=cache` is read over, so what it holds ends up in the image.

With `--start COMMAND --ready COMMAND` the finished image is started, and saved
as a snapshot of the same name once the second command succeeds.

A folder that contains your home folder is refused.

### A system that a firmware starts

    microvm template debian-uefi           or alpine-uefi
    microvm build . --as own --boot-mode uefi
    microvm start one --image debian-uefi --own-disk --net

Such an image starts as a PC does: the framework's EFI firmware finds a boot
loader (systemd-boot) on an EFI system partition, which starts the image's own
kernel and init, and no kernel of ours. The guest program runs there as a service
of systemd or OpenRC, and commands, files and shared folders work as in other
machines. The image must hold a kernel with its initial archive, systemd-boot's
loader, `dosfstools` and `mtools`; `template/uefi.sh` does the rest inside a
machine, once, when the image is built. `--boot-mode uefi` on `start` asks for
such a system and refuses another; with `--disk` it starts a disk made this way.

Saving such a machine's memory keeps the firmware's settings apart from it, and
a recipe cannot go on from such an image. `kernel/try-uefi.sh` boots both
templates in QEMU with AAVMF and runs commands in them; the framework's own
firmware was not tried with them. `node kernel/try-firmware.mjs KERNEL ./microvm`
tries that firmware without a download: a disk laid out as an image's, whose boot
program is our own kernel, and whose last words are looked for in the firmware's
settings.

vibemon takes a firmware of yours (`vmon vmm --firmware`), which the framework
does not: its own is used. vibemon's `--transport mmio|pci` has no counterpart
either: the framework's devices are virtio over PCI, always. Both are flags of
its monitor alone, which its servers start and people do not.

### Templates in an object store

    MICROVM_STORE=s3://bucket/fleet microvm publish app
    MICROVM_STORE=s3://bucket/fleet microvm fetch app

`publish` sends an image (not a saved machine, which opens only on its own Mac)
to S3, or with `gs://` to Google's storage; `fetch` brings it back, and a server
with `MICROVM_STORE` set fetches it when a sandbox first asks for that name. The
keys are `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`,
or else what the cloud gives what microvm runs on: a role for its account
(`AWS_WEB_IDENTITY_TOKEN_FILE` and `AWS_ROLE_ARN`, as on EKS), a container's
keys (`AWS_CONTAINER_CREDENTIALS_RELATIVE_URI` or `_FULL_URI`, as on ECS and
EKS), EC2's metadata service, or Google's. `AWS_REGION` and
`MICROVM_S3_ENDPOINT` name another region or another S3. What is over 8 MiB is
sent in parts of that size (`MICROVM_S3_PART_BYTES`), four at once. Only the
operator's images are published. Tried against a stand-in for S3 and, for
mounts, against versitygw (`MICROVM_S3_COPY_BYTES=5242880
MICROVM_S3_MOUNTS_ALLOW_PRIVATE=1 standin/try.sh s3real.mjs`), not against Amazon or Google.

### Volumes and buckets in an object store

    MICROVM_VOLUME_STORE=s3://bucket/volumes microvm serve
    microvm start job --bucket s3://bucket/set:/mnt/set:rw

With `MICROVM_VOLUME_STORE` a volume is what lies under
`PREFIX/TEAM/NAME/` (`local` is the operator). `--bucket`, or `vmonS3Mounts`
when a sandbox is made, gives a machine a prefix at a path. An item of
`vmonS3Mounts` is `{"path", "uri", "mode"}` (or `"bucket"` and `"prefix"` for
the URI) and may bring an `endpoint`, a `region` and keys of its own:
`"credentials"` (`accessKeyId`, `secretAccessKey`, `sessionToken`) or
`"credentialsSecret"`, a secret that holds that object. The modes are `ro`, `overlay` (what is written stays with that
machine and never reaches the bucket) or `writeback` (`:rw`). The keys are the
same as above, or the mount's own, and stay on the Mac. A team may mount a
bucket with keys of its own, without naming an endpoint; the server's keys are
the operator's.

Such a folder is a file system of the guest's own (FUSE) that asks a process on
the Mac, one question at a time. Nothing is fetched before a program asks:
folders are listed as they are read, files are read in parts of 4 MiB, and what
others write is seen within a second or so. A written file is sent when it is
closed or flushed, whole, as a store has no other way; the first write fetches
it first. It is not a disk:

- a mode, an owner and a time are kept as metadata of the object, as s3fs and
  vibemon keep them; what has none shows 644 (folders 755), where vibemon shows
  666 to all;
- there are no links or devices;
- a renamed file is copied by the store itself, and a folder key by key, up to
  10,000 keys (past that `mv` copies it); it is not done at one stroke;
- if two write one file, the later send wins;
- what a program had written and not closed when the machine stopped is sent
  then, as far as it got.

A `ro` mount shows 444 (folders 555) and reads no metadata. An `overlay` mount
is the guest's own overlayfs over a read-only one, as vibemon's: all may write,
links and renames work, and what is written is on the machine's disk, so it
goes with a fork or a copy and ends with the machine.

A paused machine's mounts are made anew when it goes on, so a program that had a
file open there has to open it again. A copy of a `writeback` one may write only
with `--rw`. A volume's files asked for through the API are fetched at each
request and a change is sent at once.

## Machines that stay

    microvm start build --dir CHECKOUT --rw --disk system.ext4
    microvm exec build -- npm ci            as often as you like
    microvm snapshot build ready            a template: save it as it is now
    microvm start try-1 --from ready        a copy, with its programs running
    microvm run --from ready -- npm test    a copy for one command
    microvm pause build                     to disk; its memory is free again
    microvm resume build                    `exec` does this by itself
    microvm list [--json]
    microvm stop build
    microvm forget ready

`microvm pause build --to-store` moves a machine that has a disk of its own to
the object store (`MICROVM_STORE`), and `microvm resume build --from-store`
takes it up on this or another host. Its disk goes along, its memory does not,
so its processes end; one with a shared folder or a volume of the host stays.

Set `MICROVM_DISK_COMPRESSION=zstd` when writing a disk to the object store to
use vibemon’s v3 disk format. Each 1 MiB block has its own checksummed zstd
frame in `rootfs.blk`, with offsets and lengths in `rootfs.blk.json`. This
works for CLI exports and configured server offloads. Both hosts need the
`zstd` command. Reads detect the format automatically. The sandbox metadata
remains specific to MicroVM.

With `--lazy`, or `MICROVM_LAZY_RESUME=true`, it starts at once and its disk comes as it is read: the store keeps
the compressed frames or, by default, only the parts that are not zero.
`microvm` serves a network block device, fetching frames or 4 MiB ranges
as needed, the rest in the
background. What the machine writes stays here. Until all of it has come it
cannot be saved, copied, moved or put away again, and needs the store to start.
The framework's side needs **macOS 14 or later**; an older Mac is told so.

`microvm snapshot build base-2 --disk-only`, or the API's snapshot with
`memory: false`, keeps a machine's own disk as an image: machines start afresh
from it, and unlike a saved machine it can be published.

What a command leaves running goes on after it, through a pause and in copies.
Up to 253 commands run at once, one fewer while the machine's egress proxy runs. A command is stopped when its time is up or when
nobody waits for it any more. `--detach` starts one that nobody has to wait for:

    microvm exec build --detach -- npm run dev      prints its number
    microvm ps build [--json]
    microvm logs build 1 [--follow]                 the first 64 MiB are kept
    microvm kill build 1 [--signal 9]

One started with `--detach --terminal`, or `--detach --input`, can be gone back
to: `microvm attach build 1` prints what it printed, gives it what you type, and
`Ctrl-]` leaves it running.

Files, ports and a shell:

    microvm cp notes build:/tmp/notes        folders too, and back
    microvm forward build 3000 [--as 8080]   for programs on this Mac; no --net needed
    microvm exec build --terminal -- sh

`start --idle 600` pauses a machine by itself after ten minutes in which nobody
used it and no command ran.

- A copy sees the folders of its snapshot, or another `/work` with `--dir`. It
  may change them only with its own `--rw`.
- A machine is not paused or saved while someone waits for a command in it. A
  line to a port and a watch of a folder do not count: a pause ends them.
- After a pause and in a copy the time of day is set, the random numbers are
  new, and the folder is mounted again. A program that had files of `/work`
  open has to open them again.
- Secrets' values, network rules and the variables of a machine are sealed on
  the disk (AES-256-GCM) under `MICROVM_SECRET`, or a key in `secret-key` that
  only you can read. Who can read that file can open them.
- A saved machine holds what was in its memory, secrets too. Only you can read
  the files, which are in `~/.local/share/microvm` or `MICROVM_HOME`.
- A disk image must not change while a saved machine relies on it; if it has,
  the machine is refused.
- macOS opens a saved machine only on the Mac that saved it.
- After a restart of the Mac, machines that were not paused are lost.

On an M-series Mac with an external disk, an empty machine of 512 MiB took
0.4 s to start, 0.3 s to copy and 0.4 s to pause; its snapshot was 21 MB.

## Limits, events and volumes

    microvm start job --minutes 30                 thrown away after half an hour
    microvm start job --seconds 90 --at-end pause  or written to disk then
    microvm timeout job --minutes 5                a new end, from now; nothing takes it away
    microvm lease job 30                           thrown away unless said again in 30 s
    microvm start w --count 3 --tag team=red       w-1, w-2, w-3: all or none
    microvm list --tag team=red --state running
    microvm fork job --count 4 [--as NAME] [--rw]  copies of a running machine
    microvm metrics job [--json]                   processors, memory and disk now
    microvm metrics job --history                  and what they were, every 5 s
    microvm events [job] [--json]                  what happened, also to machines that are gone
    microvm webhook add https://... [--event sandbox.lifecycle.killed] [--secret S]
    microvm webhook list, microvm webhook remove ID
    microvm volume create data, volume list, volume remove data
    microvm start job --volume data:/data          or data:/data:ro

A lifetime counts while the machine runs; one that goes on after it was paused
at its end gets as long again. A copy is made through a snapshot that is thrown
away, so the machine stands still for a moment.

`GET /events/sandboxes` and `GET /events/sandboxes/ID` show the last 30 days
of lifecycle events available on this server. Filtering by time and type comes
before `offset` and `limit`. The local `microvm events` command still reads the
full history. A paused machine keeps its execution ID until it resumes, when
it gets a new one. A fork also gets its own ID.

New events include the team, build and execution IDs when known, the lifecycle
label, and CPU count, memory and elapsed milliseconds for that execution.
Old records and orphan reports can lack execution details. Webhooks include
vibemon's snake_case fields and `events_ttl_days` alongside the existing
camelCase keys. The `sandbox_metadata` field is always an empty object to keep
private tags out of webhook deliveries.

`GET /v2/sandboxes/ID/logs` merges the last seven days of host and guest
console messages. Use `level` for minimum severity, `search` for a case-sensitive
substring of the message, and `cursor` for an inclusive timestamp in milliseconds.
After a sandbox ends, only the authenticated node routes under `/node/v1`
serve its logs and metrics. The team keeps those files and the sandbox start
time for seven days. Expired histories are removed hourly and when a sandbox ends.
Command lines can appear in logs, so keep secrets out of command arguments.

A machine that runs also has a socket, `ctl` in its folder under
`MICROVM_HOME`, which only its owner may open. It takes one JSON request a line,
`{"id":1,"method":"ping","params":{}}`: `ping`, `info`, `metrics`, `pause`,
`snapshot` and `disk_snapshot` with `name`, `set_net_policy` with `policy` (the
rules that `PUT /sandboxes/{id}/network` takes), `quit`, `extend` with `secs`,
and `rearm_owner_lease` with `secs`, which is `microvm lease`. A paused machine has no socket, so
`resume` only says that one runs.

A webhook gets each event as JSON, three times at most until it answers 2xx.
`e2b-signature` is the SHA-256 of the secret followed by the body, in base64
without `=`, as E2B signs them.

A volume has a name and an ID. Its folder under `MICROVM_HOME` is named by the
ID. As vibemon's, a name is taken whatever its case: `data` is refused where
there is a `Data`. The commands and `volumeMounts` take the name; the addresses
of the API take the ID, as vibemon's do. A volume made before volumes
had IDs keeps its name as its ID. It has no size of its own, as vibemon's has
none: it can fill the disk it is on.

## The server and the web page

    microvm serve [--port 3999] [--listen ADDRESS]
    microvm key                                    the key it wants

The server answers requests shaped like E2B's, so that programs written for E2B
can use machines on this Mac. It listens on 127.0.0.1 only, without encryption;
`--listen` with another address lets your network in, and says so. Every request
needs the key, in `X-API-KEY`: it is made at the first start, kept in
`MICROVM_HOME/key` for you alone, and printed only by `microvm key`. A web page
elsewhere gets no answer: the Host and Origin of a request are checked.

Open `http://127.0.0.1:3999/` and type a key. The operator's (`microvm key
--admin`) shows what vibemon's console shows: an overview of the servers, every
team's sandboxes (found by text, state or team), each with its facts, a
terminal, its files, its CPU, memory and disk, and its log; the servers, which
can be drained; and the teams, whose sandboxes can all be ended. A team's key
shows that team's sandboxes alone, and what it started in the last 24 hours.

The page is three files and no library. The key is kept for the browser tab
only, never in an address or on the device (vibemon can keep it on the device;
this does not). What a person or a sandbox wrote is shown as text, never as
HTML. The terminal tracks a PTY grid, resizes with the panel, and keeps the
last 1,000 scrolled lines. It supports ANSI colours, cursor movement, clearing,
alternate screens and bracketed paste. It ignores title and clipboard escapes.

Each machine's keeper writes down what it uses every 5 seconds, at most 4 MiB of
that, more than a day; `GET /sandboxes/ID/metrics?start=&end=` gives it, also of
a paused sandbox. It goes when the machine does.

A sandbox is a machine, so `microvm list` shows it too. Its template is an image
or a snapshot of that name. A sandbox from an image sees no folder of the Mac and
has the internet through the proxy described below.

### Network rules and secrets

No sandbox has a network device, whether it is made with rules or not. A
process on the Mac decides about each connection. Programs that read
`HTTP_PROXY` use the proxy at `127.0.0.1:3128`; for those that do not, the
routes lead to a `tun` device in the machine (`198.18.0.1`), which gives their
TCP connections to the same process and has their names looked up on the Mac.

- the Mac, its network and other private addresses are shut, but for the blocks
  the operator names in `MICROVM_EGRESS_INTERNAL_ALLOW=CIDR,...`. The
  server rejects invalid entries at startup. An exemption still has to
  pass the sandbox’s own rules. A wildcard hostname never matches an
  unnamed datagram or ping.
- `allowOut` (addresses, blocks, names, `*.name`) goes before `denyOut`
  (addresses and blocks);
- a name in `allowOut` opens ports 80 and 443 only, as on E2B; other ports need
  an address or block. What the program sends has to ask for an allowed name too
  (`Host` on port 80, the TLS server name on 443), or the connection is ended;
- when all is shut, a name that is not allowed is not looked up either;
- names in `allowOut` need `denyOut` to hold `0.0.0.0/0`, and what is written
  badly is refused in E2B's words;
- `egressProxy` sends everything on through a SOCKS5 proxy, over TLS where
  `tls.enabled` says so: `serverName` is what its certificate must have (else the
  host of the address) and `caCert` stands for the system's authorities;
- a change (`PUT /sandboxes/ID/network`) holds from the next connection on.

What this enforces: root in a sandbox cannot get round it, as there is no other
way out; a sandbox reaches neither the Mac nor its local network, and builds and
their start commands run through the server are held the same way.

UDP and pings (ICMP echo) go out and come back the same way. They are held to
the address blocks of `allowOut` and `denyOut` (a datagram names no host, so a
name opens nothing to it), and what is not allowed is dropped. A datagram has at
most 32 KiB, and 128 exchanges are kept at once; one that has been still for a
minute starts anew. The Mac sends pings through the socket that needs no rights.

What does not work, with or without the proxy variables: other ICMP, such as
what `traceroute` waits for; IPv6, which vibemon drops too in a sandbox with
rules; and lookups other than for IPv4 addresses (no MX, SRV or TXT). Without
the proxy variables, also: a refused
connection is closed rather than told why; header rules hold for HTTPS on port
443 only; a name is allowed only if it was looked up inside the sandbox; when
all is shut by `denyOut`, only the names in `allowOut` are looked up, so a name
cannot be allowed through an address block alone; and a connection that has been
idle may be cut after 4096 newer ones. An address of the Mac that is not a
private one, if it has such, counts as the internet. Machines started from the
command line with `--net` have a network of their own, which no rule reaches.

Header `rules` add headers to requests for a domain, over `https://` and
`http://` alike; an `http://` request to such a domain goes on over HTTPS, so
what is added never travels in the clear. To do this the proxy opens the HTTPS of
those domains only: it answers with a certificate of a CA made for that sandbox,
which is put into the sandbox's `/etc/ssl/certs/ca-certificates.crt`, and the
key stays on the Mac. Programs that keep their own list of CAs are pointed there
by `REQUESTS_CA_BUNDLE` and `NODE_EXTRA_CA_CERTS`; one that pins a certificate
will refuse. Such a connection carries HTTP/1.1, request after request, each put
to the rules anew, with bodies of any size passed on as they come, and an
upgraded one (a WebSocket) goes on both ways. A request whose length could be
read two ways is refused. One asked with `http://` through the proxy gets a
connection of its own.
Secrets (`/secrets`) are for these headers: `${e2b.secrets.NAME}` in a rule
becomes the value on the way out, and the value is never inside the sandbox or
sent back by the server.

`network.httpsPorts` names ports of the sandbox that speak TLS themselves; the
server speaks TLS to them and does not check their certificates.

Both use `/usr/bin/python3` (it comes with Apple's command line tools) and
`/usr/bin/openssl`, through `template/tls.py`.

A sandbox from `desktop` has no screen until E2B's desktop package starts one;
its stream is noVNC on port 6080, which asks for the sandbox's traffic token or
a key, like any other port. On Linux the recipe was built and its screen, panel,
VNC and programs tried in a container; on a Mac it has not been.

Served, under `/`, `/v2` or `/v3` as E2B has them:

- sandboxes: create, list, get, kill, timeout, refreshes, pause (also
  `memory: false`, which keeps the disk only), resume, connect, fork, snapshots,
  metrics, logs
- templates, builds and tags; snapshots; volumes and their files
- events, webhooks, teams, api-keys, secrets; keys are not looked after with a
  team's own key, as in vibemon
- for the operator, under `/admin` and `/nodes`, with the key that
  `microvm key --admin` prints, in `X-Admin-Token`: every sandbox, stopping all
  of them, keys, builds, and this Mac as the one node. `GET /nodes/local` reports
  the CPU and memory allocated to running sandboxes across all teams. On a
  standalone server, `POST /nodes/local` accepts `{"status":"unhealthy"}` or
  `{"status":"draining"}`. Both states survive a server restart, refuse new
  sandbox creation and leave running sandboxes alone. Use `{"status":"ready"}`
  to allow creation again.
- `/teams`, and `/teams/ID/metrics` with `/max?metric=concurrent_sandboxes` or
  `sandbox_start_rate`: what ran and started over time (`start`, `end` in Unix
  seconds), from the events that are kept
- inside a sandbox (envd): `/files`, the filesystem service with watching (a shared
  folder or a volume only with `allowNetworkMounts`, as E2B has it), and
  processes with input, signals and terminals, in Connect with JSON; `/envs`,
  `/init` (variables, user, folder, access token, time of day, a certificate for
  the trust store, the address of `events.e2b.local`, the two ids; `cpuCount`,
  which leaves that many of the machine's processors at work, and `volumeMounts`
  (`[{"path", "name"}]`), with the team's key. A volume of the Mac comes to a
  running sandbox through one shared folder that holds only the volumes given to
  that sandbox; one made before this has none, and takes volumes of an object
  store only),
  `/files/compose`, `/freeze` and
  `/unfreeze` (stop every program and let them go on), and `/fsfreeze` and
  `/fsthaw` (hold back writes to the disk). Programs are frozen by control
  group, and a second freeze while one is at work gets a 503. In an image with
  its own init, the groups of what the host started are beside the init's own:
  `/freeze` stops those, and `?mode=hierarchy` the image's services too, but
  not `init.scope` or `systemd-*` (tried beside systemd in a container:
  `standin/owninit.sh`). Where there are no control groups, programs are
  stopped and continued by signals;
- a port of a sandbox: `/sandboxes/ID/ports/PORT/`, the headers
  `E2b-Sandbox-Id` and `E2b-Sandbox-Port`, or the name
  `PORT-ID.localhost`. It wants the sandbox's `e2b-traffic-access-token` or a
  key, unless the sandbox was made with `allowPublicTraffic` (E2B and vibemon
  open it unless told not to; here it is shut unless told, or unless the server
  has `--public-ports`).
- by the headers or the name, a page of any site may ask (CORS), failures are
  told as E2B's proxy tells them, and `/init`, `/freeze` and the like are not to
  be had: those are under `/sandboxes/ID/envd/`.

### Teams

    microvm team create NAME [MOST-SANDBOXES]    prints the team's id
                        [--system] [--if-missing]
    microvm team key ID NAME                     a key for it, printed once
    microvm team list, block ID, unblock ID, delete ID [--force]
    microvm team limit ID vcpus=2 memory=2048 disk=8192 hours=24 builds=2 sandboxes=5

A team has its own sandboxes, snapshots, volumes, secrets, events, webhooks and
keys, in `MICROVM_HOME/t/ID`; the key of one opens nothing of another. The
server's own key and the CLI are the operator's team, `local`
(`MICROVM_HOME=.../t/ID microvm list` looks into another). Images and templates
are kept once: what the operator made every team may use. What a team made only
it may, unless it is public: others then start from it as `TEAM/NAME`, or by its
bare name if `microvm team set-system ID` made the team a system team
(`unset-system` undoes it). Each team has template names of its own, as in
vibemon; a second team's `app` is kept under an id that starts with `t-`, which
is also its templateID and what `microvm images` lists. A team that already had a
template keeps it under its name. A snapshot made through the API is named
`TEAM/NAME:TAG`, or `ID:default` when it was given no name. A snapshot of the disk alone is kept as an image, so its name is
still one for all teams. A team is named by its id or its name. Deleting one removes
all it had; while it has sandboxes or builds going, or is a system team, that
takes `--force` (`?force=true` through the API), as in vibemon. In a cluster
what every server has of the team counts, and the command line asks the server
on this computer; the numbers `microvm admin delete-team` prints are of what
this one had.

A team names places the server connects to from the Mac: a build's registry and
where that registry sends it, a token address, a webhook, an egress proxy. The
Mac, its network and the cloud's metadata addresses are shut to it, whatever
name stands for them. `MICROVM_TEAM_REACH=HOST:PORT,...` opens the places you
name, for a registry on your own network; `MICROVM_MIRROR` is open already. The
operator's own builds, webhooks and proxies are not held.

### Signing in

    MICROVM_PASSWORD=... microvm user create EMAIL [TEAM]
    microvm user add EMAIL TEAM, default EMAIL TEAM, list, delete EMAIL

Deleting a template also removes its builds. Kept steps of builds, and files sent
for `COPY`, are thrown away after 7 days (`MICROVM_STEP_DAYS`), and all at once by `microvm images --prune`.
No more than 48 steps are kept, and no more than `MICROVM_STEP_CACHE_MB` of the
disk, by default a tenth of it; those used last stay. A step's disk is a clone of
the one before and is counted whole, so what is really taken is less.

`microvm serve` takes `--listen`, `--port` and `--domain`, or `MICROVM_LISTEN`,
`MICROVM_PORT` and `MICROVM_DOMAIN`; `MICROVM_ADMIN_TOKEN` gives the operator's
key in place of the one the server makes. Also:

- `--public-ports`, or `MICROVM_PUBLIC_PORTS=true`, makes the ports of a new
  sandbox answer anyone who reaches the server, as E2B and vibemon do, unless
  the sandbox is made with `allowPublicTraffic: false`. Without it they are
  private unless the sandbox is made with `allowPublicTraffic: true`. In a
  cluster it is set on each node, and the node that makes the sandbox decides.
- `--tls-listen ADDRESS:PORT` with `--tls-cert` and `--tls-key` takes TLS there
  too, HTTP/2 or HTTP/1.1, through `template/tls.py`, which turns each stream
  of HTTP/2 into a request of its own to the server; the headers' compression is
  the system's `libnghttp2`, and without it only HTTP/1.1 is offered. A
  certificate for `DOMAIN` and
  `*.DOMAIN` serves the API and the sandboxes' own names, `PORT-ID.DOMAIN`;
- `--max-builds` and `--boot-concurrency` limit what runs at once; what is over
  the limit waits its turn;
- `--log info` writes a line for each request, as JSON with `--log-json`;
  queries and upload addresses, which hold tokens, are left out.

Each also has its `MICROVM_` variable.

Flags take precedence over `MICROVM_` variables, followed by vibemon's
`VMON_` names. The listener accepts `--listen ADDRESS:PORT` or separate
`--listen ADDRESS --port PORT`. Use `--public-url` or `VMON_PUBLIC_URL`
to set the HTTP(S) base for signed uploads and CLI login callbacks.

The server also takes `--home` (vibemon’s `--data-dir`), `--run-dir`,
`--kernel`, `--agent`, `--net`,
`--step-cache-mb`, `--egress-internal-allow`, `--registry-mirror`,
`--object-store`, `--volumes-dir`, `--shared-volumes` and
`--s3-mounts-allow-private`. Cluster flags also accept `--advertise`,
`--kv-resp-listen`, `--raft-reap-after`, `--max-vcpus` and `--max-memory-mb`.
Standalone nodes report the same capacity overrides. Prefer `VMON_ADMIN_TOKEN`
and `--cluster-secret-file` to `--admin-token` and `--cluster-secret` because
process listings can expose command arguments.

With an object store configured, explicitly setting `--lazy-resume true` or
`VMON_LAZY_RESUME=true` moves the disk to the store on an API pause with
`memory: false` or a timeout with `autoPause: true` and
`autoPauseMemory: false`. The server keeps the sandbox metadata and fetches disk
ranges on demand at resume. Use `--lazy-resume false` to fetch the entire
disk before boot. Keep the same store configured across server restarts.
Without either setting, disk-only pauses remain local. A failed upload
also leaves the local disk in place. This does not move guest memory or
the sandbox to another node.

Before moving a partly restored machine, pause it with `--disk-only`.
Cluster migration, node handover and `pause --to-store` can then fetch
the missing parts and include local writes in the transferred disk.

With `--volumes-dir DIR`, the operator's volumes live in `DIR/local`. Each
other team uses its own team ID under `DIR`. The default location without
this option is unchanged. If an earlier build wrote operator volumes directly
in the pool, stop the server and move their data and matching `.name`
records into `local` before switching. Leave team directories in place.

Some settings also affect other commands.

- `RUN_DIR`: where the machines' sockets are, for a home whose path is too long
  for one. Whoever calls the machines needs the same setting.
- `AGENT`: a static Linux program that new machines start in place of ours. It
  has to speak as ours does.
- `SHARED_VOLUMES=true`: the folder of the volumes (`VOLUMES_DIR`) is one that
  every member of a cluster sees, so a volume is no member's own.
- `LAZY_RESUME=true`: `resume --from-store` is lazy without `--lazy`.
- `S3_MOUNTS_ALLOW_PRIVATE=true`: a mount may name an endpoint on a loopback,
  private or link-local address. Without it the server does not go to its own
  networks for whoever asks; the name is looked up when the mount is asked for
  and at each mounting, and only its IPv4 addresses are judged.

On a Mac, `serve` refuses `NET=tap`, `NET_POOL`, `GPU_DRIVER`, `VMM_USER`,
and `HUGEPAGE_POOL_MB` above 0. On Linux those settings are accepted: TAP
devices come from `/dev/net/tun`, addresses from `NET_POOL`, KSM and the
huge-page pool are asked of the kernel, and a GPU is given only when
`/dev/vfio/vfio` opens. Saved memory is sealed with AES-256-GCM unless
`MICROVM_SEAL_SNAPSHOTS=false`.

`/docs/api/cli?next=http://localhost:PORT` asks for the email and password and
sends the browser back with a token that holds for an hour and one for getting
the next (`/auth/token`, `/auth/revoke`). The first opens the user's default
team, or the one named in `X-Team-ID`. A sandbox's own token may read it and
move its end, also from inside, at `http://self.microvm.internal`; the operator may act for a team with `X-Admin-Token` and
`X-Team-ID`.

Lists come in parts, as vibemon's do: sandboxes newest first (`order=asc` turns
that) and snapshots, 100 at a time at most, with `limit` and `nextToken`; the
operator's list 500, at most 1000; events 10, at most 100, with `offset`.
What is out of range is refused, not cut down.
Files can be sent and fetched with gzip; a file over 8 MB is sent back as it is.

The envd side is reached the same ways, as port 49983, or under
`/sandboxes/ID/envd/`. For E2B's SDKs set:

    E2B_API_URL=http://127.0.0.1:3999
    E2B_SANDBOX_URL=http://127.0.0.1:3999
    E2B_VOLUME_API_URL=http://127.0.0.1:3999
    E2B_API_KEY=$(microvm key)

E2B's JavaScript package (`e2b` 2.68.0), Python package (`e2b` 2.68.1) and
command line (`@e2b/cli` 2.26.2) have been tried against the server on Linux,
with a stand-in for the machines (`standin/`, see below), not yet on a Mac.

An image with systemd or OpenRC (`/sbin/openrc`) has it as the first process of
its machines, as its services and tools such as `systemctl` expect; the guest
program sets up the network and the folders first and goes on beside it, and
takes commands once the init does, waiting at most 10 seconds. Other images have
the guest program as their first process.

Builds need the image in `FROM` and can use `RUN` only if it has a shell. The
following templates have built-in recipes.

    microvm template base                  e2bdev/base, with a user who has sudo
    microvm template code-interpreter-v1   Jupyter for Python, JavaScript, R, Bash and Java
    microvm template cuda                  CUDA runtime, Python and vmon-gpu-check
    microvm template desktop               XFCE, LibreOffice, Firefox, Chrome, VS Code, noVNC
    microvm template ubuntu-systemd        Ubuntu 24.04 that boots systemd
    microvm template mcp-gateway           Docker and an MCP gateway on port 50005
    microvm template debian-uefi           Debian 13, started by a firmware (also alpine-uefi)

`code-interpreter-v1` and `desktop` are E2B's own templates (Apache-2.0), whose
files are fetched from GitHub at the commits vibemon copied. The interpreter's
server runs in every sandbox made from it, on port 49999, which E2B's
code-interpreter package talks to. The desktop's screen is started by E2B's
desktop package, as with vibemon; nothing listens on it before. It does not
have vibemon's wallpaper and icons. `ubuntu-systemd` has vibemon's probe unit
and heartbeat start command, under vibemon's names.

The `cuda` recipe installs the CUDA 13.0 runtime and a `vmon-gpu-check`
command. It defaults to 2 CPUs, 4 GiB of RAM and a 16 GiB disk. Run the
probe on a host that exposes the NVIDIA driver and GPU devices. Apple
Virtualization cannot pass through an NVIDIA GPU, so the probe reports
a missing driver or device there.

`mcp-gateway` is what E2B's `Sandbox.create(mcp={...})` uses; the SDK starts the
gateway with `mcp-gateway --config`. It needs a kernel of `kernel/build.sh`,
which has what Docker asks for, and 2 CPUs and 2 GiB, which the template is
given. The gateway is vibemon's (`template/mcp-gateway`, MIT).
`kernel/try-template.sh` builds `ubuntu-systemd` or `mcp-gateway` for arm64 with
Docker on a Linux machine and boots it in QEMU. `standin/templates.sh` builds
the requested recipes with Docker on an x86_64 Linux machine and tries what each holds in a
container. No template has been built or started by this program on a Mac here.

All fetch from Docker Hub, the package servers and, for two, GitHub.

`standin/` is for tests only: it runs the guest's first program as a plain
process on Linux, so that the server can be tried where there is no Mac.
`standin/check.sh` does that with the SDK, on a machine to throw away. A pause
there keeps no memory, and a command is not kept apart from the machine.

## Several hosts

Servers that share a secret are one cluster. A request may go to any of them.

```sh
microvm serve --cluster-listen 10.0.0.1:7100 --cluster-secret-file secret --bootstrap-expect 3
microvm serve --cluster-listen 10.0.0.2:7100 --cluster-secret-file secret --bootstrap-expect 3 --join 10.0.0.1:7100
microvm serve --cluster-listen 10.0.0.4:7100 --cluster-secret-file secret --role node --join 10.0.0.1:7100
```

- `--role` is `driver` (keeps the store, runs no new sandbox), `node` (runs
  sandboxes, keeps no log) or `both`, the default. The server's `--listen`
  address must be one the others reach, at the IP it advertises.
- By default, membership and Raft share the UDP cluster listener.
  To separate them, set `--gossip-listen 127.0.0.1:7200` or
  `VMON_GOSSIP_LISTEN` with the same IPv4 address as `--cluster-listen`.
  Use the peers’ gossip ports in `--join` or `VMON_JOIN`. The cluster port
  still carries Raft messages. This is MicroVM’s signed UDP protocol.
- `--cluster-advertise` takes several addresses. The one that a member was last
  heard from is used; while there is none, they are tried in turn. Every member
  tells every other that it lives, and whom it has itself heard in the last
  second, so that one broken link does not make a member dead. This is meant for
  tens of hosts.
- Drivers keep a key-value store with Raft: a leader, a log on disk, a write
  acknowledged once a majority has it. Without a majority it refuses reads and
  writes. A value has at most 16 KiB, and a listing must fit a datagram, about a
  thousand sandboxes. `--resp-listen IP:PORT` speaks the Redis protocol over it:
  `AUTH` (the cluster secret), `PING`, `QUIT`, `GET`, `SET` with `NX`, `XX`, `EX`
  and `PX`, `DEL` and `EXISTS` of one key.
- A new sandbox goes to a node of the image's architecture that has room (at
  most four CPUs of sandboxes for each of the host's, twice its memory, 512 MiB
  of free disk) and the features it needs; `--node-cpus` and `--node-memory-mb`
  offer less than the host has. A node that lacks the image copies it from one
  that has it, without the parts that are zero.
- `GET /nodes` lists the members; `POST /nodes/NAME {"status":"draining"}` moves
  its sandboxes elsewhere. **Memory does not move**, as Apple's framework has no
  way to: a moved sandbox starts again from its disk, so its processes end. A
  paused one stays paused. One with a shared folder, a volume of the host or no
  disk of its own stays.
- A node that is not heard for some seconds has its sandboxes given up (the
  event's reason is `orphaned`), and ends them when it returns.
- Sandboxes, routes, teams, their keys, users, refresh tokens, what is known of
  templates, secrets, webhooks, and builds with their logs are in the store,
  sealed, and each member writes them to its own folder. Changing them needs a
  majority. A change holds its file for the whole cluster, starts from what the
  store has, and is taken only if the store still has that, so two changes at
  once from two servers are both kept. The store forwards events as they
  happen. Each member appends them to its own history, so a new member
  may have less than 30 days available.
- They are sealed with a key made from the cluster secret, which a member
  therefore has as soon as it can join. `MICROVM_SECRET`, where it is set, must
  be the same on every server. Each member keeps them in its folder as a single
  server does: values of secrets sealed, a webhook's signing secret not.
- A volume, a saved snapshot and a running build are on the server that made
  them, and the store says which: every server lists them, sends a request for
  one to that server, and puts a new sandbox that needs one there. Two volumes or
  snapshots of one name are refused. Their data is not copied, so it is out of
  reach while that server is away.
- A deleted team's sandboxes are ended on every server.
- For the operator, any server answers for all: `/admin/sandboxes` and their
  counts, `/admin/teams`, `POST /admin/teams/ID/sandboxes/kill`,
  `/admin/cluster` with every member, an hour of samples of their capacity and
  the last fifty changes of the members, and `POST /admin/sandboxes/ID/migrate
  {"nodeID":"…"}`, which moves one as draining does, to the named server or to
  one with room.
- Members' messages are signed with the secret, and requests between servers
  carry a proof made from it, but nothing is encrypted: use a private network or
  a tunnel.
- An answer about all servers is never short without saying so: a member that
  cannot be asked, or does not answer 200, is named in an `x-microvm-missing`
  header, and in `missing` where the answer is an object. The page says it above
  the list, and `microvm list --everywhere` (the sandboxes of every server, as
  the server on this computer tells them, at `MICROVM_API_URL`) on its error
  output.
- vibemon's published node API is at `/node/v1` under its own paths and shapes
  (its `ARCHITECTURE.md` 8.5), so that a driver written for it can work with
  these nodes. It takes the cluster secret as a bearer token, which then crosses
  the network as it is. Gossip and Raft here are our own: vibemon's servers and
  these cannot be in one cluster. No GPUs. Artifact and
  handover manifests hash each extent’s offset, length and data, followed by
  the file size. Integers are big-endian u64s as in vibemon’s `ExtentHasher`.
  Request a fresh manifest after upgrading from the little-endian format.
- A node has no list of teams and no keys. A member that checked a caller's key
  says for which team it asks, under its proof; a node asked directly with a
  key passes the request to a member that has them.

## Setup

On x86-64 Linux use Blood 0.0.23, a C compiler with static libc, GNU
coreutils and QEMU. Run `bash build.sh` to build `./microvm` with its
embedded Linux init. The [Linux keeper](#use-a-linux-guest-with-the-keeper)
takes a local x86 kernel. The kernel download described below targets arm64.

### Apple Silicon

The Mac build needs Rust's `aarch64-unknown-linux-musl` target (only
its musl library and linker) and a guest kernel. After building, `microvm kernel`
fetches the one that vibemon pins and checks its hash;
A kernel of one's own, such as `vmon-kernel-aarch64` from a vibemon release, goes
to `~/.local/share/microvm/kernel`, or where `MICROVM_KERNEL` says, and is taken
as it is.

If there is none at the usual place when a machine is started, the pinned one is
used from `~/.local/share/microvm/assets/`, where `microvm kernel` also puts it.
It is fetched there when it is missing or no longer has its hash;
`MICROVM_FETCH_KERNEL=0` turns that off.

    ./build.sh

Or build the kernel: `kernel/build.sh` makes Linux 6.12.123 (checked by hash)
from the arm64 defaults and `kernel/microvm.config`, with what containers ask
for built in (cgroups, overlay, netfilter, BPF) and FUSE for buckets, and fails
if an option does not survive. It runs on Linux; on the Mac, in a container:

    docker run --rm -v "$PWD/kernel:/k" debian:trixie sh -c 'apt-get update &&
      apt-get install -y make gcc libc6-dev bc bison flex curl xz-utils libssl-dev libelf-dev &&
      /k/build.sh /k/Image'
    MICROVM_KERNEL=$PWD/kernel/Image ...

It was built by cross compiling on x86-64 Linux. In QEMU `kernel/try-template.sh
mcp-gateway` then ran Docker 29.10.2 in it (overlay2, cgroup2), a container and
the MCP gateway; under Apple's framework it boots, but Docker has not been tried
there. The command above has not been run.

`build.sh` signs the program locally with the virtualization entitlement;
without it macOS refuses to start a machine.

## How it works

`start --mem-target MIB` (also `--mem-target-mib MIB`) sets the minimum
memory the guest keeps when it uses a balloon. After a few seconds with
nothing to do it keeps what it uses and 128 MiB more, and no less than MIB; the
rest goes back to the Mac until there is work again. With a kernel of
`kernel/build.sh`, the guest then also has a compressed swap (zram) of half its
memory, so programs can go on where they would run out; `kernel/test.sh` boots
such a kernel in QEMU and checks it. It is not vibemon's pager: the host does not
squeeze memory in use, the guest does, and only when it runs short.

Each machine has a keeper, `microvm hold`, which owns it and answers on a socket
in its folder (`keeper.blood`). `use.blood` is the other end of that socket:
commands, files and ports. `images.blood` and `recipe.blood` make the disks.
`serve.blood`, `http.blood` and the `api*`, `envd*` and `ports.blood` files are
the server; `native/serve.m` gives each connection a process of its own and does
the file work of volumes, which never goes through a link.
`wire.blood` is how they talk. `native/vm.m` starts,
saves and restores the machine through Apple's Virtualization framework.
`native/guest.c` is the first program in the guest: it mounts, asks for a network
address, runs commands and carries their input and output. Both are C because the
framework is Objective-C and Blood cannot link Linux programs on this Mac.

The guest is not trusted. A file copied out of it cannot land outside the folder
you name, not even through a link.

## Company OS guests

On Apple Silicon, `microvm vmm` accepts the invocation that
`crates/company-os-remote-exec` builds for a run with no shared checkout.
The provider supplies the kernel, initramfs, command line and private socket
directory. The VM has an entropy device and one named console port,
`vmon.gc4`. It has no disk, network adapter or host share. The socket opens
for one client after the guest's ready marker. Disconnecting ends the VM.
The provider's lifetime limit also applies during boot.

The guest exec server verifies each grant. The bridge passes the provider's
frames unchanged, including the guest clock update. The default provider
still uses `vmon`. Shared checkouts (`--remote-fs`) are rejected. The Linux
stand-in refuses `vmm` because it runs host processes.

To test the bridge after building, set `HSM_VMON_KERNEL` to the arm64 Linux
kernel and `HSM_GUEST_EXECD` to the static Linux arm64 Company OS exec server.
Run from this directory in the full repository with Rust's
`aarch64-unknown-linux-musl` target installed.

    node --test check-company-os.mjs

The test builds the repository's isolation probe and boots the real guest
with a temporary issuer. It checks grant rejection, the projection digest,
artifact upload, execution as UID 1000, network and filesystem isolation,
shutdown and socket removal. It drives the provider's wire protocol directly.

## Linux host and what a Mac cannot do

`native/linux_host.c` is the Linux backend: KSM, hugepages, TAP, conntrack,
copy-on-write RAM mappings, userfaultfd fills, VFIO, Landlock, seccomp and
cgroups. `native/windows_host.c` is the Windows Hypervisor Platform probe.

### Boot x86-64 guests

The foreground `x86` command drives QEMU with a serial console, a Q35
machine and a temporary overlay for a raw boot disk. Choose an accelerator
explicitly. The Linux default is KVM. A hardware error stops the boot.

```sh
./microvm x86 --accel kvm --disk /tmp/guest.raw --cpus 2 --memory 1024
./microvm x86 --accel tcg --kernel bzImage --initrd initrd --cmdline "console=ttyS0"
# In WSL, using Windows QEMU with Windows Hypervisor Platform enabled
./microvm x86 --accel whpx --disk 'C:\VMs\guest.raw'
```

Install `qemu-system-x86_64` or for WHPX `qemu-system-x86_64.exe`, or point
`MICROVM_QEMU` at the executable. QEMU reads paths in its own OS. The guest
has no NIC by default. On Linux, `--tap tap0` uses an existing interface.
On KVM, `--vfio 0000:02:00.0` passes a device already assigned to VFIO.
Supply one flag per function. Neither option configures the host. Only use
trusted guests with devices you intend to expose.

`MICROVM_TEST_ACCEL=tcg node --test x86.test.mjs` boots a generated serial
test image. Use `kvm` or `whpx` on the matching hardware to test that path.

### Use a Linux guest with the keeper

For a guest managed by `start`, `exec` and `cp`, select an x86-64 Linux
bzImage with initramfs, devtmpfs and 8250 serial built in. The production
build links `native/linux_vm.c` and embeds the static agent compiled from
`native/guest.c`. The agent uses COM2 for its private channel. QEMU and
the keeper communicate through a socket pair without an incoming port.

```sh
bash build.sh
export MICROVM_KERNEL=/path/to/bzImage
export MICROVM_X86_ACCEL=kvm MICROVM_BUSYBOX=/path/to/busybox-static
./microvm start demo --bare
./microvm exec demo -- /busybox uname -a
./microvm stop demo
```

Choose `MICROVM_X86_ACCEL=tcg` to emulate a CPU. A missing accelerator
fails the start. `MICROVM_BUSYBOX` adds an optional static binary at
`/busybox` for diskless guests. A local raw ext4 disk needs built-in
virtio-blk, ext4 and overlayfs drivers. Use `--bare` to omit the host's
working folder. Direct NICs, folder shares, RAM snapshots and memory
ballooning are rejected in this backend. Run the real keeper check after
`bash build.sh` with
`bash standin/x86-keeper.sh /path/to/bzImage /path/to/busybox-static`.
It verifies boot, command output, file transfer and shutdown.

### Linux SDK harness

Only use the test harness on a disposable Linux machine. It changes kernel
settings and runs a guest agent directly as a host process. Its build
command `bash standin/build.sh` substitutes `standin/vm.c` in a temporary
package and **replaces ./microvm with the test executable**. Never deploy
that executable. Run `bash build.sh` again for a production build.

The stand-in's SDK suite serves its own TLS origins and scopes their names
to the server's mount namespace. Set `MV_SDK_PREINSTALLED=1` after installing
`e2b@2.68.0` under `/tmp/sdk` to run `bash standin/try.sh sdk.mjs` offline.

## Not carried over

On a Mac, copying a running machine's memory lazily, sharing equal
memory, moving a machine's memory to another Mac and NVIDIA cards have no
counterpart. `tools/parity` lists every feature.

## Tests

On x86-64 Linux, use local kernel and BusyBox paths. These checks run
without elevated privileges and leave host kernel settings alone.

```sh
bash build.sh
blood test
MICROVM_TEST_ACCEL=tcg node --test x86.test.mjs
node --test --test-name-pattern='linux host C helpers' linux.test.mjs
bash standin/x86-keeper.sh /path/to/bzImage /path/to/busybox-static
```

The other Linux host tests write kernel settings with sudo. Reserve the
full Linux suite for a disposable machine.

On Apple Silicon run the Mac tests with

    ./build.sh && MICROVM_KERNEL=... node --test *.test.mjs

They start real machines. Those with disks need `mke2fs`, as images do:
`brew install e2fsprogs`. `standin/mac.sh` runs the official E2B client against
real machines, and `MV_DOWNLOAD=1 standin/mac.sh TEMPLATE...` builds, tries and
removes the known templates one at a time. `blood test` checks how recipes are
read.
`standin/check.sh` checks on a throwaway Linux machine what needs no Mac, in
four default parts that can be run one at a time (`server`, `clients`, `build`,
`stores`), and builds the known templates with Docker in three more
(`templates`, `interpreter`, `desktop`). The eighth part, `provision`, checks guest
setup on four distributions. `MV_RUN=COMMAND standin/all.sh` runs all eight in
parallel on fresh machines. It keeps a log per part under `MV_LOGS`.
For shorter runs, split `server` into `sdk` and `admin` and `clients` into
`cli`, `page` and `s3real`. For example, run
`MV_RUN=COMMAND MV_LOGS=logs standin/all.sh sdk admin cli page s3real`.
The stand-in changes system settings and runs programs as root. Use a
disposable Linux machine for each part.
`standin/cluster.sh` runs a cluster of several servers there.

The admin suite builds templates that run as `user`. The stand-in shares
the Linux host's account database, so a missing `user` and a locked password
database can prevent builds and later image tests from running. Use a fresh
machine with that account and passwordless sudo. From the repository root,
with the [E2B CLI](../e2b/README.md) and the `hsm-blood` template, run

    e2b run --template hsm-blood --minutes 17 --send tools/microvm -- \
      'cd tools/microvm && timeout -k 10 940 bash standin/check.sh admin'

This sends only the committed microVM package and destroys the sandbox
after the run. Check for `part admin: ran to its end, all passed`.
