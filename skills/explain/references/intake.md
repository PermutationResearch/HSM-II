# Intake and Routing

Classify the request into exactly one input shape before gathering evidence. Resolve output format and audience independently.

## Explicit tokens

Plain language is the normal path. Tokens exist to remove ambiguity:

| Token | Meaning |
|---|---|
| `diff:<ref-or-range>` | Force diff mode on a commit, range, branch, or PR reference |
| `since:<window-or-ref>` | Force recap mode over a time window or git reference |
| `output:html` / `output:md` | Select the artifact format; HTML is the default |
| `audience:<reader>` | Render for someone other than the user |

A `word:value` pair is a flag only when it reads as a flag: it leads the request or stands alone, has a non-empty value, and removing it leaves a coherent request. A colon inside prose is not a flag. For example, “explain the diff: why did we split the parser?” is prose, not a request for ref `why`.

`diff:` and `since:` conflict; ask which the user means. Ignore an unknown `output:` value with a one-line note and use HTML. Preserve unrecognized tokens as subject text.

## Shape inference

- **diff**: a resolvable change—SHA, range, branch, PR, “the last commit,” “this change,” or “what you just did.” A concrete recent change wins over concept mode when both apply.
- **recap**: what happened over time, a catch-up request, meeting preparation, or a bare time window such as “since Monday.” Resolve the requested window to concrete dates. Use seven days only when no window was named.
- **idea**: a proposal the user wants to understand as given, including its mechanics, implications, and trade-offs.
- **concept**: a topic, subsystem, pattern, or external subject not anchored to one resolvable change.

In concept mode, check for a real repository footprint before grounding in the repo. External concepts should not be forced through local code.

## Audience

Default to the user personally without asking. Resolve another reader only when the user names `audience:` or plainly says the artifact itself will be shared. Wanting to speak from the artifact remains personal.

For another reader, preserve depth but remove second-person language and add only the orientation that reader needs. Do not turn the explainer into a status memo or slide deck.

## Operational-question gate

When the user asks for current diagnosis or configuration—“why is X failing?”, “is X configured correctly?”—and does not plainly ask to learn the underlying system, answer directly in chat. Offer the artifact workflow only when a substantial reusable mental model sits behind the answer.

Requests such as “teach me,” “walk me through,” “build an explainer,” or an explicit diff/recap token bypass this gate.
