# Update check offers versions that break our plugins

Our plugin asks for `^0.2.3` and the updater installed 0.3.0, which broke it. By the
semver rules a caret on a 0.x version must not move to the next minor. The updater also
picked 1.0.0-beta.2 over 1.0.0-beta.11, and people on stable releases were offered
betas they never asked for.
