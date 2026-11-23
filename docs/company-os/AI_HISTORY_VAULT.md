# AI history vault

One encrypted, catalogued home for every Claude Code and Codex session record.
The vault is the archive. Normalized corpora and indexes
(`AI_CONVERSATION_CORPUS.md`, `AGENT_ME_MEMORY_BRIDGE.md`) are derived from it
and can be rebuilt with the current adapter.

Why: the apps' own folders are not an archive. On 2026-10-17 no Codex rollout
file survived for 2026-09-11 → 09-17, 09-23, or 10-06, although Codex's thread
database recorded turns on those days. Offloading "files older than 7 days"
saves only what is still on disk.

## Volume

An AES-256 encrypted APFS sparse bundle on the external drive. APFS keeps mode
`0600`, which the corpus tools require, and writes no `._*` sidecar files.
Encryption matters because raw transcripts contain unredacted credentials.

```bash
hdiutil create -size 400g -type SPARSEBUNDLE -fs APFS -volname "AI History Vault" \
  -encryption AES-256 /Volumes/LaCie/AI-History-Vault.sparsebundle
open /Volumes/LaCie/AI-History-Vault.sparsebundle   # passphrase dialog
hdiutil isencrypted /Volumes/LaCie/AI-History-Vault.sparsebundle   # expect: encrypted: YES
```

The owner types the passphrase. Agents never see or type it. For unattended runs
the owner stores it once in a login-keychain entry (see Daily capture), and the
script pipes that entry straight into `hdiutil`.

## Layout

```text
.ai-history-vault          marker; every command refuses a path without it
CATALOG.json               path -> size, sha256, sources, first/last event, ingested_at
raw/claude-code/projects/  ~/.claude/projects tree, subagent transcripts included
raw/codex/sessions/YYYY/MM/DD/rollout-*.jsonl   filed by the date in the name
db-snapshots/<db>/<date>/  consistent SQLite copies (Codex thread history)
exports/                   third-party exports, kept as received (pi-brain)
derived/                   normalized corpora and indexes, by adapter version
agent-me/receipts/         Agent-Me import receipts (not regenerable)
```

## Rules

- Nothing is moved or deleted. A file counts as stored only after it is read
  back and its SHA-256 matches the source.
- Raw files are deduplicated by path. A longer version of a stored file (the
  stored bytes are its prefix) replaces it, and an older copy that is a prefix
  of the stored file is already contained. Any other difference is kept beside
  it as `<name>.variant-<sha8><suffix>`.
- Writes are throttled to 40 MB/s by default, because the external drive drops
  off USB when flooded.
- A file that changes while it is copied (a live session) is skipped and picked
  up by the next capture.

## Commands

```bash
V="/Volumes/AI History Vault"
python3 scripts/ai_history_vault.py --vault "$V" init
python3 scripts/ai_history_vault.py --vault "$V" ingest --kind claude-code --source ~/.claude/projects --label live
python3 scripts/ai_history_vault.py --vault "$V" ingest --kind codex --source <dir-or-tar> --label <where-it-came-from>
python3 scripts/ai_history_vault.py --vault "$V" add --source <file|dir|tar> --dest exports/<name> --label <label>
python3 scripts/ai_history_vault.py --vault "$V" adopt --path derived/adapter-v4/<run> --label <writer>   # catalog files written in place
python3 scripts/ai_history_vault.py --vault "$V" snapshot --database ~/.codex/thread_history_1.sqlite --label live --only-if-changed
python3 scripts/ai_history_vault.py --vault "$V" capture
python3 scripts/ai_history_vault.py --vault "$V" verify
```

`capture` ingests the live Claude Code and Codex folders and snapshots each
`~/.codex/thread_history_*.sqlite` whose size or mtime changed since its last
snapshot. It exits `2` with a message when the vault is not mounted, and holds
`.capture.lock` so two captures cannot overlap. The lock records the capture's
process, host, and start time. A capture that crashes, is killed, or loses the
vault's drive leaves the lock behind; the next capture clears it when that
process no longer exists on this machine or the lock is more than 12 hours old,
and reports `stale_lock_cleared` in its counts. A lock held by a running capture
is left alone.

Every line the script prints carries `at`, the UTC time it was written, so the
log shows which night each result belongs to.

## Daily capture

Copy the script to a stable path, so the job does not depend on a checkout's
branch, then load a LaunchAgent:

```bash
mkdir -p ~/.hsmii/bin ~/.hsmii/logs
cp scripts/ai_history_vault.py ~/.hsmii/bin/ai_history_vault.py
sed -e "s#__HOME__#$HOME#g" -e "s#__PYTHON__#$(command -v python3)#g" \
  config/launchd/com.hsmii.ai-history-vault-capture.plist \
  > ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
launchctl kickstart gui/$(id -u)/com.hsmii.ai-history-vault-capture   # run once now
tail ~/.hsmii/logs/ai-history-vault-capture.log
```

macOS may ask to allow Python access to a removable volume on the first run.
The job keeps failing until that is allowed.

The job passes `--image /Volumes/LaCie/AI-History-Vault.sparsebundle`. If the vault
is not mounted at 03:30, `capture` attaches that image, captures, and detaches it
again. A vault you mounted yourself is left
mounted. Exit 2 with a clear error covers the LaCie not being connected and an
image that holds no vault, which is detached again. If the detach itself fails,
the capture still counts and the log carries a warning; the vault simply stays
mounted.

The passphrase comes from a keychain entry the owner creates once, in a terminal.
The command prompts for the passphrase twice and echoes nothing:

```bash
security add-generic-password -U -s com.hsmii.ai-history-vault -a ai-history-vault -T /usr/bin/security -w
```

The job passes `--passphrase-item com.hsmii.ai-history-vault`. The script first
asks whether the entry exists, which reads no secret, and fails with that command
in the error when it does not. It then runs `security find-generic-password -w`,
`tr -d '\n'` and `diskutil image attach --stdinpass --nobrowse` as one pipeline.
The script never reads the pipes, so the passphrase reaches no argument, log
line, or memory of the script. `tr` drops the newline `security -w` adds, which
is not part of the passphrase. `-T /usr/bin/security` lets that tool read the
entry without a prompt; a prompt nobody answers ends after `--mount-timeout`
seconds (default 300) with an error in the log. To change the passphrase, run
the same command again.

The pipeline ends in `diskutil image attach`, not `hdiutil attach`, because of
what `hdiutil` does to this image. Its `diskimages-helper` first walks the whole
APFS container for free-space information. On the 130 GB vault with the LaCie
busy, that walk was still running after 24 minutes, long past the timeout
(2026-11-20). `diskutil image attach` needs macOS 15 or later.

The script watches for the vault itself, not only for the attach command to
return. With the LaCie busy, `diskutil image attach` mounted the vault 70 seconds
after it started and had still not returned 50 seconds later. Once the vault is
mounted the command gets 15 more seconds; after that the script ends it, logs a
note, and goes on. The vault stays mounted when that command is ended.

Without `--passphrase-item`, `hdiutil` has to find the passphrase by itself. Do
not rely on that: on macOS 26.5, ticking "Remember password in my keychain" in
the dialog saved no keychain entry, and the unattended attach timed out
(2026-11-20).

An `hdiutil attach` that times out can leave its `diskimages-helper` process
running with the image's lock held, still walking the container. Until that helper exits, every attach
of the image, `open` included, fails with "Resource temporarily unavailable" while
`hdiutil info` lists nothing attached. `lsof +d /Volumes/LaCie/AI-History-Vault.sparsebundle`
names the helper; ending that one process frees the image, and it took `kill -9`
(seen 2026-11-20).

When the LaCie drops off and comes back, the image can be left attached with no
volume mounted. Every later `hdiutil attach` then fails with "no mountable file
systems" or hangs until the timeout. `capture` and `with` ask `hdiutil info` for
that state first, detach the image (never forced), and attach it again. The log
carries a note naming the device. Attaching again needs the passphrase from the
keychain like any other attach.

After pulling a newer script, refresh the installed copy and the LaunchAgent:

```bash
cp scripts/ai_history_vault.py ~/.hsmii/bin/ai_history_vault.py
launchctl bootout gui/$(id -u)/com.hsmii.ai-history-vault-capture
sed -e "s#__HOME__#$HOME#g" -e "s#__PYTHON__#$(command -v python3)#g" \
  config/launchd/com.hsmii.ai-history-vault-capture.plist \
  > ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
```

`with --image IMAGE -- CMD ...` runs any command with the vault mounted, the same
way: it attaches the image if the vault is not mounted (with `--passphrase-item`,
from the same keychain entry), runs the command with stdin closed, detaches only
what it attached, and exits with the command's status.

## Monthly rebuild and missed skills

On the 1st of each month at 04:30, `scripts/ai-history-monthly.sh` runs under
`with`:

1. `aihistory --from-backup "/Volumes/AI History Vault" run` rebuilds
   `~/AI-History` (corpus, search index, memory candidates) from the vault's raw
   copies. Live `~/.claude/projects` keeps about a month, so a rebuild from live
   history alone would lose most of it.
2. `aihistory optimize mine --run misses-YYYY-MM-DD --missed-since 31` targets every
   skill you invoked yourself in the past 31 days after the agent loaded none of your
   skills. The prompts it missed arrive pre-labelled `history:missed-then-invoked`. A
   month without misses mines nothing.

It makes no model calls and sends nothing anywhere: `mine` runs without `--generate`
or `--judge`. A run name that already exists is left alone, so a rerun the same day
never overwrites labels you checked. The job runs from the repository so its own
skills are on the menu.

The job runs [ai-history-kit](https://github.com/arnaudbellemare/ai-history-kit)
from a copy of its `aihistory/` package (stdlib only, nothing to build). Until its
optimize PRs merge, copy it from the branch that has `--missed-since` and
`--from-backup`:

```bash
mkdir -p ~/.hsmii/bin ~/.hsmii/logs ~/.hsmii/aihistory
rm -rf ~/.hsmii/aihistory/aihistory
git -C ~/ai-history-kit archive feat/monthly-misses aihistory | tar -x -C ~/.hsmii/aihistory
cp scripts/ai_history_vault.py scripts/ai-history-monthly.sh ~/.hsmii/bin/
sed -e "s#__HOME__#$HOME#g" -e "s#__PYTHON__#$(command -v python3)#g" -e "s#__REPO__#$PWD#g" \
  config/launchd/com.hsmii.ai-history-monthly.plist \
  > ~/Library/LaunchAgents/com.hsmii.ai-history-monthly.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.hsmii.ai-history-monthly.plist
launchctl kickstart gui/$(id -u)/com.hsmii.ai-history-monthly   # run once now
tail ~/.hsmii/logs/ai-history-monthly.log
```

`python3` must be 3.10 or newer (`/usr/bin/python3` on macOS is older).

Each mined run is then yours to finish:

1. `aihistory optimize review --run misses-YYYY-MM-DD`, then `optimize label`.
2. Evaluate the original descriptions against a one-line control.
3. Adopt the control if it wins.
4. Only if it doesn't, try `optimize train`.

## Verification

```bash
PYTHONPYCACHEPREFIX=/private/tmp/hsm_pycache python3 -m unittest tests.test_ai_history_vault -v
```
