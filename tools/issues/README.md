# issues

Watches GitHub repositories. It sorts new issues, has faults mended by
[`code-agent`](../agent/README.md), answers questions, reads pull requests, and
follows what is said afterwards. Everything it wants to say or change at GitHub
waits as a draft: **you read it and type `yes`, or it is never posted.**

It does what `roboomp` does, written in Blood;
[the list](../parity/roboomp.md) says what is missing.

    issues watch owner/name --dir ~/code/name --check "npm test"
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
| A release run fails (`release` is set)             | The cause is mended in a normal pull request. No tag is moved                                                                          |
| A question was answered and stays quiet            | With `quiet_hours` set, a draft that closes it, unless there was a reply or a thumbs down                                              |

A maintainer can order something with a comment that starts with `/agent`:

    /agent use a flag for it
    /model opus

## Where the news comes from

- **We ask.** Set `look_minutes`, such as 5. No public address is needed.
- **GitHub tells us.** A webhook, sent by your own tunnel or proxy to `/webhook`
  on the port, and only that path. `issues setup` prints what to fill in. A
  delivery without the right signature is refused.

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

| For each repository                                      |                                                                                   |
| -------------------------------------------------------- | --------------------------------------------------------------------------------- |
| `check`                                                  | Must pass, besides the new test                                                   |
| `engine`, `model`, `url`, `second`, `network`            | As for `code-agent`                                                               |
| `budget`, `minutes`                                      | For each call of `code-agent`: an issue takes two calls, sorting and mending      |
| `maintainers`, `reviewers`, `skip`                       | Who may give orders, whose reviews are followed, whose pull requests are not read |
| `review`, `wishes`, `quiet_hours`, `release`             | See above                                                                         |
| `labels`: `[{"name": "linux", "when": "only on Linux"}]` | Labels besides the kind. `issues labels owner/name` makes missing ones            |
| `ranks`: `["merge", "touch up", "decide", "later"]`      | Labels for pull requests, the best first                                          |
| `protect`: `[".github", "deploy.sh"]`                    | A review names these if they are changed                                          |
| `rules`                                                  | What else the model should know when it sorts and answers                         |

## What to know

- Issues are written by anyone. The model is told to take no orders from them and
  works confined, without your logins. That is no guarantee: read before you type
  `yes`.
- `serve` only listens on this computer. Its page needs the key in its address,
  shows and stops work, and cannot post.
- A failure to reach GitHub is tried again after 1 and 4 minutes. What fails after
  the model has worked is not repeated by itself, since that costs money again:
  `issues retry ID`.
- Work goes on if the server stops, and the next one takes over what was cut off.
- The folder holds private issues and the webhook's secret; only you can open it.

## Tests

    blood build -o issues && node --test *.test.mjs && blood test

They use a stand-in for `gh`; none reaches GitHub. One runs the real `code-agent`
against a stand-in for the model.
