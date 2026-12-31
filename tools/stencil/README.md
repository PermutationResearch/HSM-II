# Local Stencil tools for Blood

Run from the checkout root. The utilities live in `.cache/stencil-tools/bin`.
The runner checks the selected executable against a local build manifest and
starts it in a network sandbox. Direct execution of cached files skips this
protection. The checksum detects changes since build time. Source identity
comes from the pinned Git commit.

```sh
tools/stencil/run bgrep 'session' tools/roam
tools/stencil/run bcsv count deliveries.csv
tools/stencil/run stencil group status deliveries.csv
tools/stencil/run stencil duplicates delivery_id deliveries.csv
tools/stencil/run stencil image ./checkout.exe
node --test tools/stencil/tools.test.mjs
```

Use a local mirror containing Blood v0.0.23 at
`f3fc22cb0beab5bef698feaf274a7d472deb61af` and the guarded seed compiler.
Set `BLOOD_SRC` to that mirror and run `bash tools/stencil/build.sh` to
rebuild. The build uses the upstream license and notices, the 19 first-party
apps in the build list, and the local Blood inspector. The inspector accepts
UTF-8 RFC 4180 tables, rejects inconsistent row widths and duplicate key
headers, and reports counts in original encounter order. Image inspection
reads build metadata without launching the program. Use the project skills
under `skills/stencil-*` for worked examples. Agent lists them in `agent rules`.

## Privacy on macOS

`Blood-Local.command` launches the installed app with separate Terminal
and Keep state. It blocks IP sockets, including loopback, for that process
and children. Local Unix sockets remain available. The local launcher works
with local shell sessions. Requests to a provider, Pi Roam sharing and local
TCP servers need the regular app. This does not restrict other applications
or brokers running outside the sandbox. Terminal history, local state and
files are still written to disk.

The normal Terminal has no scheduled omp download. A manual
`bterm ctl omp install` or `check` can download a release. Git update
notifications require both a configured checkout and an explicit
`update_check` setting. On a Mac with a managed Agent, the terminal updater
leaves that launcher alone. The private Agent omits the OTLP exporter.
Use `login --status` to explicitly query external sign-in tools.

## Compiler maintenance

`compiler-macos.sh MIRROR NEW_DIRECTORY` stages the pinned 0.0.26 compiler
using the existing guarded 0.0.23 seed on this Mac. It disables call recording
at the source, adapts four borrowed loops for the seed, and invokes the
result through the existing offline guard. Keep the engine non-executable.
The standard library store must be beside it. Keep both versions behind
the same network guard and retain the existing E2B checks in their launchers.

The optional `blood-select.sh` dispatcher recognizes the 0.0.23 pins used
by these ports. 0.0.26 refuses older manifest pins by default. The dispatcher
requires two guarded launchers. It never installs a toolchain. Validate the
version from both a pinned project and an unpinned directory before updating
the default. No downloaded compiler executable or Bloodbag package is needed.
