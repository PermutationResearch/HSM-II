# Company OS native desktop helper

A local macOS 14+ executable for the governed Company OS desktop adapter. It reads one JSON object on stdin, emits one JSON object on stdout, then exits. There is no HTTP listener, shell execution, AppleScript, or arbitrary JavaScript surface.

Build with `bash services/company-os-desktop-control/build.sh`. Test with `bash services/company-os-desktop-control/test.sh`. The helper requires the local machine's Swift compiler and Apple frameworks; no downloaded dependencies.

Every request uses `schema: "hsm.company_os.desktop_native.v1"`, `operation`, and a trusted `allowed_bundle_ids` array. `stop_file` optionally names an absolute local emergency-stop file; while it exists, observation and effects are rejected. The backend owns executable pinning, company/run authorization, immutable observation identity, and receipts. Do not expose this helper directly to untrusted callers.

Operations:

- `health` (or `apps`): checks Accessibility and Screen Recording permission without prompting; lists running allowlisted apps. Status is `healthy`, `permissions_required`, or `stopped`.
- `request_permissions`: explicitly requests macOS permission dialogs. Never called as a side effect of health or observation.
- `observe`: requires `target_bundle_id`. Captures only the chosen app's first ordinary on-screen window using ScreenCaptureKit and returns a bounded Accessibility tree. Hidden/minimized apps without an on-screen window cannot be observed.
- `execute`: requires the exact prior `observation` and a governed `request`. Supported request operations are `focus_node`, `set_value`, `type_text`, `key`, `click`, `double_click`, `move`, and `scroll`. `focus_node` with `node_ref: "root"` activates the app. Other input requires the target app already focused. Observe again after focusing.

`content` holds `target_bundle_id`, `pid`, `window_id`, `window_bounds`, `captured_at`, `tree`, and `screenshot: {mime_type, base64}`. Nodes have `node_ref`, `role`, `title`, `enabled`, and optional value/description. Secure-field values are omitted. Tree traversal is limited to 200 nodes and ten levels. Images are JPEGs at most 1000 pixels on their longest side and 400 KB; combined content is limited to 700 KB. Stdin is limited to 1 MiB.

Coordinates are **pixels relative to the returned screenshot**, converted to the target window's screen coordinates using `frame.scale_factor`. Covered points are rejected. Scroll requires bounded `delta_x` and `delta_y` (pixels, each -1000 through 1000). Text is limited to 4096 UTF-16 units. Shortcuts support Command/Cmd/Meta, Control/Ctrl, Option/Alt, Shift, US ANSI letters/digits/punctuation, and common navigation keys. For example, `Meta+Q` and `Command+Q` both map to macOS Command-Q. Unknown or duplicate modifiers are rejected before any effect.

Execution rejects observations older than 30 seconds, restarted apps, changed window IDs, and moved/resized windows. Semantic and keyboard input additionally reject a changed Accessibility tree or focus. All input events are addressed to the selected process. Non-null `postcondition` is rejected before effects because this version does not implement app-level postcondition evaluation. Actions report submission plus a fresh post-observation; submission does not prove that an app handled the event. The caller must inspect the post-observation. If fresh capture fails after submission (including when an app quits), the helper returns a `reconciliation_required` error; the backend records an unknown outcome and blocks automatic retries. An error after submission must not be retried automatically.

Permission grants belong to the helper/host identity shown by macOS. Production packaging should use a stable path and code signature; replacing an unsigned binary may require granting permissions again. This service does not grant itself permissions or modify TCC databases.
