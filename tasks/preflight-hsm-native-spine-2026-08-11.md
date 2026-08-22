Goal:    Convert the Hermes-dependency direction into a concrete HSM-II-native spine plan with at least one repo change that makes the target architecture explicit and actionable.
Risk 1:  Existing Hermes compatibility code has runtime callers -> if this happens: preserve compatibility and introduce HSM-native naming as aliases or docs first.
Risk 2:  Scope is too large for one safe patch -> if this happens: land an architecture contract and migration plan, then identify the next small implementation slice.
Risk 3:  Memory/skill/adapter surfaces are split across several modules -> if this happens: map the current seams before editing code.
Abort if: A required migration would delete or rename live runtime entry points without tests or a reversible compatibility path.
