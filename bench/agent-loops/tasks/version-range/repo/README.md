# version-range

`compare(a, b)` orders two versions by semver precedence. `satisfies(version, range)`
accepts an exact version, `^x.y.z` or `~x.y.z`. `best(versions, range)` returns the highest
match or `null`. A pre-release only satisfies a range whose own version is a pre-release of
the same major, minor and patch. Build metadata (`+...`) never affects ordering.
