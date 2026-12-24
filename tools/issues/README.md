# issues

Watches GitHub repositories. It sorts new issues, has faults mended by
[`code-agent`](../agent/README.md), answers questions, reads pull requests, and
follows what is said afterwards. Everything it wants to say or change at GitHub
waits as a draft: **you read it and type `yes`, or it is never posted.**

It does what `roboomp` does, written in Blood;
[the list](../parity/roboomp.md) says what is missing.

    issues watch owner/name --dir ~/code/name --profile npm
    issues setup                 # what is missing, and how to get the news
    issues serve                 # do the work, and show a page
    issues drafts                # what waits for you
    issues post ID               # read it, type yes

You need `gh` (signed in), `git`, `code-agent` and `checkout`.

## What happens

| At GitHub                                          | Here                                                                                                                                   |
| -------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| An issue is opened                                 | It is compared with all others and sorted: bug, wontfix, documentation, enhancement, proposal, question, invalid or duplicate          |
| ... a bug, or a wrong text                         | `code-agent issue` shows it with a failing test, mends it and runs your check. The draft is a pull request                             |
| ... a wish                                         | An answer; or built like a bug, with `wishes` on or once a maintainer says so                                                          |
| ... anything else                                  | The draft is an answer with labels. A duplicate names the original and is closed                                                       |
| Somebody writes on it, or on our pull request      | An answer, a second look, or nothing. A change, or stopping, only for the owner, members, collaborators, `maintainers` and `reviewers` |
| A pull request is opened or leaves the draft state | The draft is one review with notes on its lines, a rank and labels. It is refused if a new commit came since                           |
| An issue or pull request is closed                 | Its drafts are dropped and its checkout goes, unless that holds work that is nowhere else                                              |
| A release run fails (`release` is set)             | The cause is mended in a normal pull request. Once that is merged, a draft moves the release's tag there, if nobody moved it meanwhile |
| A question was answered and stays quiet            | With `quiet_hours` set, a draft that closes it, unless there was a reply or a thumbs down                                              |

A maintainer can order something with a comment that starts with `/agent`:

    /agent use a flag for it
    /model opus /thinking high

## Where the news comes from

- **We ask.** Set `look_minutes`, such as 5. No public address is needed.
- **GitHub tells us.** A webhook, sent by your own tunnel or proxy to `/webhook`
  on the port, and only that path. `issues hook owner/name https://NAME/webhook`
  adds it at GitHub after a `yes`. A delivery without the right signature is
  refused.

Both give the same event the same name, so using both does nothing twice. Only
the webhook sees that an issue was opened again. `issues look --all` takes in all
open issues and pull requests.

## Settings

`~/.local/state/issues/config.json`; `$ISSUES_HOME` moves the folder. It is read
again for each piece of work.

| For all                              | Default    |                                                                                 |
| ------------------------------------ | ---------- | ------------------------------------------------------------------------------- |
| `port`, `parallel`, `look_minutes`   | 8717, 2, 0 | How much at once; one thing at a time for each issue                            |
| `call`                               | `/agent`   | How an order starts                                                             |
| `hours`, `strangers`, `contributors` | 24, 5, 20  | How many things one person may cause in that time. Trusted people have no limit |

| For each repository                                                   |                                                                                                                                                                    |
| --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `profile`                                                             | How it is built and tested: `rust`, `python`, `npm`, `bun`, `go`, or one of your own `profiles`                                                                    |
| `check`                                                               | Must pass, besides the new test                                                                                                                                    |
| `gates`: `[{"name": "lint", "run": "make lint"}]`                     | More that must pass. `when` (files) and `script` (in package.json) say where it fits; `"changes": true` is for a formatter, whose changes go into the pull request |
| `prepare`, `with`                                                     | A command for a new checkout, such as `npm ci`; folders to take along, such as `target`                                                                            |
| `own`                                                                 | Read more `gates`, `prepare` and `with` from `.issues.json` in the default branch                                                                                  |
| `engine`, `model`, `url`, `think`, `second`, `network`                | As for `code-agent`. With `models`, each piece of work takes one of them                                                                                           |
| `budget`, `minutes`                                                   | For each call of `code-agent`: an issue takes two calls, sorting and mending                                                                                       |
| `maintainers`, `reviewers`, `skip`                                    | Who may give orders, whose reviews are followed, whose pull requests are not read                                                                                  |
| `review`, `wishes`, `quiet_hours`, `release`, `tag`, `release_rounds` | See above. A tag starts with `tag`, `v` if nothing is said; one release is mended 5 times at most                                                                  |
| `labels`: `[{"name": "linux", "when": "only on Linux"}]`              | Labels besides the kind, with a `color` if you like. `issues labels owner/name` makes them and sets them right                                                     |
| `ranks`: `["merge", "touch up", "decide", "later"]`                   | Labels for pull requests, the best first                                                                                                                           |
| `protect`: `[".github", "deploy.sh"]`                                 | A review names these if they are changed                                                                                                                           |
| `template`, `wish_template`: `["## Cause", "## Fix"]`                 | Headings that the text of a pull request must have                                                                                                                 |
| `ask`, `assign`                                                       | Who is asked to review our pull requests, and who is assigned                                                                                                      |
| `author`: `"Robo <robo@example.com>"`                                 | Who the commits are by, instead of you                                                                                                                             |
| `parallel`                                                            | How much is worked on at once here                                                                                                                                 |
| `eyes`                                                                | Offer to put eyes on what came in                                                                                                                                  |
| `rules`                                                               | What else the model should know when it sorts and answers. Another one stands beside `repos`, for all                                                              |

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

## What to know

- Issues are written by anyone. The model is told to take no orders from them and
  works confined, without your logins. That is no guarantee: read before you type
  `yes`.
- `serve` only listens on this computer. Its page needs the key in its address,
  shows and stops work, and cannot post.
- A failure to reach GitHub is tried again after 1 and 4 minutes. What fails after
  the model has worked is not repeated by itself, since that costs money again:
  `issues retry ID`.
- Work goes on if the server stops. The next one takes over what was cut off, and
  goes on with the change where it stood.
- Keys and passwords that a program prints are left out of logs and drafts. Only
  those with a known form are found.
- The folder holds private issues and the webhook's secret; only you can open it.

## Tests

    blood build -o issues && node --test *.test.mjs && blood test

They use a stand-in for `gh`; none reaches GitHub. One runs the real `code-agent`
against a stand-in for the model.
