# ZeroN run admission: wait for Company OS, name the real cause

Desktop-side half of the fix for:

```text
harness protocol error: Company OS run admission failed: error sending request
for url (http://127.0.0.1:3847/api/company/companies/<id>/agent-runs)
```

That text means no HTTP response came back at all. The server-side half
(bind `:3847` before startup work; turn handler panics into HTTP 500) is in
`src/bin/hsm_console.rs` and `src/console/mod.rs`. The desktop still has to
handle the gap while `hsm_console` is crashed or being restored by launchd.

The desktop source lives in the git-ignored local fork
`external/company-os-desktop`, so this module is delivered here to copy in.

## What `admission_retry.rs` does

- `send_admission(client, policy, replay, send)` sends the request. On a
  transport failure it polls `GET /api/company/health` (public, 200 once the
  API and Postgres are up) with 200 ms to 2 s backoff for up to 30 s, then
  sends again, up to 3 attempts.
- A refused connection is always retried, because it never reached the
  server. A connection dropped after sending is retried only with
  `Replay::Idempotent`, meaning the body carries a fixed `external_run_id`,
  which the server deduplicates.
- Any HTTP response, including 4xx and 5xx, is returned unchanged. Only
  transport failures are handled here.
- On give-up, the error message includes the full source chain:
  `Company OS did not become ready after 3 attempt(s): error sending request
  for url (...): client error (Connect): tcp connect error: Connection refused`.
- `error_chain(&e)` is that formatter on its own. Use it anywhere a
  `reqwest::Error` is shown to the operator. `{e}` and `{e:#}` on a raw
  `reqwest::Error` both stop at "error sending request for url (...)".

## Wiring it into `zeron-harness`

1. Copy `admission_retry.rs` to `external/company-os-desktop/crates/harness/src/`
   and add `mod admission_retry;` to that crate's `lib.rs`. It needs async
   `reqwest` 0.12 and `tokio` with the `time` feature. If the harness uses
   `reqwest::blocking`, the loop needs a blocking variant.
2. Find the call site:
   `grep -rn "run admission failed" external/company-os-desktop/crates/harness/src`.
3. Replace the bare send with:

   ```rust
   let policy = admission_retry::ReadinessPolicy::for_api_base(&api_base);
   let replay = admission_retry::Replay::Idempotent; // body carries external_run_id
   let response = admission_retry::send_admission(&client, &policy, replay, || {
       client.post(&url).bearer_auth(&token).json(&body).send()
   })
   .await
   .map_err(|err| format!("Company OS run admission failed: {err}"))?;
   ```

   Use `Replay::NotIdempotent` if that body has no `external_run_id`.
4. Keep the existing handling of `response` (status checks, JSON parsing).

## Verify on the Mac

- `cargo test -p zeron-harness --lib admission_retry` (4 tests: late start
  admits exactly once; never-up names "Connection refused"; HTTP 400 is not
  retried; a dropped non-idempotent send is not resent).
- Live: stop `hsm_console`, send a prompt, and start `hsm_console` again
  within 30 s. The run should proceed instead of showing the error.

In the cloud session the module passed 4/4 against axum 0.7.9 and reqwest
0.12.28 (the versions in `Cargo.lock`), with clippy and rustfmt clean.
Breaking the retry, the source chain, or the idempotency guard each turned
one test red. Breaking the HTTP-error passthrough made a test hang, not pass.
It has not been compiled inside the desktop fork.
