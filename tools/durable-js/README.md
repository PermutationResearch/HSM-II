# durable-js

Run a trusted JavaScript or TypeScript file, checkpoint its heap and stack,
and continue in another process. The Blood CLI uses the [dquickts
runtime](https://github.com/stencil-hq/dquickts/tree/6a051e88d97c0c9fdeb8c204b97d14d641ccf557)
through a small C binding. The engine is a native dependency. There is no
source replay on resume.

## Build and test

Run these commands in `tools/durable-js` with Blood 0.0.19, a C compiler,
make, ar, tar, curl and shasum.

```sh
./build-native.sh
blood build -o durable-js
node --test runtime.test.mjs
```

The build checks the source archive against its pinned SHA-256 and compares
the upstream license with [native/LICENSE](native/LICENSE). For an offline
build, set `DQUICKTS_ARCHIVE` to the absolute path of the same tarball.
The compiler builds without experimental Temporal and Intl.

## Keep an interactive session

Start `./durable-js repl session.snap` and enter one JavaScript or TypeScript
statement per line. Each successful cell saves the heap. Exit with `.exit`
or EOF, then run the same command again to restore the session. An error
ends the process and keeps the last successful checkpoint. A call to
`pause()` saves the suspended stack and exits for `resume`.

## Save a call

```sh
cat > job.ts <<'JS'
function greet(count: number) {
  print("waiting");
  const name: string = pause();
  print(name, count + 1);
}
greet(41);
JS
./durable-js run job.ts --save waiting.snap
./durable-js resume waiting.snap --value Ada --save done.snap
```

The first process prints `waiting` and reports suspension on stderr.
The second prints `Ada 42`. Omitting `--value` supplies JavaScript
`undefined`. A resumed program can pause again. Reusing the same output
path replaces the checkpoint atomically on success. To branch a computation
keep the input file and write each result to a separate path.

An idle checkpoint retains global bindings. For example, after the two
commands above, a new script containing `greet(9)` can run via
`./durable-js run again.js --from done.snap --save next.snap`.

Use `--branches 100000 --save loop.snap` on `run` or `resume` to request
suspension after a branch budget. The engine polls at safe points, so this
is approximate. A budget is neither a timeout nor a sandbox. Only synchronous
stacks supported by dquickts can suspend.

## Incremental checkpoints

Use a fresh base file for the common initialization. Initialization must
finish without suspending. Each delta contains the
changes since that base. To restore a delta, provide the original base and
the single delta you need.

```sh
echo 'let n: number = 40' > init.ts
echo 'print(++n, pause())' > work.js
echo 'print(++n)' > check.js
./durable-js run init.ts --make-base --save base.snap
./durable-js run work.js --base base.snap --save waiting.delta
./durable-js resume waiting.delta --base base.snap --value done --save done.delta
./durable-js run check.js --base base.snap --from done.delta
```

The final commands print `41 done` and `42`. Keep the base unchanged.
Creating a base resets the random seed and clock origin on restore. The
runtime retains base objects while attached, including weakly held objects.
Use ordinary full checkpoints when these differences matter.

## Boundaries

Use only trusted scripts and checkpoints created with the same build and
architecture. A snapshot contains program data and executable state. Keep
it private. The host exposes `print` and `pause`, drains pending JS jobs
and evaluates a single global script. It does not provide Node or Bun APIs,
module resolution, an interactive editor or Rust bindings.
