---
name: blood-tla
description: Model concurrent workers, retries, ownership, cancellation and session recovery in TLA+. Use to check a finite model with TLC, test invariants and explain counterexamples in Blood Agent or Blood Chat.
---

# Check a protocol

Identify the property, actors, initial conditions, observable actions and bounds. For a code review, map each action to the actual read, write or lock in the implementation. Separate a read from its later write unless atomicity is guaranteed. State any assumptions.

1. Write a small self-contained TLA+ module. Use finite domains. Include the variable tuple in stuttering and place an intentional self-loop only at a valid terminal state. Keep deadlock checking on.
2. Supply the full module as `spec` to `tla__parse`. Use `tla__symbols` to inspect imported and local definitions. These tools accept text, never file paths.
3. Put INIT and NEXT or SPECIFICATION in `config`, set the constants and name the INVARIANT or PROPERTY. Check a deliberately broken case to see that the property can fail.
4. Use `tla__explore` for one sample, `tla__smoke` for a quick sample of 50 traces, and `tla__check` for a full search of the finite configuration. Pass both `spec` and `config` as strings. Only run trusted models.
5. On a violation, explain the earliest wrong transition. Pass the returned trace object to `tla__replay` for changed variables and source lines, or read the textual states. Keep a regression case and check the fix against the same property.

Report the actual configuration, bounds, state count, result and remaining assumptions. A syntax check, simulation, timeout, or tool failure does not establish correctness. A model check applies only to the specified model. Verify a suspected bug separately against the implementation.
