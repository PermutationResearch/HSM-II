# Blood Chat live interactions

Run code through the approval-gated terminal_lua tool or the local bterm ctl lua command.

- The current session exposes cx.tsp methods for state, change, focus, edit, send, undo, redo, next and previous. The application confirms changes with a frame. Sliders support unsigned integer steps, two-thumb ranges and streaming input during drag. Double and triple presses select words and rows. Date and calendar accept validated ISO dates. OTP reports a focus index and masks state. Menu choices send their action identifiers.
- The window API exposes panes, tabs, documents, databases, browser navigation, host listing, scheduled tasks and plugin context collection. Plugins can register commands and handlers for settings_changed and command_finished. Reload a plugin through cx.plugins:reload(name). cx:ask_carly(text) stages a visible agent draft. It does not send the draft.
- Use tern.carly.tasks() for the current session, tasks("all") for saved sessions in the same socket profile, pending() to inspect queued prompts and ack(id,at) to mark one handled. Set heartbeat(seconds) to 300 or more and heartbeat(0) to disable. Existing schedule, cancel, pause, resume and replacement by id remain available.
- A prompt defaults to a review queue. Explicit delivery="local" requests a text-only response from Apple's on-device model with no tools. This requires macOS 26 or later, Swift and an available model. It is unavailable to plugin-created schedules. No connection to a paid provider is made by this mode.
- Chat startup reconnects saved schedules for the same control socket. A closed app runs no timers. Reopening after a missed interval coalesces elapsed ticks. Saved local task state and results are stored in the profile under .local/state/bterm/schedules. Earlier unscoped task files are left untouched.
- Command watches use visible shell blocks and can miss changes. The implementation covers individual date changes and menu actions, not full popovers or all Tern widgets. The model responder is local text generation, not an unattended agent with authority to edit a project.

## Reviewed repairs and window changes

The agent's repair tool accepts a single path. First read the file. When the user has requested a repair and the preview fits, the agent can select repair without writing a replacement itself. It requires use rights and ordinary read and edit authority. A second read must match the original preview and a read after the edit checks the result. Check the status for a mismatch. A procedure rollback stops future use and does not reverse earlier file changes.

For closed UTF-8 documents, use await(cx.docs:read(path)), outline, search, edit, append, write or save. Open editor buffers are outside this API. Save confirms a closed file exists. Use await(cx.db:open(path)) on existing SQLite files. Query, tables and schema work on read-only handles. Exec requires opening with read_only=false. Both APIs support :next callbacks on the window worker and require the plugin filesystem grant.

Use cx.session:panes(), pane, tabs, read, tab_of and resolve to inspect a local window. Use cx.layout:new_tab(), split, move, focus and close for local arrangements. Command availability is checked at listing and dispatch. Registered bindings can be invoked with cx.plugins:key(name,chord). Global keyboard routing is separate.

A calendar with an ISO date or month displays a Monday-first grid. Click a day for a change request or the header arrows for a month request. A program may set an ordered pair of dates. Control events remain requests until the program sends a replacement frame.
