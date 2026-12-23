# Can Claude see enough of each skill to pick it?

Claude Code shows the model a list of skills and caps it at 1% of the context
window. When the list is longer, the least-used skills keep their name but lose
their description. On 2026-12-23 every full list had 157 of 217 descriptions cut
to about 20 characters. `listing.py audit` repeats that count.

The `tune` and `held` splits of `prompts.json` have 150 messages: one `tune` and one `held` message for each of 63
personal and project skills, and 24 where no skill fits. A separate agent wrote
them from the full descriptions before any change was drafted.

## Results on the held messages, Claude Haiku, two runs per list

| List                                              | Characters | Right        | Right when today's list cuts the skill |
| ------------------------------------------------- | ---------- | ------------ | -------------------------------------- |
| Today's                                           | 30,000     | 69, 68 of 75 | 37, 36 of 42                           |
| Key words moved to the first 20 characters        | 30,000     | 69, 70 of 75 | 38, 39 of 42                           |
| Every description in full                         | 74,000     | 74, 73 of 75 | 42, 42 of 42                           |
| Plugin packs and `sc:` commands off, rest in full | 36,000     | 75, 73 of 75 | 42, 42 of 42                           |

- Showing full descriptions fixes the misses. Rewording the first words does not,
  so those skill files were left alone.
- Per message, full descriptions were better on 7 and worse on 1 (sign test
  p = 0.07). The trimmed list was better on 8 and worse on 2 (p = 0.11). Neither
  is conclusive alone.
- One answer in the last trimmed run was missing and counts as wrong.

## Codex, Claude Haiku standing in for its model, two runs per list

Since version 0.176 Codex lists skill names only. All 19 recorded sessions
in this repository did so, for 227 entries (211 different names). The `codex` split
has one message for each of 64 skills that only Codex loads, and 12 that need none.

| List                                                | Right        |
| --------------------------------------------------- | ------------ |
| Names only, as now                                  | 64, 65 of 76 |
| Descriptions cut to 26 characters (default budget)  | 70, 72 of 76 |
| Descriptions cut to 105 characters (largest budget) | 74, 74 of 76 |
| Every description in full (over Codex's limit)      | 76, 76 of 76 |

Against names only, the 105-character list was better on 13 messages and worse on
1 (sign test p = 0.002). The 26 and 105 are estimates of what fits in 2% of the
context window and in the 10,000-token maximum; Codex itself was not run.

The settings are `omit_skill_descriptions = false` under `[features]` and
`max_context_tokens = 10000` under `[skills]` in `~/.codex/config.toml`. See
[Codex skills](https://developers.openai.com/codex/skills).

## The October email description

The `email` split has 24 messages for `company-mailops` and 16 near-misses. The
gain measured in October on Sonnet did not show up here.

| Description    | Sonnet, one run | Haiku, two runs |
| -------------- | --------------- | --------------- |
| Before October | 39 of 40        | 37, 38 of 40    |
| Now            | 39 of 40        | 37, 36 of 40    |

October ran real sessions, where the model has to notice the skill unprompted.
This test asks it to choose, so it cannot confirm or rule out that gain.

## Limits

The model was asked to choose a skill. In a real session it must first notice that
one applies, so these scores are higher than real use. The agent writing the
messages also decided which answers count as right. All but the two Sonnet email
runs used Haiku.

## Changing it

Set `skillListingBudgetFraction` in a settings file (default `0.01`), or turn off
plugin packs you do not use. See
[Skill descriptions are cut short](https://code.claude.com/docs/en/skills#skill-descriptions-are-cut-short).
