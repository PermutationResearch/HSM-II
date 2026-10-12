# Pi wake proposal — HOLD; no private-context authorization

This is a review artifact, not executable configuration. The dispatch handler
has not been changed to send this prompt, and no external wake has been sent.
The owner's clarification requires a single named repair and destination;
“continue” or “finish rollout” does not authorize private-context access.

## Required binding — owner must complete and approve

| Parameter | Value |
| --- | --- |
| Deployment environment | PENDING |
| Company UUID | PENDING owner selection |
| Builder agent UUID | PENDING |
| Registered Pi Durable adapter URL | PENDING |
| Repair episode UUID | PENDING |
| Assigned canonical task UUID | PENDING |
| Workspace UUID | PENDING |
| Beads ledger path | PENDING |
| Owner approval / controlled receipt | NOT APPROVED |

The existing local binding names company
`0af683d6-f3f5-486d-940b-b5836ca795dc`; that is discovery evidence, not the
owner's target selection. Record UUIDs and paths here or in controlled Console
fields. Never put tokens, credentials, or private episode contents in chat or
this proposal.

## Proposed wake

Wake body: existing canonical task ID, selected builder ID, deterministic
external run ID, and this static instruction with the selected episode/task IDs:

> Repair Company OS world episode {episode_id} for assigned task {task_id}.
> First call world_history with repair_episode_id {episode_id} through your
> authorized tools. Use the retained reproduction and pinned dependency sources
> to propose a corrected definition and regression examples. Preserve existing
> examples. Submit the candidate for human review; human acceptance and the
> canonical verifier own completion. Do not accept the candidate yourself or
> close the task or Bead.

## Exact proposed read scope

Only the named episode / repair: retained arguments, state, clock value,
failure details, failed definition source, pinned dependency sources, and
reproduction examples. The wake body itself contains IDs and static instructions,
not these private contents. Reads must be mediated by authenticated Company OS
tools and current task/run admission. This proposal grants no standing access,
no access to all World memory, and no authorization for future episodes.

Before implementing or enabling the wake, verify that the tool path enforces
this episode/task/run binding and the approved fields; a prompt alone cannot
enforce access scope. Keep ordinary execution admission, run binding, human
acceptance, and deterministic verification mandatory.

## Decision

HOLD until the owner names the complete binding and explicitly authorizes the
listed fields for that builder, episode, and registered Pi URL. Automatic
approval review rejected the runtime edit because the destination and indirect
private-context egress scope were not explicitly authorized. The owner's latest
response affirmed this hold; it did not approve a destination or private read.
