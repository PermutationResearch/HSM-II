# Optional IDA host broker

This local-only broker lets multiple processes attach to one headless IDA host
for an existing `.idb` or `.i64` file. It is not part of the Company OS product
spine and does not write the Company OS ledger. An operator must install and
license IDA separately.

Create a private socket directory and start the broker:

```sh
mkdir -m 700 -p "$HOME/.local/share/companyos-ida"
companyos-ida-broker serve \
  --socket "$HOME/.local/share/companyos-ida/broker.sock" \
  --root "/absolute/approved/database-directory" \
  --ida "/absolute/path/to/idat"
```

Client calls use one JSON object per line over the Unix socket. The CLI uses
the same protocol:

```sh
companyos-ida-broker open --socket "$HOME/.local/share/companyos-ida/broker.sock" --path "/absolute/approved/database-directory/sample.i64"
companyos-ida-broker info --socket "$HOME/.local/share/companyos-ida/broker.sock" --host HOST_ID --lease LEASE_ID
companyos-ida-broker renew --socket "$HOME/.local/share/companyos-ida/broker.sock" --host HOST_ID --lease LEASE_ID
companyos-ida-broker release --socket "$HOME/.local/share/companyos-ida/broker.sock" --host HOST_ID --lease LEASE_ID
```

`host.open` returns a random `host_id` and `lease_id` and says whether it reused
an existing host. Every open of the same canonical path attaches to that host.
Calls through its IDAPython bridge are serialized by the IDA process. The first
lease opens the host; the last release stops it. Leases expire after 120 seconds
unless renewed or used by `host.info`. The embedded bridge exits after 180
seconds idle if the broker dies. Renewal checks that the bridge is responsive,
which also resets its idle timer. A restart does not recover prior leases.

The RPC methods are `broker.ping`, `broker.shutdown`, `host.open`, `host.info`,
`host.renew`, `host.release`, and `host.list`. Requests have `v: 1`, a string
`id`, `method`, and `params`; replies echo `id` and carry `ok` plus either
`result` or `error`. Frames are capped at 1 MiB. The broker accepts only the
same local user via peer credentials, requires a private socket directory, and
opens regular IDB files under the configured root. It exposes only read-only
`info` through IDAPython; it does not accept arbitrary Python or mutate the
database through RPC. Opening an IDB can still cause IDA itself to update it.

There is no Company OS admission or receipt integration yet. Any future
Company OS tool or adapter invoking this broker must first take the normal
tenant, task, policy, and effect-admission path and record its own receipt.
