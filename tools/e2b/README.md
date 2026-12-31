# e2b

Runs a command in new Linux sandboxes at [E2B](https://e2b.dev), then destroys
them. For work this Mac is too small for, or that must run on Linux.

    export E2B_API_KEY=...
    e2b run -- uname -a
    e2b run --template hsm-blood --send tools/flywheel -- 'cd tools/flywheel && blood test'
    e2b run --jobs 5 --get '/tmp/log=logs/{job}' -- './soak.sh $JOB_INDEX >/tmp/log'
    e2b ls
    e2b rm --all

One word after `--` is a shell command; several are a program and its
arguments. The exit code of one job becomes yours. Several jobs give 0 or 1.
125 means that a sandbox, a copy or the connection failed, 130 that you
stopped it.

## Offline builds

Every new sandbox denies outbound internet and public ingress. A separate
Linux network namespace gives the build and its children only loopback.
The template needs `/usr/bin/unshare` with user namespaces, `--map-current-user`,
`--keep-caps`, and the `ip` command. If setup fails the command does not run.
The older `--offline` flag is accepted for compatibility.

Choose a template with the compiler and dependencies already installed.
The shell disables Blood call logging and automatic downloads, sets Cargo
to offline mode and sets `OTEL_SDK_DISABLED=true` to suppress agent exports
even to a loopback collector. The host still uses E2B's API to create and
destroy sandboxes, submit commands and transfer inputs and results.

## What leaves this computer

Commands and explicit `--env` values go to E2B. Only `--send` uploads project
files, drawn from the selected Git revision (`--rev`). `--send .` is everything committed,
also business records. Changes to tracked files that are not committed yet:

    e2b run --rev "$(git stash create)" --send tools -- ...

The key goes to curl through a pipe, never into a file, a command line or a
sandbox. `--env` values stay in a private temporary folder during the run.

## What it costs

`run` prints an estimate from the prices of 2026-12-23. Sandboxes are destroyed
when the command ends, fails or is stopped with Ctrl-C. If this program is
killed, E2B destroys them after `--minutes`.

## How it works

`call.blood` makes the requests with curl. `wire.blood` reads the stream of a
running command (Connect protocol, JSON). `box.blood` is the life of a job.

## Not carried over from `scripts/e2b/sandbox.py`

Building templates, and its list of private folders: here you name what to
send instead. Both programs mark their sandboxes, so neither destroys the
other's.

## Tests

    blood test
    blood build -o e2b && node --test cli.test.mjs

They use a stand-in for E2B and need no key.
