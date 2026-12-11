# Composer and current native UI verification

Current source passed all **1530 UI library tests**, zero failures, in23.48sec. This full-suite run had scoped localhost permission, so the14 previously sandbox-blocked IPC checks ran normally. Four focused composer cases passed before and after the geometry proof.

The production correction accounts for both28px utility controls and their2px gaps in the model selector travel. Removing only this correction reproduces the original29.5px jump at the multiline layout commit (modelx447→476.5), with the strict existing continuity assertion failing. Source was restored byte-for-byte to SHA256 `f21be03e386ab5a4caadbf8cd45375b5fda230117609be0d3f05555a1780fe15` before rebuilding green.

The original narrow fixture incorrectly demanded a compact49px composer despite187px text capacity, below the existing200px compact minimum. The436px case now has its own fresh-window normal-layout test with exact expanded104px height,17px text origin, and both utility controls in the model anchor. The592/768/1232px cases retain their original forward/reverse interpolation phases and strict tolerances. Terminal checks join the actual remaining DockReflow correction instead of assuming routeamount1 ends both clocks.

Final checks: rustfmtcheck and gitdiffcheck passed; scoped agent-red-squigglies passed. Shared-tree doctor exited0 with0fatal and2 previously known unrelated untracked migration warnings. The accidental whole-shared-tree drift run reported3 unrelated warnings; the correctly scoped owned-file rerun passed. No source commits were created in the shared desktop checkout.

The full suite includes the public401 recovery chip diagnostic-preservation regression, terminal-error observer without user interaction, complete-child incrementalSVG parsing, SVG safety/fonts/budgets, OpenUI/HTML components, composer and streaming/transcript regressions. This is actual native UI component/test execution; it does not establish native live-LLM screenshot or deployed backend end-to-end success. Parent owns those checks.

Exact commands, executable/source hashes, phase logs and disk samples are recorded in the `ui-composer-*-receipt.json` and `ui-full-library-current-green-receipt.json` files. The verified completed test executable was then removed to make room for final API/native app builds; all source, logs, metadata and dependencies remain.
