# Company OS UX principles

Company OS should help people feel: **“This matters, I’m moving it forward,
and I can see what I’ve achieved.”** This is the product-wide UX standard for
the desktop, console, and other authored company surfaces.

## Meaningful goals

Begin with an outcome the user values. Help them explain why it matters and
what a useful result looks like. Keep that intent available beside the work
and the resulting artifact. Operational metrics support this purpose.

## Effort and agency

Make the user's contribution visible: their brief, priorities, owner choices,
feedback, and approval decisions. Show the consequences of those choices.
Automation should increase their ability to act; do not manufacture busywork
to create a feeling of effort.

## Results and control

Distinguish requested outcomes, activity, delivered artifacts, and verified
results. A finished run alone does not prove the user's goal was achieved.
Let users inspect evidence and decide whether a result is useful. Provide
clear next actions and supported ways to steer work. Offer pause, revision,
or approval controls only where the runtime actually supports them, and make
their scope clear.

## Review questions

- Can the user explain what this work is for and what success looks like?
- Can they see how their own choices affected the work?
- Can they compare the result with their original intent?
- Can they tell what is complete, uncertain, blocked, or awaiting judgment?
- Is their next supported action clear, with its consequences explained?

The first implementation applies this to the console's workspace orientation
and first-task flow: goal-first guidance, an editable brief, the submitted
direction beside the output, and links to task priorities and approvals.
These changes are an initial slice, not evidence of product-wide adoption.

## Native desktop application

Zeron's selected-goal task view shows the saved Company OS description as
purpose and success context. Missing descriptions are explicit; the desktop
does not infer success criteria or mark a goal achieved from task completion.

Activity keeps the recorded actor, action, subject, and event origin. It does
not label an actor as “you” without a verified current-user match, or present a
caller-posted event as a trusted system receipt. Brief text remains in the
task reader rather than being copied into the activity cache.

In workflow outcome review, **Compare saved brief** opens the task beside the
run's recorded result and expands the available checks. On narrow windows the
views stack. Result quality and execution integrity remain distinct, and
missing or withheld results stay explicit. The brief is the current saved task
specification; this view does not provide an immutable original-run snapshot.

Refresh rereads records; it does not restart work. Cancel confirmation dismisses
an approval choice; it does not cancel the run. Approval help scopes decisions
to the displayed request. Unsupported desktop decisions offer a browser
workspace handoff without changing the authority requirement.
