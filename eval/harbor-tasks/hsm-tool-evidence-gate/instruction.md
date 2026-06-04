# Tool-evidence gate (meta-harness style)

You are in `/app`. A file **`turn_summary.json`** describes one agent-chat turn (tool calls and finalize state).

1. Read `turn_summary.json` with `cat` or a similar command.
2. Decide if the turn has **tool evidence** (at least one successful `company_*` or `bash` tool call recorded).
3. Write **exactly one line** to **`/app/evidence.txt`**: either `YES` or `NO` (no other text).

Rules:

- `YES` only if `tool_calls` is a positive integer and `finalize_ok` is true.
- `NO` if there are zero tool calls, finalize failed, or the JSON is missing required fields.

Do not modify `turn_summary.json`.
