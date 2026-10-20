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
open /Volumes/LaCie/AI-History-Vault.sparsebundle   # passphrase dialog; "Remember in keychain" for unattended capture
hdiutil isencrypted /Volumes/LaCie/AI-History-Vault.sparsebundle   # expect: encrypted: YES
```

The owner types the passphrase. Tools and agents never handle it.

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
`.capture.lock` so two captures cannot overlap.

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
is not mounted at 03:30, `capture` attaches that image with `hdiutil attach
-nobrowse`, captures, and detaches it again. A vault you mounted yourself is left
mounted. The passphrase must be in the login keychain (tick "Remember password in
my keychain" when you first open the image). The script never types or reads a
passphrase: stdin is closed, and a prompt nobody answers ends after
`--mount-timeout` seconds (default 120) with an error in the log. Exit 2 with a
clear error also covers the LaCie not being connected and an image that holds no
vault, which is detached again. If the detach itself fails, the capture still
counts and the log carries a warning; the vault simply stays mounted.

After pulling a newer script, refresh the installed copy and the LaunchAgent:

```bash
cp scripts/ai_history_vault.py ~/.hsmii/bin/ai_history_vault.py
launchctl bootout gui/$(id -u)/com.hsmii.ai-history-vault-capture
sed -e "s#__HOME__#$HOME#g" -e "s#__PYTHON__#$(command -v python3)#g" \
  config/launchd/com.hsmii.ai-history-vault-capture.plist \
  > ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.hsmii.ai-history-vault-capture.plist
```

## Verification

```bash
PYTHONPYCACHEPREFIX=/private/tmp/hsm_pycache python3 -m unittest tests.test_ai_history_vault -v
```
