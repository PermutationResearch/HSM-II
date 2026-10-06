--!strict

type BeadsCounts = {
	open: number,
	ready: number,
	in_progress: number,
	blocked: number,
	deferred: number,
}

type BeadsIssue = {
	id: string,
	title: string,
	priority: number,
	assignee: string?,
}

type BeadsState = {
	phase: "checking" | "ready" | "error",
	message: string,
	counts: BeadsCounts?,
	items: { BeadsIssue },
	attempt: number,
}

type ReadinessState = {
	phase: "checking" | "ready" | "error",
	message: string,
	url: string?,
	attempt: number,
	beads: BeadsState?,
}

local function trim(value: string): string
	return (string.gsub(string.gsub(value, "^%s+", ""), "%s+$", ""))
end

local function companyos_repo(): string?
	local configured = tern.getenv("HSM_COMPANY_OS_REPO")
	if configured ~= nil and configured ~= "" then
		return configured
	end
	local plugin_dir = tern.plugin.dir
	if plugin_dir ~= nil and plugin_dir ~= "" then
		return plugin_dir .. "/../.."
	end
	return nil
end

-- One Company OS command for every probe and action. window.luau resolves the
-- same order; keep the two in step. The checkout's bash launcher is preferred
-- over the public `companyos` wrapper because that wrapper needs Node on PATH,
-- which GUI-launched Tern hosts often do not inherit.
local function companyos_argv(arguments: { string }): { string }?
	local argv: { string }
	local configured = tern.getenv("HSM_COMPANY_OS_CLI")
	local repo = companyos_repo()
	local home = tern.getenv("HOME")
	if configured ~= nil and configured ~= "" then
		argv = { configured }
	elseif repo ~= nil then
		argv = { "/bin/bash", repo .. "/scripts/company-os" }
	elseif home ~= nil and home ~= "" then
		argv = { home .. "/.local/bin/companyos" }
	else
		return nil
	end
	for _, argument in ipairs(arguments) do
		table.insert(argv, argument)
	end
	return argv
end

-- `br` candidates in order. HSM_COMPANY_OS_BR is an explicit choice and has no
-- fallback. Otherwise try `br` on the daemon's PATH, then ~/.local/bin/br: a
-- GUI-launched Tern daemon often lacks that directory on PATH. window.luau
-- resolves the same order for the palette tabs; keep the two in step.
local function beads_candidates(): { string }
	local configured = tern.getenv("HSM_COMPANY_OS_BR")
	if configured ~= nil and configured ~= "" then
		return { configured }
	end
	local candidates = { "br" }
	local home = tern.getenv("HOME")
	if home ~= nil and home ~= "" then
		table.insert(candidates, home .. "/.local/bin/br")
	end
	return candidates
end

-- Starts `br <args>` with the first candidate that spawns; `done` runs later
-- with its result. Returns nil on success, else why nothing could start.
local function run_br(args: { string }, options: ProcessOptions, done: (ProcessResult) -> ()): string?
	local last = "no Beads CLI candidate"
	for _, candidate in ipairs(beads_candidates()) do
		if string.find(candidate, "/", 1, true) == nil or tern.fs.exists(candidate) then
			local argv: { string } = { candidate }
			for _, argument in ipairs(args) do
				table.insert(argv, argument)
			end
			local ok, failure = pcall(function()
				tern.process.run(argv, options, function(result: ProcessResult)
					done(result)
				end)
			end)
			if ok then
				return nil
			end
			last = candidate .. ": " .. tostring(failure)
		else
			last = candidate .. " does not exist"
		end
	end
	return last
end

local function new_beads_state(): BeadsState
	return {
		phase = "checking",
		message = "Loading the Beads work queue…",
		counts = nil,
		items = {},
		attempt = 0,
	}
end

local function ensure_beads_state(state: ReadinessState): BeadsState
	local beads = state.beads
	if beads == nil then
		beads = new_beads_state()
		state.beads = beads
	end
	return beads
end

-- `mounted` is false only on the synchronous path out of `init`, before the
-- block exists; process callbacks always run after mount.
local function fail_beads(state: ReadinessState, cx: BlockCx, attempt: number, message: string, mounted: boolean)
	local beads = ensure_beads_state(state)
	if attempt ~= beads.attempt then
		return
	end
	beads.phase = "error"
	beads.message = message
	beads.counts = nil
	beads.items = {}
	if mounted then
		cx:render()
	end
end

local function error_message(result: ProcessResult, label: string): string
	local diagnostics = trim(result.stderr)
	local output = trim(result.stdout)
	if result.timed_out then
		return label .. " timed out."
	elseif diagnostics ~= "" then
		return diagnostics
	elseif output ~= "" then
		return output
	end
	return label .. " exited with code " .. tostring(result.status) .. "."
end

local function parse_ready_items(stdout: string): { BeadsIssue }?
	local list_ok, issues = pcall(tern.json.decode, trim(stdout))
	if not list_ok or type(issues) ~= "table" then
		return nil
	end
	local items: { BeadsIssue } = {}
	for _, issue in ipairs(issues) do
		if type(issue) == "table" and type(issue.id) == "string" and type(issue.title) == "string" then
			local priority = if type(issue.priority) == "number" then issue.priority else 4
			local assignee = if type(issue.assignee) == "string" then issue.assignee else nil
			table.insert(items, {
				id = issue.id,
				title = issue.title,
				priority = priority,
				assignee = assignee,
			})
		end
	end
	return items
end

local function refresh_beads(state: ReadinessState, cx: BlockCx, mounted: boolean)
	local beads = ensure_beads_state(state)
	beads.attempt += 1
	local attempt = beads.attempt
	beads.phase = "checking"
	beads.message = "Loading the Beads work queue…"
	beads.counts = nil
	beads.items = {}
	if mounted then
		cx:render()
	end

	local cwd = companyos_repo()
	if cwd == nil then
		fail_beads(state, cx, attempt, "Set HSM_COMPANY_OS_REPO to the Beads workspace path.", mounted)
		return
	end

	local options: ProcessOptions = { timeout_ms = 10000, cwd = cwd, env = { RUST_LOG = "error" } }

	local function on_ready(ready_result: ProcessResult)
		if attempt ~= beads.attempt then
			return
		end
		if ready_result.status ~= 0 then
			fail_beads(state, cx, attempt, error_message(ready_result, "Ready Beads list"), true)
			return
		end
		local items = parse_ready_items(ready_result.stdout)
		if items == nil then
			fail_beads(state, cx, attempt, "Beads returned an unreadable ready list.", true)
			return
		end
		beads.items = items
		beads.phase = "ready"
		beads.message = "Read-only Beads snapshot loaded."
		cx:render()
	end

	local function on_stats(stats_result: ProcessResult)
		if attempt ~= beads.attempt then
			return
		end
		if stats_result.status ~= 0 then
			fail_beads(state, cx, attempt, error_message(stats_result, "Beads summary"), true)
			return
		end

		local decoded_ok, stats = pcall(tern.json.decode, trim(stats_result.stdout))
		if not decoded_ok or type(stats) ~= "table" or type(stats.summary) ~= "table" then
			fail_beads(state, cx, attempt, "Beads returned an unreadable summary.", true)
			return
		end
		local summary = stats.summary
		local open = summary.open_issues
		local ready = summary.ready_issues
		local in_progress = summary.in_progress_issues
		local blocked = summary.blocked_issues
		local deferred = summary.deferred_issues
		if type(open) ~= "number" or type(ready) ~= "number" or type(in_progress) ~= "number"
			or type(blocked) ~= "number" or type(deferred) ~= "number" then
			fail_beads(state, cx, attempt, "Beads summary is missing work queue counts.", true)
			return
		end
		beads.counts = {
			open = open,
			ready = ready,
			in_progress = in_progress,
			blocked = blocked,
			deferred = deferred,
		}
		beads.message = "Loading ready work…"
		cx:render()

		local ready_failure = run_br({ "ready", "--limit", "5", "--json" }, options, on_ready)
		if ready_failure ~= nil then
			fail_beads(state, cx, attempt, "Could not list ready Beads: " .. ready_failure, true)
		end
	end

	local failure = run_br({ "stats", "--no-activity", "--json" }, options, on_stats)
	if failure ~= nil then
		fail_beads(
			state,
			cx,
			attempt,
			"Beads CLI (br) could not start (" .. failure .. "). Put br on PATH, install it at ~/.local/bin/br, or set HSM_COMPANY_OS_BR.",
			mounted
		)
	end
end

local function refresh(state: ReadinessState, cx: BlockCx, mounted: boolean)
	state.attempt += 1
	local attempt = state.attempt
	state.phase = "checking"
	state.message = "Checking Company OS workspace, API, and AgentChat readiness…"
	state.url = nil
	if mounted then
		cx:render()
	end

	local argv = companyos_argv({ "status" })
	if argv == nil then
		state.phase = "error"
		state.message = "Company OS CLI is unavailable. Set HSM_COMPANY_OS_CLI to its path."
		if mounted then
			cx:render()
		end
		refresh_beads(state, cx, mounted)
		return
	end

	local ok, failure = pcall(function()
		tern.process.run(argv, { timeout_ms = 15000 }, function(result: ProcessResult)
			if attempt ~= state.attempt then
				return
			end
			local output = trim(result.stdout)
			local diagnostics = trim(result.stderr)
			local url = string.match(output, "^company%-os:%s*(https?://%S+)")
			if result.status == 0 and url ~= nil then
				state.phase = "ready"
				state.url = url
				state.message = "Workspace, API, and AgentChat are ready."
			else
				state.phase = "error"
				if result.timed_out then
					state.message = "Readiness check timed out after 15 seconds."
				elseif diagnostics ~= "" then
					state.message = diagnostics
				elseif output ~= "" then
					state.message = output
				elseif result.status == 0 then
					state.message = "Company OS returned no workspace URL."
				else
					state.message = "Company OS status exited with code " .. tostring(result.status) .. "."
				end
			end
			cx:render()
		end)
	end)
	if not ok then
		state.phase = "error"
		state.message = "Could not run Company OS status: " .. tostring(failure)
		if mounted then
			cx:render()
		end
	end
	refresh_beads(state, cx, mounted)
end

local function refresh_button(phase: "checking" | "ready" | "error"): Node
	-- Use the public TSP node builder for `el`. The installed 0.5.0 host
	-- reports `ui.el` as nil despite exposing it in `tern.d.luau`.
	return tern.ui.node("el", {
		tag = "button",
		text = if phase == "checking" then "Checking…" elseif phase == "error" then "Try again" else "Refresh all",
		actions = { click = "refresh" },
		attrs = { ["aria-label"] = if phase == "error" then "Retry Company OS and Beads checks" else "Refresh Company OS and Beads status" },
	})
end

local function status_label(phase: "checking" | "ready" | "error"): string
	if phase == "ready" then
		return "READY"
	elseif phase == "error" then
		return "NEEDS ATTENTION"
	end
	return "CHECKING"
end

local function status_tone(phase: "checking" | "ready" | "error"): string
	if phase == "ready" then
		return "good"
	elseif phase == "error" then
		return "bad"
	end
	return "accent"
end

local function beads_card(beads: BeadsState): Node
	if beads.phase == "checking" then
		return tern.ui.card("Beads work queue", {
			tern.ui.row({
				tern.ui.badge("LOADING", "accent"),
				tern.ui.text("Reading ready, active, and blocked work…"),
			}),
			tern.ui.progress(nil, "Loading Beads summary and ready items"),
		})
	elseif beads.phase == "error" or beads.counts == nil then
		return tern.ui.card("Beads work queue", {
			tern.ui.row({
				tern.ui.badge("UNAVAILABLE", "bad"),
				tern.ui.text("The Beads snapshot could not be loaded."),
			}),
			tern.ui.text(beads.message),
			tern.ui.text(tern.ui.span("Set HSM_COMPANY_OS_BR or HSM_COMPANY_OS_REPO if this checkout differs.", "muted")),
		})
	end

	local counts = beads.counts
	local ready_items: { any } = {}
	for _, issue in ipairs(beads.items) do
		local assignee = if issue.assignee == nil then "Unassigned" else issue.assignee
		table.insert(ready_items, {
			label = tern.ui.span(issue.title, "strong"),
			detail = issue.id .. "  ·  P" .. tostring(issue.priority) .. "  ·  " .. assignee,
		})
	end

	local work: { Node } = {
		tern.ui.row({
			tern.ui.badge(tostring(counts.ready) .. " ready", "good"),
			tern.ui.badge(tostring(counts.in_progress) .. " in progress", "accent"),
			tern.ui.badge(tostring(counts.blocked) .. " blocked", if counts.blocked > 0 then "warn" else "good"),
			tern.ui.badge(tostring(counts.open) .. " open", "muted"),
		}),
		tern.ui.rule("Ready to pick up"),
	}
	if #ready_items > 0 then
		table.insert(work, tern.ui.list(ready_items))
	else
		table.insert(work, tern.ui.text("No unblocked Beads are ready to pick up."))
	end
	table.insert(work, tern.ui.text(tern.ui.span("Top five ready issues · Open a Beads queue from the command palette for details.", "muted")))
	return tern.ui.card("Beads work queue", work)
end

local function refresh_phase(state: ReadinessState): "checking" | "ready" | "error"
	local beads = ensure_beads_state(state)
	if state.phase == "checking" or beads.phase == "checking" then
		return "checking"
	elseif state.phase == "error" or beads.phase == "error" then
		return "error"
	end
	return "ready"
end

-- Status line poller. Tern disables any hook that overruns its wall-clock
-- budget until the next reload, and the window half's budget is 50 ms against
-- 2 s here, so the process spawn lives in this half. It publishes only the
-- phase under STATUS_KEY in `tern.kv`; window.luau copies it into the status
-- formatter's cache from a cheap timer. Keep STATUS_KEY in step with it.
local STATUS_KEY = "status_phase"
local STATUS_POLL_MS = 60000
local STATUS_TIMEOUT_MS = 15000

local published_status: string? = nil

local function publish_status(phase: string)
	if published_status == phase then
		return
	end
	-- `tern.kv.set` raises on a write failure; the next poll retries.
	if pcall(tern.kv.set, STATUS_KEY, phase) then
		published_status = phase
	end
end

-- The timer re-arms before it works, so a failure cannot end the chain, and a
-- check slower than the interval cannot overlap the next one (the timeout is
-- shorter than the interval).
local function poll_status()
	tern.timer(STATUS_POLL_MS, poll_status)
	local argv = companyos_argv({ "status" })
	if argv == nil then
		publish_status("error")
		return
	end
	local ok = pcall(function()
		tern.process.run(argv, { timeout_ms = STATUS_TIMEOUT_MS }, function(result: ProcessResult)
			local ready = result.status == 0
				and string.match(trim(result.stdout), "^company%-os:%s*https?://%S+") ~= nil
			publish_status(if ready then "ready" else "error")
		end)
	end)
	if not ok then
		publish_status("error")
	end
end

-- Load stays O(1): the first check runs from a zero-delay timer, not here.
tern.timer(0, poll_status)

tern.block.define("readiness", {
	init = function(cx: BlockCx, _args: { string }, _saved: any): ReadinessState
		local state: ReadinessState = {
			phase = "checking",
			message = "Checking Company OS readiness…",
			url = nil,
			attempt = 0,
			beads = new_beads_state(),
		}
		refresh(state, cx, false)
		return state
	end,
	view = function(state: ReadinessState, _cx: BlockCx): BlockView
		local beads = ensure_beads_state(state)
		local phase = state.phase
		local label = status_label(phase)
		local status_content: { Node } = {
			tern.ui.text(state.message),
		}
		if phase == "checking" then
			table.insert(status_content, tern.ui.progress(nil, "Checking workspace, API, and AgentChat"))
		end

		if phase == "ready" and state.url ~= nil then
			table.insert(status_content, tern.ui.text(tern.ui.link("Open workspace", state.url)))
		elseif phase == "error" then
			table.insert(status_content, tern.ui.text(tern.ui.span("Retry the check after addressing the message above.", "muted")))
		end

		local main: { Node } = {
			tern.ui.card("Company OS health", {
				tern.ui.row({
					tern.ui.badge(label, status_tone(phase)),
					refresh_button(refresh_phase(state)),
				}),
				tern.ui.col(status_content),
			}),
			beads_card(beads),
		}
		table.insert(main, tern.ui.text(tern.ui.span("Read-only · Refresh all, F5, or r to check again.", "muted")))
		return {
			main = tern.ui.col(main),
		}
	end,
	title = function(_state: ReadinessState): string
		return "Company OS cockpit"
	end,
	key = function(state: ReadinessState, key: Key, cx: BlockCx): boolean
		if key.name == "f5" or (key.name == "r" and not key.ctrl and not key.alt and not key.meta) then
			if state.phase == "checking" or ensure_beads_state(state).phase == "checking" then
				return true
			end
			refresh(state, cx, true)
			return true
		end
		return false
	end,
	event = function(state: ReadinessState, ev: UiEvent, cx: BlockCx)
		if ev.ev == "action" and ev.act == "refresh" then
			if state.phase == "checking" or ensure_beads_state(state).phase == "checking" then
				return
			end
			refresh(state, cx, true)
		end
	end,
})
