# Blood Agent, Pi Roam and Anomaly Blood Web

Installed on 30 December 2026. Open a **new** Blood Chat tab or start `blood-agent chat` or `code-agent chat` in Blood Terminal. Existing processes can keep the earlier executable until they exit.

| Command in the composer                      | Result                                                                                                                                                               |
| -------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `/roam`                                      | Start a local Pi session for this saved chat. Subsequent completed plain-text turns and final replies are mirrored. Blood keeps its model, tools and approval rules. |
| `/roam status`, `/roam history`, `/roam off` | Inspect or disconnect the session. The Blood conversation continues.                                                                                                 |
| `/roam join PROFILE`, `/roam say TEXT`       | Connect to a paired profile. The paired view is read-only until you explicitly send a message, subject to its permissions.                                           |
| `/site`, `/site project`                     | Show the session overview or the current project report.                                                                                                             |
| `/site last`, `/site chat`                   | Render the latest answer or the saved conversation. Run again to refresh the preview.                                                                                |
| `/site knowledge /guide/sample`              | Read a route already selected in the current project's local SlashML Knowledge snapshot. Substitute your route.                                                      |
| `/site clear`                                | Remove this chat's HTML snapshot. Close any pane still showing it.                                                                                                   |

## What stays local

Both managed launchers use the same Agent. Keep the regular Blood Terminal app installed for its bundled Node and Pi runtime. The original `blood-agent roam` entry still works. Local Pi history under `~/.local/state/blood-roam/native` survives disconnect. A final reply can include sensitive content. Neither `/roam off` nor `/site clear` deletes conversation history.

Agent calls [Anomaly Blood Web](https://github.com/anomalyco/blood-web/tree/b2fe472b4de73e8f0296d28175f77d9c4f6b0897/pkg/web) directly through `web.page`. The package has no runtime capabilities. SlashML keeps the existing `blood-web` executable and the local Knowledge service. This integration renders local previews only. It starts no web server and adds no script, remote font, CDN or model request. Knowledge uses its existing project-bound loopback connection. The HTML policy denies external resources. Text passes through Agent's redaction and HTML escaping.

Each saved chat has one private `site/index.html` preview. The local stylesheet has an immutable SHA-256 filename. Unchanged files keep their modification times and changed content replaces the HTML atomically. Clearing the preview leaves the static stylesheet. Empty unsaved chats disappear on exit. Fleeting and isolated sessions cannot create previews.

**Cache measurement.** With networking denied and JavaScript disabled, a synthetic Chromium page took 92.2 ms from navigation to a visible heading and a median 14.3 ms across 11 reloads. The page requested only HTML and CSS. Layout fit 375 and 1000 pixel widths. This measures a local file with no HTTP cache headers. It cannot establish the hosted 144 to 92 ms result or isolate the speedup due to caching.

## Verification

- 118 Agent and 47 Web native tests passed. The [individual integration checks](checks.md) include all 107 installed Agent cases, 14 terminal surface checks, real Pi sessions, paired viewer permissions, login, Codex protocol and telemetry tests. Suites overlap.
- [Blood Chat WebKit capture](../../../tasks/blood-agent-native-web-2026-12-30.png) shows the second answer after a model switch. Blood Chat and regular Blood Terminal rendered both answers with local CSS in the same pane. Cosmos passed headlessly.
- Both installed launchers passed five clean-home checks each. The fresh-home test allows time for the bundled Pi runtime to unpack. The Python example in the full suite resolves a generic `agent` next to the supplied binary. The first run reached Cursor and failed on `--json`. The successful rerun pointed both names at the installed Blood wrapper in a temporary directory. The user's Cursor alias is unchanged.
- The merged build disables the OTLP exporter, defers vendor probes until requested, waits for terminal echo to be disabled before forwarding private input, and restricts directory listings and RPC image access. Guard tests covered denied file access, sockets, DNS, plan mode and legacy telemetry opt-in. The managed proxy rejected requests for `ab.chatgpt.com`, `qa.omp.sh` and `catalog.stencil.so`.
- Model and authentication checks used local services and a Codex protocol stand-in. The [earlier signed-in test](../../../tasks/blood-native-roam-live-2026-12-29.md) covered the previous build. This run cannot certify all outbound traffic. A chosen cloud provider still receives the request context, and joining a remote profile contacts that service.

From the checkout root, run `bash tools/stencil/anomaly/verify.sh` to recheck the installed pair. Use `TEST_GUI=1 bash tools/stencil/anomaly/verify.sh` to check rendered text and CSS in WebKit. These runs use a disposable home and local model responses.

## Rebuild and recovery

The [source archive](../../../tasks/blood-agent-native-web-2026-12-30.zip) is the complete build input for this workspace, including local package sources and licenses. Supply the existing Blood 0.0.26 toolchain and its pinned source mirror at `5e39bf1df33b6f948a10ad29dc8060682bf0233d`. The [patch](native.patch) records the Agent changes against the local combined30 working tree based on `d695c0947081d63d07621181943cd2267cf1955b`, including local changes already present there. Use the archive for independent builds.

```sh
work=$(mktemp -d)
unzip -q tasks/blood-agent-native-web-2026-12-30.zip -d "$work"
export BLOOD_SRC="$PWD/.cache/stencil-results/parity2/finish/followup/transport-evidence/direct/matched/blood-pinned.git"
export BLOOD_OFFLINE=1 BLOOD_NO_VERDICT_CACHE=1
cd "$work"
shasum -a 256 -c SHA256SUMS
blood test web
blood test agent
blood build agent.main --offline --dev -o "$work/merged-agent"
```

The installed executable is a local development build. The archive passed all 867 checksum checks. Gitleaks flagged a hexadecimal alphabet in `knowledge.blood`, a map type in `memo.blood`, and a fixed replay-test value in `verify_tests.blood`. Manual review found no credential in those matches.

| SHA-256                                                            | Item                                                       |
| ------------------------------------------------------------------ | ---------------------------------------------------------- |
| `e40228d0244ec9f002b7c235350b726ddce033b68874f3fb1576389a6eb4347a` | Both installed originals and both managed execution images |
| `e5227828fa32510856f3ab14a05e2d75fa1dcdfdfeda72ba8590e8b777259ec6` | Source ZIP                                                 |
| `ace7021bdc638b5db83ca63cf071e2782b48dad3be04a757400fe00c91b9fe39` | Previous blood-agent                                       |
| `5ebd6d9fb4c97292ecc22edf59b38052c77fb6b8ca3303fe228f6586ae01bab8` | Previous code-agent                                        |

For a reviewed future build on the same APFS volume, `install.py CANDIDATE SHA256 OLD_BLOOD_SHA256 OLD_CODE_SHA256` takes the guard's update lock, checks the existing hashes and candidate signature, backs up the pair and refreshes both launch images through the wrappers. Invoke it with Python 3. It rolls back replacement failures. A future independent update can still replace either image. Rerun verification after updates.

The two distinct previous binaries are in `~/Library/Application Support/Blood Terminal/Backups/native-roam-web.06_y6v98`. For manual rollback, verify all hashes, take the same update lock, restore each matching file to `~/.local/share/omp-blood-privacy/originals` with mode 0600, then run each wrapper's `chat --help` and verify its refreshed engine hash. Keep the launchers in `~/.local/bin` intact.
