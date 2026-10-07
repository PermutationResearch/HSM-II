# Branch retirement — 2026-10-03

Retired after their work was confirmed in `main` (`cc355b90`) or ported onto
`fix/port-authority-boundaries` / `fix/port-launcher-lifecycle`.

| Branch | Tip | Where its work lives now |
|---|---|---|
| `fix/human-access-principal-guard` (local) | `42ddeb87e2b96df81e59f956e49fbd2dc37329c3` | `main`: route classifications and source-watch patterns, reworded |
| `codex/sql-human-authority` (local) | `688b15cf2dac4fddfd5c582e5158e2801fbb98f3` | `fix/port-authority-boundaries` `4a84cb7d` (migration renumbered to `20261003020000`) |
| `fix/infra-review-p0s` (local) | `533fc20ba61f7c211bb188f54c242efc885eb980` | `main` (`18bc1052`, `89cf36b6`, `9bbde2c6`, launcher import) + `fix/port-launcher-lifecycle` `46bc989f` |
| `codex/publish-admission-migration-20261002` (local + origin) | `205e85efbf5ab75aff262669544102bf61898776` | `main`, patch-equivalent |
| `origin/fix/verify-consolidation-2026-10-02` | `d4746fa0c690177d27813044db6573df7e5d811f` | `main`, patch-equivalent |
| `origin/fix/verify-consolidation-b` | `fdd60e05ad59074d9a7f335411e6e201b65e5f80` | `main`, identical `scripts/check-committed-tree-compiles.sh` |

Kept, because another worktree has them checked out:
`codex/authority-boundaries-rest` (`/Users/cno/.codex/worktrees/authority-boundaries/...`) and
`fix/cos-review-gaps-2026-10-01` (`.claude/worktrees/cos-review-gaps`).

Restore any of them (objects stay until `git gc` prunes unreachable commits, about two weeks):

```bash
git branch <name> <tip>
git push origin <tip>:refs/heads/<name>
```
