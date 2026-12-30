# abhost-client

This Blood client runs an operator-selected [ABHost](https://github.com/stencil-hq/abkit/blob/a22a7b3c1d17671c7da7a403e261905cd0d561bc/ReadMe.md) on Linux or macOS. It uses the [framed browser protocol](https://github.com/stencil-hq/abkit/blob/a22a7b3c1d17671c7da7a403e261905cd0d561bc/docs/protocol.md) over a pair of pipes. Supply an absolute path to a trusted local installation. Only automate pages you have permission to use.

## Build and use

From `tools/abhost`, use Blood 0.0.23. The local executable is `./abhost`. The tools installer names the command `abhost-client`.

```sh
blood build -o abhost
./abhost --host /path/to/engine/ABHost
./abhost --host /path/to/engine/ABHost \
  --request '{"op":"open","url":"about:blank"}' \
  --request '{"op":"blocks"}'
```

The first output line contains the host's welcome, including its capabilities and revision. With no operations the client then closes the host. Every `--request` supplies a browser operation object. The client assigns a sequential ID, waits for the matching reply and writes that JSON envelope as one line. A host error, invalid frame, missing capability, timeout or unsuccessful host exit produces diagnostics on standard error and a nonzero exit. Check the exit status even if earlier operations succeeded.

Use `--stdio` to read more operations from standard input, one JSON object per line. A controller can read the `browser.ok.block` value returned by `open` and use it in later commands. End input to close the session. Each invocation starts fresh, with ABHost's default temporary profiles. The client does not request system clipboard access or start an inspector.

```sh
printf '%s\n' '{"op":"open"}' '{"op":"blocks"}' |
  ./abhost --host /path/to/engine/ABHost --stdio --min-revision 1 --timeout-ms 30000
```

The deadline covers the entire session, including time waiting for input. It defaults to 30 seconds and accepts 1 to 3,600,000 milliseconds. The default minimum revision is 1. Set it to 2 for full-page captures that depend on document-coordinate cropping. Frames follow the host's 256 MiB limit.

## Scope and tests

The client implements hello and serial browser request/reply transport. The separately installed engine supplies the actual browser operations. Engine builds, concurrent requests, native presentation, persistent profiles, MCP and host installation are outside this client.

```sh
blood test
node --test abhost.test.mjs
ABHOST_BIN=/path/to/engine/ABHost node --test abhost.test.mjs
```

The first Node run uses a local fixture that splits frames and exercises refusals, malformed replies and process failures. Setting `ABHOST_BIN` adds a real-host test that opens and lists a blank page without contacting a website.

For an isolated Linux x86_64 check, build `./abhost` and run `bash test-linux.sh`. It verifies the pinned ABKit archive against the expected SHA-256 before extraction, runs the real-host smoke test in a temporary directory and cleans up the extracted files.
