# Blood grouped commits

This is the local optimized Blood 0.0.26 jobs and values server. The eight
build inputs match the optimized and profiled services. The exclusive writer
uses SQLite WAL with FULL synchronization. It stages ready requests from
one poll, commits together, then sends replies. The HTTP and SQLite package
edits apply to a private build directory only.

Build from a local Blood mirror with the pinned v0.0.26 tag. From this directory
run the following commands with a new work directory and local fixture database.

```sh
work=$(mktemp -d)
bash build.sh "$BLOOD_REPO" "$work/build" "$work/blood-durable"
BLOOD_DURABLE="$work/blood-durable" node --test server.test.mjs
"$work/blood-durable" 17819 "$work/service.sqlite"
```

For optional monitoring, run the following pipeline in another terminal.
Use a dedicated server per profile. The server listens on IPv4 loopback.
Other local processes can read and write it. There is no authentication.
Only use it on a trusted machine. Keep commands, prompts, credentials and
personal data out of the API. Nothing starts automatically.

```sh
blood-agent sessions daemon | node session-counts.mjs 17819
```

The adapter sends the number of active session owners and keeper units
to `/v1/values/session-counts` and prints each acknowledged change. GET
returns the last reported counts, which can be stale after the feed stops.
The private native board remains authoritative. Check live leases with
`blood-agent sessions owners`. The server also supports PUT and GET on
`/v1/jobs/{id}` and POST to its `/claim` and `/complete` routes. It stores
work items and never executes the payload. It does not replace OMP RPC.
Keep the SQLite database and WAL sidecars together across restarts.
