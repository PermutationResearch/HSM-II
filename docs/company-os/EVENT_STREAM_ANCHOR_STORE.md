# Independent event-stream anchor store

`company_export_event_stream_head(company_id, aggregate_kind, aggregate_id)`
produces the deterministic head of a canonical immutable event stream. The
database can record and verify an imported receipt, but a database owner who
can rewrite both the event rows and the receipt rows cannot provide independent
retention by itself.

`scripts/event-stream-anchor-store.mjs` is the reference operator-side
adapter. It keeps a separate `anchors.ndjson` file and:

- appends only; an existing namespace/reference or request identity cannot be
  rebound to a different head;
- fsyncs every record and chains each record to the previous entry with
  SHA-256;
- serializes writers with an exclusive lock, so concurrent anchors cannot
  produce a torn or forked local chain;
- verifies the complete chain before reading or appending, detecting modified,
  reordered, duplicated, malformed, or torn evidence. A clean suffix
  truncation needs an outside witness (for example WORM object versioning);
  no hash chain can distinguish that from a store that never received the
  suffix; and
- returns the `company_os.external_event_stream_anchor.v1` receipt accepted by
  `company_record_event_stream_anchor(...)`.

Example:

```sh
node scripts/event-stream-anchor-store.mjs append \
  --store /var/lib/company-os-anchor-store \
  --head /tmp/event-stream-head.json \
  --namespace company-os-prod \
  --reference task-state/2026-08-10T14:00:00Z \
  --request-id 44444444-4444-4444-8444-444444444444

node scripts/event-stream-anchor-store.mjs verify \
  --store /var/lib/company-os-anchor-store
```

The store directory must be owned and retained by an authority independent of
the PostgreSQL writer. The file adapter proves the contract and is suitable
for a separately managed host or volume; production deployments should put
the same receipt/proof contract behind WORM object storage, a notarization
service, or another independently administered retention boundary. A local
directory on the same host as PostgreSQL is not, by itself, independent
evidence.

Focused contract evidence:

```sh
node --test scripts/event-stream-anchor-store.test.mjs
```
