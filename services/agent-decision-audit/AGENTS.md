# Agent Decision Audit

Keep this product usable independently of Company OS and Agent-me's runtime.
Agent-me is an extraction/review/export integration, not a runtime prerequisite.

For real-data validation, select histories for usable decisions, preceding
observations, outcomes, and user feedback. Do not pick a file merely because it
already has a reviewed flag. On 2026-11-16 the user rejected an export with
17 events and one tool call; a substantive replacement had 972 events and
363 calls. A sparse export with zero findings does not validate audit quality.

Preserve the distinction between exploratory redacted-record inspection,
contributor-reviewed export, confirmed finding, and executed policy evaluation.
Never set contributor-review confirmation on the user's behalf. Private
histories and review packets belong outside this repository; source fixtures
must be synthetic. Keep observed failures separate from hypotheses and include
positive controls when inspecting failure-rich sessions.

Verify: `python3 -m unittest discover -s services/agent-decision-audit/tests -v`.
