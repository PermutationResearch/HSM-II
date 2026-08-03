# @hsm/agent-bindings

Node binding over the `hsm-agent-core` session handle (bead
`hsm-nanocodex-bindings-e5n`).

A session runs agent turns by calling a JavaScript function you supply. The
callback receives an instruction string and returns the final message.

## Requirements

- Node >= 20
- A Rust toolchain, to build the native addon. There are no prebuilt binaries
  yet — see [Distribution](#distribution).

## Build

```bash
cargo build -p hsm-agent-bindings --features node            # debug
cargo build -p hsm-agent-bindings --features node --release  # release
```

The `node` feature is off by default so a plain workspace build needs no Node
toolchain.

## Use

```js
import { openAgentSession } from '@hsm/agent-bindings';

const session = openAgentSession((instruction) => `handled: ${instruction}`);
console.log(await session.prompt('summarise the incident'));
```

The addon is located automatically: `target/release` is preferred over
`target/debug`, and `HSM_AGENT_ADDON` overrides both. Pass an explicit path as
the first argument if you would rather resolve it yourself.

### The callback must be synchronous

The kernel blocks a worker thread waiting for the turn's reply, and resolving a
promise would need the same thread that is blocked. A callback returning a
promise fails that turn with a clear message rather than handing back
`"[object Promise]"`.

A callback that *throws* fails only that turn — the session stays usable. This
is not automatic: napi converts the return value on the JS thread, and an
exception pending there aborts the whole process, so `index.mjs` catches it
before napi can see it.

### Your process will exit normally

A session does not keep the Node event loop alive, so you do not have to close
anything. A turn that is still running does keep it alive, so the process will
not exit out from under work in progress.

## Tests

```bash
npm test
```

Three suites, and they cover different things:

- `node-smoke.mjs` — the native surface: ordering, event JSON, poll status,
  error codes. Ends in `process.exit`.
- `exit-smoke.mjs` — that a consumer which merely finishes terminates on its
  own. It contains no `process.exit` **by design**: adding one would defeat the
  test, and that is exactly how the hang it guards against went unnoticed.
- `resolver-smoke.mjs` — addon resolution and staging. No native load, so it
  runs on any platform without a build.

## Distribution

`private: true` on purpose. The package is consumable from the workspace today
(`file:` reference or a workspace protocol), but publishing to a registry needs
a decision that has not been made:

- **build-on-install** — a `postinstall` running cargo. Simple, but every
  consumer needs a Rust toolchain.
- **prebuilt per-platform artifacts** — what napi's own tooling targets, via
  optional platform packages. Best for consumers, most CI to maintain.
- **internal only** — never published; consumed from the workspace.

The resolver already handles the part these share: cargo emits
`lib*.dylib` / `lib*.so` / `*.dll`, Node will only load `*.node`, and the
library has to be staged under a name cargo never produces.
