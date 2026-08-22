# Preflight — shared-tree warning remediation (2026-08-12)

Goal: make every currently warned migration durable and validated, and make the Company OS image workflow ready for genuine default-branch registration without weakening the shared-tree doctor.

Risk 1: an untracked migration is incomplete, collides, or depends on absent schema -> if this happens: keep it uncommitted, report the exact validation failure, and repair only with evidence from the owning source/tests.

Risk 2: shared index or files contain another session's work -> if this happens: inspect the index before every commit, stage only the warning targets, and preserve unrelated working-tree changes.

Risk 3: clearing the workflow warning would require a direct remote-main mutation -> if this happens: prepare a verified commit but stop before push/merge and report the exact remaining default-branch gate.

Abort if: remediation requires deleting migration history, changing an already-applied migration without evidence, force-updating a remote ref, or committing unrelated shared-tree edits.
