# issues

Watches GitHub and Forgejo repositories. It sorts new issues, has faults mended by
[`code-agent`](../agent/README.md), answers questions, reads pull requests, and
follows what is said afterwards. Everything it wants to say or change on a repository
waits as a draft: **you read it and type `yes`, or it is never posted.**

The [comparison](../parity/roboomp.md) lists differences from RoboOMP.

    issues watch owner/name --dir ~/code/name --profile npm
    issues setup                 # what is missing, and how to get the news
    issues serve                 # do the work, and show a page
    issues drafts                # what waits for you
    issues post ID               # read it, type yes

You need `git`, `code-agent` and `checkout`. GitHub needs `gh` (signed in).

## Forgejo

    issues watch owner/name --dir ~/code/name --forgejo forge.example.org
    issues look --all --only owner/name

For access, put a single HTTP header of the form
`Authorization: token TOKEN` in `$ISSUES_HOME/forgejo-forge.example.org.header`
with mode 0600. The default home is `~/.local/state/issues`. All Forgejo API
calls use this file with curl over HTTPS. Keep the file outside the clone.
Use a host name without a scheme or path, optionally followed by a port.
Choose one host per owner/name in an Issues home. Use a separate home when
watching the same repository name on another host.

Issues reads the repository permissions before posting and translates labels
to numeric IDs. A pull review checks the commit before it sends line notes.
Post Code Agent runs with `issues post ID` to use the draft's original host.
Use an HTTPS or SSH Git origin for that host. The GitHub Actions release
workflow and image-branch uploads are GitHub-only. Forgejo uses direct access
and does not use the GitHub proxy.

## What happens

| At GitHub                                          | Here                                                                                                                                   |
| -------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| An issue is opened                                 | It is compared with all others and sorted: bug, wontfix, documentation, enhancement, proposal, question, invalid or duplicate          |
| ... a bug, or a wrong text                         | `code-agent issue` shows it with a failing test, mends it and runs your check. The draft is a pull request                             |
| ... a wish                                         | An answer; or built like a bug, with `wishes` on or once the owner or a maintainer says so                                             |
| ... anything else                                  | The draft is an answer with labels. A duplicate names the original and is closed                                                       |
| Somebody writes on it, or on our pull request      | An answer, a second look, or nothing. A change, or stopping, only for the owner, members, collaborators, `maintainers` and `reviewers` |
| A pull request is opened or leaves the draft state | The draft is one review with notes on its lines, a rank and labels. It is refused if a new commit came since                           |
| An issue or pull request is closed                 | Its drafts are dropped and its checkout goes, unless that holds work that is nowhere else                                              |
| A release run fails (`release` is set)             | The cause is mended in a normal pull request. Once that is merged, a draft moves the release's tag there, if nobody moved it meanwhile |
| A question was answered and stays quiet            | After `quiet_hours`, a draft that closes it, unless there was a reply or a thumbs down                                                 |

A wish is built only on the word of the owner or of somebody in `maintainers`.
A program in `reviewers` is followed on our pull requests and never starts one.
Before running a watched clone, use `issues project owner/name` to list launch
inputs, or add `--next` for a read-only Flywheel suggestion. The report uses the
watched path and the Blood Agent chosen by `AGENT_BIN`, then `CODE_AGENT_BIN`,
then `code-agent`. Use matching builds. See [project inspection](../agent/README.md#before-opening-an-unfamiliar-project).

Jobs set `AGENT_PROJECT_MODE=isolated` so interactive extension and MCP approvals
cannot authorize a bot. Review and synchronization refuse changes to `.issues.json`,
`.agent/`, `.agents/`, `.omp/`, recognized MCP and language server or debugger
manifests, checkout rules and Flywheel gate policy before opening a review
checkout. Both sides of a rename count. The refusal itself is a draft.

A maintainer can order something with a comment that starts with `/agent`:

    /agent use a flag for it
    /model opus /thinking high

`/thinking` takes `off`, `minimal`, `low`, `medium`, `high`, `xhigh` and `max`,
and also `none`, `no`, `min`, `lo`, `med`, `hi` and `xhi`. Another word is left.

## Where the news comes from

- **We ask.** Set `look_minutes`, such as 5. No public address is needed.
- **GitHub tells us.** Forward only `/webhook` or `/webhook/github` through your
  tunnel. `issues hook owner/name https://NAME/webhook` adds it at GitHub after
  a `yes`. Both paths verify the signature before reading the delivery ID.
  Keep the operator page private.

For signed events with `X-GitHub-Delivery`, the server returns HTTP 202 with
the delivery ID, admission state (`queued` or `skipped`), event ID when
available and a message. It records this decision under `ISSUES_HOME/deliveries`.
Redelivery, even after restart, cannot start more work. The RoboOMP-compatible
path `/webhook/github` requires the ID. The original `/webhook` path still
accepts events without it and deduplicates them by event alone.

Use `issues replay DELIVERY` for an inactive, admitted delivery or
`issues retry ID` for an event. Replaying a delivery never publishes its draft.
`/healthz` checks liveness and `/readyz` returns 503 if the current settings
cannot be loaded.

Both give the same event the same name, so using both does nothing twice. Only
the webhook sees that an issue was opened again. `issues look --all` takes in all
open issues and pull requests.

## Settings

`~/.local/state/issues/config.json`; `$ISSUES_HOME` moves the folder. It is read
again for each piece of work.

| For all                              | Default  |                                                                                 |
| ------------------------------------ | -------- | ------------------------------------------------------------------------------- |
| `port`, `look_minutes`               | 8717, 0  | Where `serve` listens, and how often it looks at GitHub itself                  |
| `parallel`, `light`                  | 8, 2     | Slots for work, and beside them for sorting and reading. `parallel` 0 holds all |
| `call`                               | `/agent` | How an order starts                                                             |
| `hours`, `strangers`, `contributors` | 1, 3, 10 | How many things one person may cause in that time. Trusted people have no limit |
| `proxy`                              |          | Where `issues proxy` listens. `$ISSUES_PROXY_URL` says the same                 |
| `downloads`                          | false    | Let `mise` and `rustup` download what is missing                                |
| `reclaim`                            | true     | Delete what an idle checkout can make again                                     |

One thing at a time is done for each issue, in the order it came. Sorting an
issue and reading a pull request take a `light` slot, where `cargo` may not
compile: work that needs it is done again in a slot of `parallel`, and so is the
building that a sorting leads to. Cleanups start no model and wait for no slot.

| For each repository                                                    |                                                                                                                                                                                   |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `profile`                                                              | How it is built and tested: `rust`, `python`, `npm`, `bun`, `go`, or one of your own `profiles`                                                                                   |
| `check`                                                                | Must pass, besides the new test                                                                                                                                                   |
| `gates`: `[{"name": "lint", "run": "make lint"}]`                      | More that must pass. `when` (files) and `script` (in package.json) say where it fits; `"changes": true` is for a formatter, whose changes go into the pull request                |
| `prepare`, `with`                                                      | A command for a new checkout, such as `npm ci`; folders to take along, such as `target`                                                                                           |
| `ledger`                                                               | Enter each issue that is worked on in the [Flywheel](../flywheel/README.md) ledger of the clone, claim it, note the change and its pull request, and close it once that is merged |
| `own`                                                                  | Read more `gates`, `prepare` and `with` from `.issues.json` in the default branch                                                                                                 |
| `engine`, `model`, `url`, `second`, `network`                          | As for `code-agent`. With `models`, each piece of work takes one of them                                                                                                          |
| `think`                                                                | `high`. Also a level as above, `auto`, or `""` for the engine's own way                                                                                                           |
| `budget`, `minutes`, `release_minutes`                                 | 2, 40, 60. For each call of `code-agent`: an issue takes two calls, sorting and mending                                                                                           |
| `maintainers`, `reviewers`, `skip`                                     | Who may give orders, whose reviews are followed, whose pull requests are not read                                                                                                 |
| `review`, `wishes`, `quiet_hours`, `release`, `tag`, `release_rounds`  | `true`, `false`, 4, none, `v`, 5. A failed run is a release if its commit message starts with `release`, or if we moved a tag there                                               |
| `labels`: `[{"name": "linux", "when": "only on Linux"}]`               | Labels besides the kind, with a `color` if you like. `issues labels owner/name` makes them and sets them right                                                                    |
| `ranks`: `["merge", "touch up", "decide", "later"]`                    | Labels for pull requests, the best first                                                                                                                                          |
| `protect`: `[".github", "deploy.sh"]`                                  | A review names these if they are changed                                                                                                                                          |
| `template`, `wish_template`: `["## Cause", "## Fix"]`                  | Headings that the text of a pull request must have                                                                                                                                |
| `ask`, `assign`                                                        | Who is asked to review our pull requests, and who is assigned                                                                                                                     |
| `author`: `"Robo <robo@example.com>"`                                  | Who the commits are by, instead of you                                                                                                                                            |
| `parallel`                                                             | How much is worked on at once here                                                                                                                                                |
| `eyes`                                                                 | Offer to put eyes on what came in                                                                                                                                                 |
| `max_image_bytes`                                                      | The largest picture that goes along with a text, 8388608 if nothing is said                                                                                                       |
| `toolchains`, `env`                                                    | See "The project's tools" and "Cache folders"                                                                                                                                     |
| `shared_caches`, `private_caches`, `reclaim_dirs`, `reclaim_max_depth` | See "Cache folders"                                                                                                                                                               |
| `artifact_caches`                                                      | See "Saved build output"                                                                                                                                                          |
| `rules`                                                                | What else the model should know when it sorts and answers. Another one stands beside `repos`, for all                                                                             |

To use a gateway, name it under `providers` in the
[settings of `code-agent`](../agent/README.md), and set `engine` to `local` and
`model` to `NAME/provider/model`.

A profile holds the same names as a repository, and may have a `profile` itself:

    {"profiles": {"mine": {"profile": "rust", "budget": 5}},
     "repos": [{"name": "o/r", "dir": "/code/r", "profile": "mine"}]}

What a gate finds that was broken before is left out by hand, once:
`issues do owner/name#12 --skip lint`. The draft says so.

Our words to the model and to others can be replaced by files:
`prompts/NAME.md` beside the settings, or `prompts/owner__name/NAME.md`, where NAME
is `sort`, `hear`, `rank`, `duplicate` (`{{number}}`, `{{answer}}`), `protected`
(`{{files}}`) or `quiet`.

## Pictures

A comment or pull request text may name a picture of its checkout,
`![after](docs/after.png)` or `<img src="docs/after.png">`. Allowed are png, jpg,
jpeg, gif and webp whose content fits the name, inside the checkout, up to
`max_image_bytes`. One that may not go holds back the whole post.

GitHub has no public way to attach a picture to a comment. So the files are
committed to a branch of their own, `issues-images/...`, of the repository, or of
your fork of it if you may not write there, and the text links them. The draft
shows the text as it will be and says that **the pictures become public with it**.
Nothing is uploaded before your `yes`. The branch stays; delete it when the
pictures should be gone. A review carries no pictures. A new file that Git does
not ignore is also part of the change, so let screenshots go to an ignored folder.

## The login in a second program

By default `gh` and `git` on this computer use your login. With a proxy, one
program alone holds it:

    ISSUES_PROXY_KEY=... issues proxy            # this one is signed in; port 8718
    ISSUES_PROXY_KEY=... ISSUES_PROXY_URL=http://127.0.0.1:8718 issues serve

Both need the same long random `ISSUES_PROXY_KEY`, from the environment only; the
model's commands get a clean environment. The proxy has its own settings (give it
its own `$ISSUES_HOME`) and answers only for the repositories in their `repos`,
and only for the calls `issues` and `code-agent` make. It pushes `agent/`
branches, and release tags with a lease; never anything else, never by force. It
fetches and pushes through a bare copy of its own (`$ISSUES_MIRRORS`), so the
settings and hooks of the clone are not used while the login is at hand. That
means the project's push hooks do not run. Calls older than 30 seconds are
refused. `--open` listens to other computers; keep that to a private network,
since the calls are signed but not encrypted. `$ISSUES_PROXY_FORGE` is the start
of the repositories' addresses, `https://github.com` if unset.

The other side's `gh` and `git` are small stand-ins in `$ISSUES_HOME/shim` that
send what needs the login to the proxy. Both sides must see the clones at the
same paths.

## The project's tools

    "toolchains": {"tools": {"uv": "0.5.1"}, "rustup": true,
                   "append_shims": {"node": "bun"}}

The versions are read from `.tool-versions`, `.nvmrc`, `.node-version`,
`.python-version`, `.go-version`, `.bun-version`, `.ruby-version`, `go.mod`,
`package.json` (`packageManager`) and `rust-toolchain(.toml)` of the default
branch, and `tools` stands before them. They are got with `mise`, and Rust with
`rustup`, if those are installed. Without `"downloads": true` nothing is
downloaded: what is installed already is used. `prepend_shims` and
`append_shims` give programs further names, before the `PATH` or behind it. All
of this is on the `PATH` of the runs only.

## Cache folders

    "shared_caches":  [{"name": "cargo", "path": "~/.cache/issues/cargo", "env": "CARGO_HOME"}],
    "private_caches": [{"name": "bun", "relpath": "bun", "env": "BUN_INSTALL_CACHE_DIR"}],
    "env":            {"UV_LINK_MODE": "copy"},
    "reclaim_dirs":   ["node_modules", ".venv"]

The model's commands may write their checkout and scratch folder only. A shared
folder may be written too, by every run. With `"per_slot": true` each slot has a
folder of its own in it, as the `rust` profile does for `CARGO_TARGET_DIR`. A private one is a folder of its own
for each run, and `$XDG_CACHE_HOME` points beside it. After each piece of work
the scratch folder with the private ones goes, and the folders of
`reclaim_dirs` that Git ignores, down to `reclaim_max_depth` (4). `prepare` runs
again before such a checkout is gone on with. `serve` clears what was left when
it starts. `"reclaim": false` keeps it all.

A shared folder is written by runs of different issues: a hostile one could put
something there for the next. Share what a tool checks itself.

## Saved build output

    "artifact_caches": [{"name": "native", "key_paths": ["crates", "Cargo.lock"],
        "output_dir": "native/out", "required_globs": ["*.node"],
        "build_command": "make native", "build_on_miss": true}]

The key is made of the Git hashes of `key_paths`, the system, and the recipe.
After a run that ended well, the files of `output_dir` that fit are saved under
the key of what the checkout holds then. The next checkout with the same key
gets them, copy on write where the file system can. All `required_globs` and
`required_files` must be there, or nothing is kept. `build_on_miss` builds what is
missing before the model starts, and `issues warm [owner/name]` does it ahead;
the build runs confined like the model's commands, so it may need `network`.
The oldest go beyond `max_entries_per_repo` (8) and `max_bytes` (4 GiB, the
newest of each repository stays). `seed_dir` is a folder with built files and
`trees.txt` (`git cat-file --batch-check` of `key_paths`), such as an image
brings. With `own`, `.issues.json` may name caches too.

## Containers

`docker/` has two containers of one image, as `roboomp` has: `proxy` holds the
login, `issues` serves and runs the model and has none. Nothing is pushed to a
registry.

    cd tools/issues/docker
    ./build.sh                     # on Linux with Blood: our programs into bin/
    echo "GH_TOKEN=..." >.env      # and ISSUES_PROXY_KEY, and your model's key
    $EDITOR config.json            # repos with "dir": "/repos/NAME"
    docker compose up -d --wait
    docker compose exec proxy gh repo clone owner/name /repos/name
    docker compose exec issues issues drafts
    docker compose exec issues issues post ID

The image has `git`, `gh`, `python3`, a compiler and `bubblewrap`; add what your
checks need. It has no model program: use `engine` `local` with a server or a
gateway. The `issues` container runs without Docker's seccomp and AppArmor
profiles, which bubblewrap needs to confine the model's commands inside it.

## What to know

- Issues are written by anyone. The model is told to take no orders from them and
  works confined, without your logins. That is no guarantee: read before you type
  `yes`.
- `serve` only listens on this computer. Its page needs the key in its address,
  shows and stops work, and cannot post.
- A wrong value in the settings stops every command, which names it.
- A failure to reach GitHub is tried again after 30, 120 and 600 seconds. What fails after
  the model has worked is not repeated by itself, since that costs money again:
  `issues retry ID`.
- Work goes on if the server stops. The next one takes over what was cut off, and
  goes on with the change where it stood. If only a worker died, the `code-agent`
  it had started is ended first.
- What ended more than 30 days ago moves to `events/old`, once a day, and leaves
  the lists of work. `issues ls --all`, `find`, `log` and `retry` still know it.
- Keys and passwords that a program prints are left out of logs and drafts. Only
  those with a known form are found.
- The folder holds private issues and the webhook's secret; only you can open it.

## Tests

From `tools/issues`, build the sibling programs first. Set `CHECKOUT_BIN` and
`AGENT_BIN` to absolute paths to test other builds.

    (cd ../checkout && blood build -o checkout)
    (cd ../agent && blood build -o agent)
    blood build -o issues && node --test --test-concurrency=1 *.test.mjs && blood test

They use a stand-in for `gh`; none reaches GitHub. Some run the real `code-agent`
against a stand-in for the model. `docker.test.mjs` builds and starts the two
containers when `ISSUES_DOCKER=1` is set, and is skipped else.
