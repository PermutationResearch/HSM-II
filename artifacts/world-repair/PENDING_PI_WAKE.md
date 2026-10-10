# Pi wake proposal — pending destination authorization

This is a review artifact, not an executable configuration. The dispatch handler
has not been changed to send this prompt, and no external wake has been sent.

Destination: the exact registered Pi Durable adapter URL of the human-selected
builder agent for the enrolled company. That builder UUID and URL still need to
be identified and authorized. The local binding identifies company
`0af683d6-f3f5-486d-940b-b5836ca795dc`; it does not identify the intended repair
workspace or builder.

Wake body: existing canonical task ID, selected builder ID, deterministic
external run ID, and this static instruction with the episode/task IDs:

> Repair Company OS world episode {episode_id} for assigned task {task_id}.
> First call world_history with repair_episode_id {episode_id} through your
> authorized tools. Use the retained reproduction and pinned dependency sources
> to propose a corrected definition and regression examples. Preserve existing
> examples. Submit the candidate for human review; human acceptance and the
> canonical verifier own completion. Do not accept the candidate yourself or
> close the task or Bead.

Private context scope: the selected episode's exact retained arguments, state,
clock value, failure details, failed definition source, pinned dependency
sources, and reproduction examples, retrieved through the existing authenticated
Company OS world tools. The wake request itself contains no bulk private context.
Existing tool permissions, run binding, ordinary execution admission, and human
acceptance remain mandatory.

Automatic approval review rejected the runtime source edit because indirect
private-context egress requires explicit payload-and-destination authorization.
Confirm the deployment environment, company, builder UUID and registered Pi URL,
workspace UUID and ledger path, and permission for that builder to read this
context before enabling unattended Pi execution.
