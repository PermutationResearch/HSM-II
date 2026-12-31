---
name: stencil-checkout
description: Compare Checkout trees and microVM build artifacts in the Blood ports using local fixtures.
---

Use a disposable tree with an unchanged file, an edit and a rename. Run `tools/stencil/run bdiff before after` on two files, `tools/stencil/run bhash` on their contents and `tools/stencil/run bdu` on the test tree. Review changes from `blood-sd` or `bsed` on copies. Confirm the original tree is unchanged.

Check a build with `tools/stencil/run stencil image FILE` before running it. Compare format and machine with the target. Verify a Windows drive only on a Windows host with an unused letter. A cross-build checks the file format. Test microVM isolation with a real guest and record its backend separately from fixture startup timings.
