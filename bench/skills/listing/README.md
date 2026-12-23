# Can Claude see enough of each skill to pick it?

Claude Code shows the model a list of skills and caps it at 1% of the context
window. When the list is longer, the least-used skills keep their name but lose
their description. On 2026-12-23 every full list had 157 of 217 descriptions cut
to about 20 characters. `listing.py audit` repeats that count.

`prompts.json` has 150 messages: one `tune` and one `held` message for each of 63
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

## Limits

The model was asked to choose a skill. In a real session it must first notice that
one applies, so these scores are higher than real use. The agent writing the
messages also decided which answers count as right. Only Haiku was tested.

## Changing it

Set `skillListingBudgetFraction` in a settings file (default `0.01`), or turn off
plugin packs you do not use. See
[Skill descriptions are cut short](https://code.claude.com/docs/en/skills#skill-descriptions-are-cut-short).
