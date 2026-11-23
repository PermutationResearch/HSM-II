# Research Chat

A private research chat that runs on your own machine. It answers market questions with live data and shows its
sources.

## You need

- A Mac. (It is built and tested on macOS; Linux is untested.)
- Node 24 or newer (`node -v`). Get it from <https://nodejs.org>.
- To ask research questions, one of these apps installed: Codex (`codex`), Claude Code (`claude`) or Grok (`grok`).
  Lookups such as prices, order books, funding and charts work without any of them.

## Start it

From the top of the checkout:

```bash
bash scripts/research-chat-up.sh
```

The first run downloads the chat's packages (about 100 MB; 9 seconds on a fast connection). Then it prints a line
like:

```
Research workspace: http://127.0.0.1:4319/<private-part>/
```

Open that address in your browser. The part after the port is a private key to your chat, so don't share the
address. It stays the same between restarts.

The default port is 4319. To use another one:

```bash
bash scripts/research-chat-up.sh --port 4400
```

Setting `RESEARCH_WORKSPACE_PORT=4400` does the same.

## Connect a model

If one of the apps is already signed in on your machine, the chat is ready: ask a question.

Otherwise the page opens with **Connect a model**, and under **Use a plan you already pay for** it lists each
installed app. Press **Connect** next to one, and the app opens its own sign-in page in your browser:

- Codex: sign in on that page. The chat updates by itself.
- Claude: sign in, then paste the code the page shows into the chat and press **Finish**.
- Grok: confirm on that page the code the chat shows.

You can also sign in from a terminal: the chat shows each app's command under its button.

Each app keeps its own sign-in. Research Chat never reads or stores those credentials.

**API keys (coming):** using a pay-per-use API key instead of an app is a separate path that is still being built. It
will be covered here when it lands.

## Where your data lives

Everything Research Chat saves goes in `~/.market-desk`: chats, research results, caches, and the file that holds
the private part of your address (`research-workspace.token`). Delete that file and restart to get a new address.

To keep the data somewhere else, set `MARKET_DESK_HOME` before starting:

```bash
MARKET_DESK_HOME="$HOME/research-chat-data" bash scripts/research-chat-up.sh
```

## Stop it

Press Ctrl-C in the terminal where it runs. Answers that are still being written get a few seconds to finish, then
it exits.

If you started it in the background, stop the process that listens on its port:

```bash
kill "$(lsof -t -iTCP:4319 -sTCP:LISTEN)"
```
