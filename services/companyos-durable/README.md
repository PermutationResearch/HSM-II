# companyos-durable

`companyos` terminal chat on [Pi Durable](https://earendil.com/posts/pi-durable/). One
conversation lives in a SQLite file; every step checkpoints through the harness, so a
killed process picks up where it left off on the next run.

This is a sketch, not the Company OS control plane. It is the "durable, host-owned
session" primitive — the same conversation, reopened anywhere.

## Run

```sh
cd services/companyos-durable
npm install          # or: bun install

# interactive chat
node main.mjs

# one-shot from stdin
echo "summarize ./README.md" | node main.mjs
```

Close the process mid-answer and run again: `resume()` continues the interrupted run,
and the same conversation id comes back.

## Configuration (env)

| Var | Default | Meaning |
|---|---|---|
| `COMPANYOS_PROVIDER` | `openrouter` | `openrouter` \| `deepseek` \| `openai` |
| `COMPANYOS_MODEL` | `$DEFAULT_LLM_MODEL` → `openai/gpt-oss-120b:free` | model id |
| `COMPANYOS_STORAGE` | `./companyos.sqlite` | durable storage file |
| `COMPANYOS_CWD` | `$PWD` | tool working directory |

Provider key comes from the standard env var (`OPENROUTER_API_KEY`,
`DEEPSEEK_API_KEY`, `OPENAI_API_KEY`). The sketch never stores it.

## Why Pi Durable

- storage + task checkpoints → survives crash, sleep, redeploy
- `resume()` → interrupted runs continue from their last checkpoint
- `requestId` → exactly-once submission
- `fork` → branch a conversation at any message (subagents, threads)
- `watchEvents` → stream answer text as it generates

The SQLite node adapter needs `node:sqlite` (Node ≥ 22.19). On Bun, use
`SqliteStorage.open(bun:sqlite db)` or the JSONL storage.
