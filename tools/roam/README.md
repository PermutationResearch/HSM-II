# Pi Roam for Blood Terminal

## Use Pi Roam in a Blood Agent chat

Open **New Agent Chat** in Blood Terminal or run `blood-agent chat`. In a saved chat, enter `/roam` to link a local Pi conversation. This works in a newly started Agent process. An Agent already running during an upgrade can resume the saved chat after restarting.

- Keep chatting normally. Blood handles each model request, tool and approval. Use `/model` as usual. Pi records new completed text turns, starting when you connect. Earlier messages, separate tool traces and slash commands are excluded. Final answers can still quote files and tool output.
- `/roam status` shows the link and current model. `/roam history` reads recent Pi text into the editor. `/roam say TEXT` posts to people without asking the model.
- `/roam off` disconnects and leaves the Blood chat running. It keeps the local transcript under `~/.local/state/blood-roam/native/`. Resume the same saved Blood chat and type `/roam` to reconnect. Fleeting chats cannot enable Roam.
- To read a previously paired conversation, disconnect first and enter `/roam join PROFILE`. This connects to that profile’s server. Only an explicit `/roam say TEXT` posts there, subject to the room’s permissions. Room messages never become model prompts or tool commands. Use `/roam history` to refresh.
- Local mode uses the bundled Pi runtime on loopback. No second Agent runs. Cloud models still receive the context Blood normally sends. Use a local model for local inference.

## Separate Pi Roam pane

Blood's Look client draws the transcript and editor in Blood Terminal using Tern Surface Protocol (TSP). It can join an existing Pi conversation or launch Blood Agent in a local pane. The session owner keeps its own transcript, credentials, tools and permissions.

### Use Blood Agent inside Pi Roam on macOS

In Blood Terminal, press **Cmd+Shift+P → Pi Roam with Blood Agent…** or type `blood-agent roam` in a shell. Choose a saved name or enter a new one. The first visit asks for the engine and model. In the regular **Pi Roam…** picker, `*` opens this same chooser.

```sh
blood-agent roam writing --engine codex --model gpt-6.1-sol
blood-agent roam writing
blood-agent roam --list
blood-agent roam review --engine local --model my-model --url http://127.0.0.1:11434/v1 --save
```

Use a model ID your account or server supports. Codex, Claude and OMP use the installed CLI and its sign-in. Leave the model blank on first use or enter `-` in the chooser for the engine default. For an OpenAI-compatible chat completions server choose **4** (`local`), enter its model ID and base URL, and supply `AGENT_API_KEY` through the launching environment if required. Keep secrets out of the URL. Remote URLs require HTTPS and must work through the installed network guard. Local HTTP is limited to loopback.

- **Enter** sends to the selected Agent when the composer is in Agent mode. **Ctrl-L** changes the model with an empty draft and no pending turn. The next message includes recent conversation text for the newly selected provider. Use another name to start fresh.
- **Ctrl-Q** closes the pane. The transcript and model selection survive. Reopen by name or with `bterm://chat/roam-agent/writing`. Links only reopen an existing profile. Use `--edit` for a closed profile and `--save` to configure without starting Pi.
- The bundled Pi Roam server starts on demand with loopback access and a separate home. First use unpacks its runtime in `~/Library/Caches/Blood Terminal`. The app includes Node and the esbuild helper for Pi's built-in plugins. There is no login service or second pane to manage.
- The adapter invokes the managed `~/.local/bin/blood-agent ask` in a per-conversation work directory. It passes the current text plus at most 12 earlier user and assistant messages totaling up to 24,000 bytes. It omits Pi's system messages, tool records and sender envelope. Agent and the selected provider may add their own instructions, tools and metadata. Prompt text travels in local process arguments. The bridge supports text replies only.
- `~/.config/blood-roam/agents/NAME.json` saves the engine, model and optional URL with mode 0600. The local transcript, owner credentials, outbox and work directory live in `~/.local/state/blood-roam/agents/NAME`. Treat this directory as private. Each new pane generates a fresh loopback provider key. Paired servers continue using their own models and permissions.

## Pair an existing Pi session on macOS

In the app built with `--roam`, press **Cmd+Shift+P**, choose **Pi Roam…** under Agents, and type a saved profile name. To pair a new profile, enter `+`, choose a name, and enter the session ID and conversation number. The root is usually `1`. In Pi go to **Your settings → Sign-ins and security → Sign in another device**. Copy the fresh device link and type `pair` in Blood to let the client read it once from the clipboard. Avoid pasting the link into a shell or chat. This opens the conversation directly.

The signed app includes its own Node runtime, adapter and VT decoder. It needs no preview folder, shell alias or global Node update. For a script, the bundled Look command accepts a one-time link on standard input.

```sh
bin="$HOME/Applications/Blood Terminal.app/Contents/MacOS"
pbpaste | "$bin/look" roam-pair review SESSION_ID 1
"$bin/bterm" ctl open bterm://chat/roam/review
```

## Standalone preview

From this worktree, run `cd tools/roam`. The preview uses its own Terminal and Keep state below `~/.local/state/blood-roam`. It does not install an app, register a URL handler or change your default Node.

1. Pick a session you can read. Have its Pi session ID and numeric conversation key ready. The root conversation is `1`. A session can have another main conversation.
2. In Pi, go to **Your settings → Sign-ins and security → Sign in another device**. Copy the fresh **device link** from the Pi you trust. The preview supports a direct HTTPS origin or loopback HTTP. Radius relay and invite links are unsupported.
3. On macOS, replace `SESSION_ID` below and pipe the copied link into the pairing command. Keep the link out of shell history and chat.

```sh
pbpaste | ./preview.sh pair review SESSION_ID 1
./preview.sh open review
```

The first command creates a device sign-in with the permissions of the person who generated the link. Use a viewer account for a view-only credential. Blood stores the token in `~/.config/blood-roam/review.json` with mode 0600. Choose a fresh profile name for another conversation. Pairing refuses to overwrite a profile. End the sign-in from Pi's **Sign-ins** page to revoke it.

Only the profile name appears in `bterm://chat/roam/review`. Both `look chat roam --load review` and `look chat-link bterm://chat/roam/review` open it. Opening a live link focuses the existing pane. An explicit ACP command in Look's agents file takes precedence.

## Working in Pi

| Keys                   | Action                                                                                                                                                                                                                              |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Tab, F2, Enter         | Choose Agent or People, choose follow-up or steer, then send. A People message stays in chat. Typed @names are plain text.                                                                                                          |
| ↑ ↓, Page Up / Down    | Scroll the current view.                                                                                                                                                                                                            |
| Ctrl-P, Ctrl-O         | See people here or page through history. Ctrl-O again fetches an older page.                                                                                                                                                        |
| Ctrl-B                 | List the main conversation and subagents. Enter a conversation number to switch. The link still opens the configured conversation.                                                                                                  |
| Ctrl-F                 | Enter an absolute path to upload a file to the conversation machine. Pi keeps the file even if Ctrl-X removes the mention from your draft. Add a message and press Enter to share.                                                  |
| Ctrl-G                 | Review a request. Answer questions with Enter or decline with Ctrl-N. Only an eligible person reviewing an elevation can grant Admin in the displayed workspace for 15 minutes with Ctrl-Y. Use Pi for other grants.                |
| Ctrl-C, Ctrl-W, Ctrl-U | Stop an active run if permitted, withdraw your latest queued message, or recover a stopped text message into the editor. Recover messages with mentions or over 16 KB in Pi.                                                        |
| Ctrl-R, Ctrl-D         | Retry an unconfirmed message with its original request ID, or discard the local pending record. Discard cannot undo a message already delivered.                                                                                    |
| Ctrl-T                 | List machines and shared terminals. Enter a terminal number to attach, `new 1` to open on machine 1, or `close 1` to close terminal 1 if idle. With Use permission, Enter sends a line and Ctrl-C interrupts. Read allows watching. |
| Esc, Ctrl-Q            | Return to chat or detach the pane. Detaching leaves Pi's session and terminals running. Reopen after disconnect. Viewers can also press q.                                                                                          |

Start with an empty draft to open another view. `bterm ctl to-agent` and Send to Agent use Blood's bracketed paste path. Review the draft and press Enter to send. The pane reports run state with OSC 7501. The editor handles keys locally with TSP listening disabled. Other terminals get a plain alternate-screen view.

## Blood-owned sessions

Run `./preview.sh local review` with Blood's `code-agent` on PATH. The same route works through `look chat roam-local --load review` and `bterm://chat/roam-local/review`. Without an ID, `look chat roam-local` generates one. Like Look's omp route this gives the agent the terminal directly. Look passes `--approval-mode always-ask` and stores local sessions in Look's state directory under `roam/ID`. The local route needs neither Pi nor Node.

Blood Agent handles its own editor, queue, tools, approvals and collaboration. Its sharing rules differ from Pi roles. Only share control with someone trusted to approve commands. A local chat does not create a Pi workspace or sync it to other devices.

## Components and limits

- [Look](../look/roam.blood) and [keyboard input](../look/roam_input.blood) own rendering, pane registration, the composer and teardown. [The adapter](adapter.mjs) follows [Pi Roam 1.12.0](https://github.com/earendil-works/pi/tree/d5c6ac060b2949b62a0ff274da7e27fb10ed0cbb/apps/roam) over Chord. Pi checks permissions on the live objects. Only projected text and controls cross to Look.
- [Profiles](profiles.mjs) uses the official single-use sign-in exchange. [The outbox](outbox.mjs) keeps unconfirmed messages in mode 0600 files beside the profile, scoped to the credential and conversation. Delivery is retried only by request. If access ends the pane clears its view.
- Each view shows up to about 16,000 characters of committed chat, with earlier history in pages of 20 entries. Rich previews, thought blocks, tool details, expanded mentions and token streaming are omitted. The terminal is a text view with line input. It uses Pi's pinned internal terminal contract and Ghostty VT decoder. Recheck both before upgrading Pi.
- With standalone Look, point `BLOOD_ROAM_DIR` at this directory and `BLOOD_ROAM_NODE` at Node 26.15.1 or newer. The adapter defaults to `~/.local/share/blood-roam/adapter.mjs`. The packaged app always prefers the bundled runtime and adapter. For paired sessions Look passes the adapter its home, path, temporary directory, locale and TLS/proxy settings. It leaves out inherited model keys, Node preloads and exporter settings and disables telemetry in the bridge.
- Pairing posts the one-time secret to the selected Pi sign-in origin and refuses redirects. Each active pane connects to that Pi server for chat and presence. Sending a message, attaching a terminal or uploading a file shares the corresponding data with Pi. A model request can send conversation context and tool results to the chosen provider. Closing a pane leaves the remote session running.

## Rebuild from source

The macOS build needs Blood 0.0.23, Node 26.15.1 or newer and the locked dependencies under `tools/roam`. Prepare these dependencies with `npm ci --ignore-scripts --no-audit --no-fund` in that directory if needed. The offline build itself uses a local Git repository containing tag `v0.0.23` at `f3fc22cb0beab5bef698feaf274a7d472deb61af`. The build uses it for both the sources and the package provenance checks.

```sh
export BLOOD_OFFLINE=1
export BLOOD_SRC=/absolute/path/to/tagged-blood-repository
export BLOOD_ROAM_NODE=/absolute/path/to/signed/node
bash tools/term/build.sh --roam
```

The app is written to `tools/term/build/Blood Terminal.app`. The standalone preview also needs `npm run build` under `tools/roam` and the matched bterm, keep and look helpers copied from the app's Contents/MacOS directory into tools/roam/build.

## Verification

For the native editor and Codex protocol tests, use the installed managed build with a disposable home. The fake models and pairing server run locally. The Codex fixture asks the local proxy to reject three blocked destinations before any TLS exchange.

```sh
app="$HOME/Applications/Blood Terminal.app"
agent="$HOME/.local/bin/blood-agent"
root="$(mktemp -d)"
mkdir -p "$root/Applications"
ln -s "$app" "$root/Applications/Blood Terminal.app"
env -i HOME="$root" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR=/tmp SHELL=/bin/sh LANG=en_US.UTF-8 \
  AGENT_BIN="$agent" BTERM="$app/Contents/MacOS/bterm" TEST_MANAGED_BLOOD=1 BLOOD_AGENT_ROAM_TEST=1 \
  "$app/Contents/MacOS/roam-node" --test --test-concurrency=1 \
  --test-name-pattern='^native |^paired /roam|^Blood Terminal runs' tools/roam/native.test.mjs tools/agent/engines.test.mjs
```

Remove the disposable home after testing. It contains test-only Pi workspaces and sign-ins.

From the repository root, run the installed bridge test with a disposable HOME. The test creates separate state, starts the packaged Pi server, drives the palette and checks model selection, context and reopening. It uses a loopback HTTP provider and fixture CLIs.

```sh
bin="$HOME/Applications/Blood Terminal.app/Contents/MacOS"
BLOOD_ROAM_BRIDGE_TEST=1 BTERM="$bin/bterm" AGENT_BIN="$HOME/.local/bin/blood-agent" \
  "$bin/roam-node" --test tools/roam/bridge.test.mjs
```

To exercise pairing through the bundled helper and the actual `chat_roam` palette action, run from the repository root with a disposable test HOME and a matching test agent. This test removes the preview variables and Node from the pane's PATH.

```sh
bin="$HOME/Applications/Blood Terminal.app/Contents/MacOS"
BLOOD_ROAM_APP_TEST=1 BTERM="$bin/bterm" AGENT_BIN=/absolute/path/to/test-code-agent \
  "$bin/roam-node" --test --test-timeout=70000 tools/roam/*.test.mjs
```

Run `AGENT_BIN=/absolute/path/to/test-code-agent ./preview.sh test` with a matching Blood Agent test binary. Omitting `AGENT_BIN` skips the local backend case. `npm test` without `BTERM` runs the Pi and adapter cases alone. Use a temporary HOME for these local tests.

Tests use local Pi servers with real workers, a temporary shared shell, scripted models and temporary device sign-ins. They exercise the launcher, copied links, unsent drafts, people and agent delivery, presence, history, conversation re-entry, file upload, answering and declining requests, read-only terminal access, session revocation and reconnect refusal. A delayed test model permits two people to queue, withdraw, stop and recover messages. A lost reply tests persistent retry. The local test reopens Blood Agent against a loopback provider and verifies the original prompt in its history.

No personal account, cloud relay, physical mobile device, or paid model is needed. Real remote deployments, mobile reconnection and switching to a distinct live subagent remain outside this test coverage.
