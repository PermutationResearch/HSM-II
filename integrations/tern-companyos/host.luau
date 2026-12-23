--!strict

-- The company sections of the cockpit (waiting on you, agents, setup).
local ops = require("./ops")
-- The Today block (what needs you, ranked); defined at the end of this file.
local today = require("./today")
local usage = require("./usage")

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

-- Which Beads list the card shows; `v` cycles them.
type BeadsView = "ready" | "in_progress" | "blocked" | "open"

type BeadsState = {
	phase: "checking" | "ready" | "error",
	message: string,
	counts: BeadsCounts?,
	items: { BeadsIssue },
	attempt: number,
	-- These survive a refresh: the list shown, whether it shows every row,
	-- and the selected row (1-based, into `items`).
	view: BeadsView,
	expanded: boolean,
	selected: number,
	-- The list's node id, learned from its first select event; Tern's
	-- `selected` prop needs the item's full id.
	list_id: string?,
	-- os.time() when the current load began; see `stale`.
	started_at: number?,
}

type HeatFile = {
	path: string,
	lines: number,
	edits: number,
}

type HeatArea = {
	name: string,
	edits: number,
}

type HeatTotals = {
	files: number,
	lines: number,
	test_lines: number,
	edits: number,
}

type HeatState = {
	phase: "checking" | "ready" | "error",
	message: string,
	days: number,
	totals: HeatTotals?,
	hottest: { HeatFile },
	areas: { HeatArea },
	attempt: number,
	-- os.time() when the current measurement began; see `stale`.
	started_at: number?,
}

-- One HTTP probe of a Company OS part; nil while it is in flight.
type ComponentCheck = { ok: boolean, detail: string }

type ReadinessState = {
	phase: "checking" | "ready" | "error",
	message: string,
	url: string?,
	log_path: string?,
	checked_at: string?,
	api: ComponentCheck?,
	console: ComponentCheck?,
	attempt: number,
	beads: BeadsState?,
	heat: HeatState?,
	ops: ops.OpsState,
	-- os.time() when the current health and company check began.
	started_at: number?,
}

-- Every load here times out well inside this (status 15 s, each `br` call
-- 10 s; the code map has its own, longer limit below), so one still
-- "checking" past it lost its callback. That happened
-- live on 2026-10-06: the host VM stopped delivering process callbacks, the
-- card sat on "Loading" for an hour, and `r` did nothing because the check
-- still counted as busy. A stale check no longer blocks a refresh.
local STALE_S = 45
-- The code map may measure a cold checkout for up to its 60 s timeout.
local HEAT_STALE_S = 75

local function stale(started_at: number?, limit: number?): boolean
	return started_at ~= nil and os.time() - (started_at :: number) > (limit or STALE_S)
end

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

-- HSM_COMPANY_OS_BR, else the installer's ~/.local/bin/br when it exists,
-- else `br` from PATH. window.luau resolves the same order for its tabs.
local function beads_candidates(): { string }
	local configured = tern.getenv("HSM_COMPANY_OS_BR")
	if configured ~= nil and configured ~= "" then
		return { configured }
	end
	local candidates = { "br" }
	local home = tern.getenv("HOME")
	if home ~= nil and home ~= "" then
		local installed = home .. "/.local/bin/br"
		local found, exists = pcall(tern.fs.exists, installed)
		if found and exists then
			return { installed, "br" }
		end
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

-- The status line's data. Once a minute the host reads today's report
-- (today.luau), which checks `company-os status` itself, and publishes the
-- phase and how many rows need the user in the plugin's kv store; the window
-- half only reads it. Without a report it falls back to the status check. The
-- window runs on Tern's UI thread, where spawning the check from a timer
-- pushed that hook past its 50 ms budget under memory pressure and Tern
-- disabled it until reload, freezing the segment.
local STATUS_KEY = "status"
local STATUS_POLL_MS = 60000
local STATUS_TIMEOUT_MS = 15000
local status_seq: number? = nil
-- The last count read; a publish that brings none (the cockpit's own status
-- check) keeps it.
local status_needs: number? = nil

local function status_url(result: ProcessResult): string?
	if result.status ~= 0 then
		return nil
	end
	return string.match(trim(result.stdout), "^company%-os:%s*(https?://%S+)")
end

-- `seq` changes on every publish so the window can tell a fresh "ready"
-- from a poller that stopped; the two VMs share no clock.
local function publish_status(phase: "ready" | "error", needs: number?)
	if needs ~= nil then
		status_needs = needs
	end
	if status_seq == nil then
		local ok, previous = pcall(tern.kv.get, STATUS_KEY)
		status_seq = if ok and type(previous) == "table" and type(previous.seq) == "number" then previous.seq else 0
	end
	local seq = (status_seq :: number) + 1
	status_seq = seq
	local ok, failure = pcall(tern.kv.set, STATUS_KEY, { phase = phase, seq = seq, needs = status_needs })
	if not ok then
		tern.log.warn("companyos: could not publish status", failure)
	end
end

local poll_status: () -> ()

-- The status check alone, for when today's report could not be read (Node
-- missing, say): the status line still shows whether the stack is up.
local function poll_status_only()
	-- The count goes back to 0 here: without a report it would be an old one.
	local argv = companyos_argv({ "status" })
	if argv == nil then
		publish_status("error", 0)
		tern.timer(STATUS_POLL_MS, poll_status)
		return
	end
	local ok = pcall(function()
		tern.process.run(argv, { timeout_ms = STATUS_TIMEOUT_MS }, function(result: ProcessResult)
			publish_status(if status_url(result) ~= nil then "ready" else "error", 0)
			tern.timer(STATUS_POLL_MS, poll_status)
		end)
	end)
	if not ok then
		publish_status("error", 0)
		tern.timer(STATUS_POLL_MS, poll_status)
	end
end

poll_status = function()
	-- A report publishes itself (today.luau), so only the fallback is left.
	today.read(function(report)
		if report ~= nil then
			tern.timer(STATUS_POLL_MS, poll_status)
		else
			poll_status_only()
		end
	end)
end

local BEADS_VIEWS: { BeadsView } = { "ready", "in_progress", "blocked", "open" }
local BEADS_VIEW_LABEL: { [BeadsView]: string } = {
	ready = "ready",
	in_progress = "in progress",
	blocked = "blocked",
	open = "open",
}
local BEADS_VIEW_HEAD: { [BeadsView]: string } = {
	ready = "Ready to pick up",
	in_progress = "In progress",
	blocked = "Blocked",
	open = "Open",
}
-- The whole list each time: `br` reads a local file, and the card only
-- trims it when collapsed.
local BEADS_VIEW_ARGS: { [BeadsView]: { string } } = {
	ready = { "ready", "--limit", "0", "--json" },
	in_progress = { "list", "--status", "in_progress", "--json" },
	blocked = { "blocked", "--json" },
	open = { "list", "--status", "open", "--json" },
}
local BEADS_COLLAPSED_ROWS = 5
local BEADS_EXPANDED_LINES = 18

local function new_beads_state(): BeadsState
	return {
		phase = "checking",
		message = "Loading the Beads work queue…",
		counts = nil,
		items = {},
		attempt = 0,
		view = "ready",
		expanded = false,
		selected = 1,
		list_id = nil,
	}
end

local function ensure_beads_state(state: ReadinessState): BeadsState
	local beads = state.beads
	if beads == nil then
		beads = new_beads_state()
		state.beads = beads
	end
	-- A cockpit opened before the selectable list keeps its old state across
	-- a plugin reload.
	if beads.view == nil then
		beads.view = "ready"
		beads.expanded = false
		beads.selected = 1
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
	beads.started_at = os.time()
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
	local failure = run_br({ "stats", "--no-activity", "--json" }, options, function(stats_result: ProcessResult)
		if attempt ~= beads.attempt then return end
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
		beads.message = "Loading " .. BEADS_VIEW_LABEL[beads.view] .. " work…"
		cx:render()

		local ready_argv = table.clone(BEADS_VIEW_ARGS[beads.view])
		local ready_failure = run_br(ready_argv, options, function(ready_result: ProcessResult)
			if attempt ~= beads.attempt then
				return
			end
			if ready_result.status ~= 0 then
				fail_beads(state, cx, attempt, error_message(ready_result, "Ready Beads list"), true)
				return
			end
			local list_ok, decoded = pcall(tern.json.decode, trim(ready_result.stdout))
			if not list_ok or type(decoded) ~= "table" then
				fail_beads(state, cx, attempt, "Beads returned an unreadable " .. BEADS_VIEW_LABEL[beads.view] .. " list.", true)
				return
			end
			-- `br ready` and `br blocked` print an array; `br list` wraps it.
			local issues = if type(decoded.issues) == "table" then decoded.issues else decoded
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
			beads.items = items
			beads.selected = math.clamp(beads.selected, 1, math.max(1, #items))
			beads.phase = "ready"
			beads.message = "Read-only Beads snapshot loaded."
			cx:render()
		end)
		if ready_failure ~= nil then
			fail_beads(state, cx, attempt, "Could not list ready Beads: " .. tostring(ready_failure), true)
		end
	end)
	if failure ~= nil then
		fail_beads(state, cx, attempt, "Could not run Beads: " .. tostring(failure), mounted)
	end
end

local HEAT_TOP = 8
local HEAT_AREAS = 6
local HEAT_TIMEOUT_MS = 60000

local function new_heat_state(): HeatState
	return {
		phase = "checking",
		message = "Measuring source files and recent commits…",
		days = 60,
		totals = nil,
		hottest = {},
		areas = {},
		attempt = 0,
		-- A state made lazily (a cockpit that predates the heat card) has no
		-- measurement in flight; this lets it go stale instead of blocking `r`.
		started_at = os.time(),
	}
end

local function ensure_heat_state(state: ReadinessState): HeatState
	local heat = state.heat
	if heat == nil then
		heat = new_heat_state()
		state.heat = heat
	end
	return heat
end

local function fail_heat(state: ReadinessState, cx: BlockCx, attempt: number, message: string, mounted: boolean)
	local heat = ensure_heat_state(state)
	if attempt ~= heat.attempt then
		return
	end
	heat.phase = "error"
	heat.message = message
	heat.totals = nil
	heat.hottest = {}
	heat.areas = {}
	if mounted then
		cx:render()
	end
end

-- Reads the checkout's code map summary (what `company-os map --summary`
-- prints): totals, the hottest files, and per-area rollups. Measuring a cold
-- checkout can take a while.
local function refresh_heat(state: ReadinessState, cx: BlockCx, mounted: boolean)
	local heat = ensure_heat_state(state)
	heat.attempt += 1
	local attempt = heat.attempt
	heat.started_at = os.time()
	heat.phase = "checking"
	heat.message = "Measuring source files and recent commits…"
	heat.totals = nil
	heat.hottest = {}
	heat.areas = {}
	if mounted then
		cx:render()
	end

	-- `company-os map` is `exec node …` with a bare `node`, which a
	-- desktop-launched Tern's PATH (/usr/bin:/bin:/usr/sbin:/sbin) lacks when
	-- Node comes from Homebrew. So the checkout's map script runs on the Node
	-- ops.luau resolves, with that Node's directory on PATH.
	local repo = companyos_repo()
	local argv = if repo ~= nil
		then { ops.node_path(), repo .. "/scripts/company-os-map.mjs", "--summary", "--top", tostring(HEAT_TOP) }
		else companyos_argv({ "map", "--summary", "--top", tostring(HEAT_TOP) })
	if argv == nil then
		fail_heat(state, cx, attempt, "Company OS CLI is unavailable. Set HSM_COMPANY_OS_CLI to its path.", mounted)
		return
	end
	local options: ProcessOptions = { timeout_ms = HEAT_TIMEOUT_MS, cwd = repo, env = ops.node_env() }
	local ok, failure = pcall(function()
		tern.process.run(argv, options, function(result: ProcessResult)
			if attempt ~= heat.attempt then
				return
			end
			if result.status ~= 0 then
				fail_heat(state, cx, attempt, error_message(result, "Code map"), true)
				return
			end
			local decoded_ok, summary = pcall(tern.json.decode, trim(result.stdout))
			if not decoded_ok or type(summary) ~= "table" or summary.schema ~= "hsm.company_os.code_map_summary.v1"
				or type(summary.totals) ~= "table" or type(summary.hottest) ~= "table" or type(summary.areas) ~= "table" then
				fail_heat(state, cx, attempt, "Company OS returned an unreadable code map.", true)
				return
			end
			local totals = summary.totals
			if type(totals.files) ~= "number" or type(totals.lines) ~= "number"
				or type(totals.testLines) ~= "number" or type(totals.edits) ~= "number" then
				fail_heat(state, cx, attempt, "The code map is missing its totals.", true)
				return
			end
			local hottest: { HeatFile } = {}
			for _, file in ipairs(summary.hottest) do
				if type(file) == "table" and type(file.path) == "string" and type(file.lines) == "number"
					and type(file.edits) == "number" then
					table.insert(hottest, { path = file.path, lines = file.lines, edits = file.edits })
				end
			end
			local areas: { HeatArea } = {}
			for _, area in ipairs(summary.areas) do
				if #areas >= HEAT_AREAS then
					break
				end
				if type(area) == "table" and type(area.name) == "string" and type(area.edits) == "number" and area.edits > 0 then
					table.insert(areas, { name = area.name, edits = area.edits })
				end
			end
			heat.days = if type(summary.days) == "number" then summary.days else 60
			heat.totals = {
				files = totals.files,
				lines = totals.lines,
				test_lines = totals.testLines,
				edits = totals.edits,
			}
			heat.hottest = hottest
			heat.areas = areas
			heat.phase = "ready"
			heat.message = "Read-only code map loaded."
			cx:render()
		end)
	end)
	if not ok then
		fail_heat(state, cx, attempt, "Could not run the code map: " .. tostring(failure), mounted)
	end
end

-- `company-os status` needs both the API host and the Console, and reports a
-- single "not ready". These probes say which one is down; window.luau's
-- status() export checks the same two URLs. Neither probe carries a
-- credential, so a Console whose operator routes fail closed answers this one
-- 401 (or 403): the Console is up and enforcing sign-in, which counts as
-- answering. `company-os status` makes the authorized check.
local PROBE_TIMEOUT_MS = 5000

local function api_base(): string
	local configured = tern.getenv("HSM_CONSOLE_URL")
	if configured == nil or configured == "" then
		return "http://127.0.0.1:3847"
	end
	return (string.gsub(configured, "/$", ""))
end

local function console_base(): string
	local port = tern.getenv("HSM_COMPANY_CONSOLE_PORT") or "3050"
	local numeric_port = tonumber(port)
	if not string.match(port, "^%d+$") or numeric_port == nil or numeric_port < 1 or numeric_port > 65535 then
		port = "3050"
	end
	return "http://127.0.0.1:" .. port
end

local function probe_component(state: ReadinessState, cx: BlockCx, attempt: number, name: "api" | "console", url: string)
	local started = pcall(tern.fetch, url, { timeout_ms = PROBE_TIMEOUT_MS }, function(result: FetchResult)
		if attempt ~= state.attempt then
			return
		end
		local check: ComponentCheck
		local refused_unsigned = name == "console" and (result.status == 401 or result.status == 403)
		if result.error == nil and ((result.status >= 200 and result.status < 300) or refused_unsigned) then
			check = { ok = true, detail = "answers" }
		elseif result.timed_out then
			check = { ok = false, detail = "accepts connections but never answers" }
		elseif result.error ~= nil then
			check = { ok = false, detail = "not answering" }
		else
			check = { ok = false, detail = "answers HTTP " .. tostring(result.status) }
		end
		state[name] = check
		cx:render()
	end)
	if not started then
		state[name] = { ok = false, detail = "could not be checked" }
	end
end

-- "company-os failed: the workspace is not ready\nlog: /tmp/…" becomes the
-- reason "The workspace is not ready" and a clickable log path.
local function split_status_message(text: string): (string, string?)
	local log_path = string.match(text, "\nlog:%s*(%S+)") or string.match(text, "^log:%s*(%S+)")
	local reason = string.gsub(text, "\n?log:%s*%S+", "")
	reason = trim(string.gsub(reason, "^company%-os failed:%s*", ""))
	if reason == "" then
		reason = "Company OS status reported a failure."
	end
	reason = string.upper(string.sub(reason, 1, 1)) .. string.sub(reason, 2)
	return reason, log_path
end

local function clock(): string?
	local ok, stamp = pcall(os.date, "%H:%M:%S")
	if ok and type(stamp) == "string" then
		return stamp
	end
	return nil
end

local function ops_context(): ops.Context
	return { repo = companyos_repo(), console_base = console_base() }
end

-- A cockpit opened before the company sections existed keeps its old state
-- across a plugin reload.
local function ensure_ops(state: ReadinessState): ops.OpsState
	if state.ops == nil then
		state.ops = ops.new_state()
	end
	return state.ops
end

local function refresh(state: ReadinessState, cx: BlockCx, mounted: boolean)
	state.attempt += 1
	local attempt = state.attempt
	state.started_at = os.time()
	state.phase = "checking"
	state.message = "Checking the API host, the Console, and AgentChat…"
	state.url = nil
	state.api = nil
	state.console = nil
	if mounted then
		cx:render()
	end
	probe_component(state, cx, attempt, "api", api_base() .. "/api/company/health")
	probe_component(state, cx, attempt, "console", console_base() .. "/api/agent-chat-runtime")

	local argv = companyos_argv({ "status" })
	if argv == nil then
		state.phase = "error"
		state.message = "Company OS CLI is unavailable. Set HSM_COMPANY_OS_CLI to its path."
		if mounted then
			cx:render()
		end
		refresh_beads(state, cx, mounted)
		refresh_heat(state, cx, mounted)
		ops.refresh(ensure_ops(state), cx, mounted, ops_context())
		return
	end

	local ok, failure = pcall(function()
		tern.process.run(argv, { timeout_ms = 15000 }, function(result: ProcessResult)
			if attempt ~= state.attempt then
				return
			end
			local output = trim(result.stdout)
			local diagnostics = trim(result.stderr)
			local url = status_url(result)
			publish_status(if url ~= nil then "ready" else "error")
			state.checked_at = clock()
			state.log_path = nil
			if url ~= nil then
				state.phase = "ready"
				state.url = url
				state.message = "The workspace, API host, and AgentChat all answer."
			else
				state.phase = "error"
				if result.timed_out then
					state.message = "The readiness check timed out after 15 seconds."
				elseif diagnostics ~= "" or output ~= "" then
					state.message, state.log_path = split_status_message(if diagnostics ~= "" then diagnostics else output)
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
	refresh_heat(state, cx, mounted)
	ops.refresh(ensure_ops(state), cx, mounted, ops_context())
end

-- Tern's surface tones: neutral, accent, info, success, warning, error,
-- pending, muted, user. Any other name (good, bad, warn) renders untinted.
local function with_tone(node: Node, tone: string?): Node
	if tone ~= nil then
		local props = node.p or {}
		props.tone = tone
		node.p = props
	end
	return node
end

local function key_hint(key: string, label: string): { Span }
	return { tern.ui.span(key, "key"), tern.ui.span(" " .. label, "muted") }
end

local function refresh_button(phase: "checking" | "ready" | "error"): Node
	-- Use the public TSP node builder for `el`. The installed 0.5.0 host
	-- reports `ui.el` as nil despite exposing it in `tern.d.luau`.
	return tern.ui.node("el", {
		tag = "button",
		text = if phase == "checking" then "Checking…" else "↻ Refresh",
		actions = { click = "refresh" },
		attrs = { ["aria-label"] = "Check Company OS and Beads again" },
	})
end

local function component_value(check: ComponentCheck?, url: string): Spans
	if check == nil then
		return { tern.ui.span("checking…", "muted"), tern.ui.span("  " .. url, "muted") }
	end
	return {
		tern.ui.span(if check.ok then "● " else "○ ", if check.ok then "strong" else "error"),
		tern.ui.span(check.detail, if check.ok then "strong" else "error"),
		tern.ui.span("  " .. url, "muted"),
	}
end

-- One plain sentence naming what is wrong, from the per-part probes.
local function health_headline(state: ReadinessState): string
	if state.phase == "checking" then
		return "Checking Company OS…"
	elseif state.phase == "ready" then
		return "Company OS is ready"
	end
	local api, console = state.api, state.console
	if api ~= nil and console ~= nil then
		if not api.ok and not console.ok then
			return "Company OS isn't running"
		elseif not console.ok then
			return "The Console isn't answering"
		elseif not api.ok then
			return "The API host isn't answering"
		end
	end
	return "Company OS isn't ready"
end

local function health_next_step(state: ReadinessState): Spans?
	if state.phase ~= "error" then
		return nil
	end
	local console = state.console
	if console ~= nil and not console.ok and state.api ~= nil and state.api.ok then
		return {
			tern.ui.span("Next: ", "strong"),
			"run “Start Company OS” from the palette; if the Console still never answers, restart its dev server, then press ",
			tern.ui.span("r", "key"),
			".",
		}
	end
	return {
		tern.ui.span("Next: ", "strong"),
		"run “Start Company OS” from the command palette, then press ",
		tern.ui.span("r", "key"),
		" to check again.",
	}
end

local function health_card(state: ReadinessState): Node
	local phase = state.phase
	local badge = if phase == "ready"
		then tern.ui.badge("Ready", "success")
		elseif phase == "error" then tern.ui.badge("Not ready", "error")
		else tern.ui.badge("Checking", "pending")
	local content: { Node } = {
		tern.ui.row({ badge, tern.ui.text(tern.ui.span(health_headline(state), "strong")) }),
	}
	if phase == "checking" then
		table.insert(content, tern.ui.progress(nil, "Checking the API host, the Console, and AgentChat"))
	end
	table.insert(content, tern.ui.kv({
		{ { "API host" }, component_value(state.api, api_base()) },
		{ { "Console" }, component_value(state.console, console_base()) },
	}))
	if phase == "error" then
		local reason: { Span | string } = { tern.ui.span("Launcher says: ", "muted"), state.message }
		table.insert(content, tern.ui.text(reason))
		if state.log_path ~= nil then
			table.insert(content, tern.ui.text({ tern.ui.span("Log  ", "muted"), tern.ui.path(state.log_path :: string) }))
		end
		local next_step = health_next_step(state)
		if next_step ~= nil then
			table.insert(content, tern.ui.text(next_step))
		end
	elseif phase == "ready" and state.url ~= nil then
		table.insert(content, tern.ui.text({ tern.ui.link("Open workspace", state.url :: string), tern.ui.span("  " .. (state.url :: string), "muted") }))
	end
	return with_tone(tern.ui.card("Company OS health", content), if phase == "error" then "error" else nil)
end

local PRIORITY_STYLE: { [number]: string } = { [0] = "error strong", [1] = "strong" }

local function beads_card(beads: BeadsState): Node
	if beads.phase == "checking" then
		local loading: { Node } = {
			tern.ui.row({
				tern.ui.badge("Loading", "pending"),
				tern.ui.text(tern.ui.span(beads.message, "muted")),
			}),
			tern.ui.progress(nil, "Reading ready, active, and blocked work"),
		}
		if stale(beads.started_at) then
			table.insert(loading, tern.ui.text({
				tern.ui.span("No reply from br in " .. tostring(STALE_S) .. " s. Press ", "muted"),
				tern.ui.span("r", "key"),
				tern.ui.span(" to try again; if it stays here, run ", "muted"),
				tern.ui.span("tern plugin reload", "strong"),
				tern.ui.span(".", "muted"),
			}))
		end
		return tern.ui.card("Beads work queue", loading)
	elseif beads.phase == "error" or beads.counts == nil then
		return with_tone(tern.ui.card("Beads work queue", {
			tern.ui.row({
				tern.ui.badge("Unavailable", "error"),
				tern.ui.text(tern.ui.span("The Beads snapshot could not be loaded.", "strong")),
			}),
			tern.ui.text(beads.message),
			tern.ui.text(tern.ui.span("Put br on PATH or set HSM_COMPANY_OS_BR; set HSM_COMPANY_OS_REPO if this checkout differs.", "muted")),
		}), "warning")
	end

	local counts = beads.counts
	local function view_badge(view: BeadsView, count: number, tone: string): Node
		local label = tostring(count) .. " " .. BEADS_VIEW_LABEL[view]
		local badge = tern.ui.badge(if view == beads.view then "▸ " .. label else label, tone)
		local props = badge.p or {}
		props.actions = { click = "beads-view=" .. view }
		badge.p = props
		return badge
	end
	local work: { Node } = {
		tern.ui.row({
			view_badge("ready", counts.ready, if counts.ready > 0 then "success" else "neutral"),
			view_badge("in_progress", counts.in_progress, "accent"),
			view_badge("blocked", counts.blocked, if counts.blocked > 0 then "warning" else "neutral"),
			view_badge("open", counts.open, "neutral"),
		}),
	}
	if #beads.items == 0 then
		table.insert(work, tern.ui.text(tern.ui.span(
			if beads.view == "ready" then "Nothing unblocked is ready to pick up." else "No " .. BEADS_VIEW_LABEL[beads.view] .. " issues.",
			"muted"
		)))
	else
		local shown = if beads.expanded then #beads.items else math.min(#beads.items, BEADS_COLLAPSED_ROWS)
		local rows: { Node } = {}
		for index = 1, shown do
			local issue = beads.items[index]
			local chosen = index == beads.selected
			local detail: { Span | string } = { tern.ui.span(issue.id, "muted") }
			if issue.assignee ~= nil then
				table.insert(detail, tern.ui.span("  · " .. (issue.assignee :: string), "muted"))
			end
			-- Item keys hold no dots (Beads ids do), so an event's item id ends in `.b<row>`.
			table.insert(rows, tern.ui.node("item", {
				key = "b" .. tostring(index),
				label = { tern.ui.span(if chosen then "▸ " else "  ", "strong"), issue.title },
				detail = detail,
				value = { tern.ui.span("P" .. tostring(issue.priority), PRIORITY_STYLE[issue.priority] or "muted") },
			}))
		end
		local list_props: { [string]: any } = { key = "queue" }
		if beads.expanded then
			list_props.max = { lines = BEADS_EXPANDED_LINES }
		end
		if beads.list_id ~= nil then
			list_props.selected = (beads.list_id :: string) .. ".b" .. tostring(beads.selected)
		end
		table.insert(work, tern.ui.text(tern.ui.span(BEADS_VIEW_HEAD[beads.view], "muted")))
		table.insert(work, tern.ui.node("list", list_props, rows))
		local summary = if beads.expanded
			then "All " .. tostring(#beads.items) .. " " .. BEADS_VIEW_LABEL[beads.view]
			else "Top " .. tostring(shown) .. " of " .. tostring(#beads.items) .. " " .. BEADS_VIEW_LABEL[beads.view]
		table.insert(work, tern.ui.text({
			tern.ui.span(summary .. " · ", "muted"),
			tern.ui.span("↑↓", "key"), tern.ui.span(" select  ", "muted"),
			tern.ui.span("enter", "key"), tern.ui.span(" open in OMP  ", "muted"),
			tern.ui.span("e", "key"), tern.ui.span(if beads.expanded then " collapse  " else " show all  ", "muted"),
			tern.ui.span("v", "key"), tern.ui.span(" next list", "muted"),
		}))
	end
	return tern.ui.card("Beads work queue", work)
end

local function group_digits(value: number): string
	local digits = tostring(math.floor(value))
	local grouped = string.reverse((string.gsub(string.reverse(digits), "(%d%d%d)", "%1,")))
	return (string.gsub(grouped, "^,", ""))
end

local function format_count(value: number): string
	if value >= 1000000 then
		return string.format("%.2fM", value / 1000000)
	end
	return group_digits(value)
end

-- The Console's code map, on the origin `company-os status` reported when
-- known, else the local Console port the rest of the cockpit uses.
local function code_map_url(state: ReadinessState): string
	local origin = if state.url ~= nil then string.match(state.url, "^(https?://[^/]+)") else nil
	return (origin or console_base()) .. "/workspace/map"
end

local function heat_card(state: ReadinessState, heat: HeatState): Node
	if heat.phase == "checking" then
		local measuring: { Node } = {
			tern.ui.row({
				tern.ui.badge("Measuring", "pending"),
				tern.ui.text(tern.ui.span("Counting lines and recent edits for every source file…", "muted")),
			}),
			tern.ui.progress(nil, "Measuring the checkout"),
		}
		if stale(heat.started_at, HEAT_STALE_S) then
			table.insert(measuring, tern.ui.text({
				tern.ui.span("No reply from the code map in " .. tostring(HEAT_STALE_S) .. " s. Press ", "muted"),
				tern.ui.span("r", "key"),
				tern.ui.span(" to try again; if it stays here, run ", "muted"),
				tern.ui.span("tern plugin reload", "strong"),
				tern.ui.span(".", "muted"),
			}))
		end
		return tern.ui.card("Code heat", measuring)
	elseif heat.phase == "error" or heat.totals == nil then
		return with_tone(tern.ui.card("Code heat", {
			tern.ui.row({
				tern.ui.badge("Unavailable", "error"),
				tern.ui.text(tern.ui.span("The code map could not be loaded.", "strong")),
			}),
			tern.ui.text(heat.message),
		}), "warning")
	end

	local totals = heat.totals
	local test_share = if totals.lines > 0 then math.floor(totals.test_lines / totals.lines * 100 + 0.5) else 0
	local content: { Node } = {
		tern.ui.row({
			tern.ui.badge(format_count(totals.lines) .. " lines", "muted"),
			tern.ui.badge(format_count(totals.files) .. " files", "muted"),
			tern.ui.badge(tostring(test_share) .. "% tests", "muted"),
			tern.ui.badge(format_count(totals.edits) .. " edits · " .. tostring(heat.days) .. "d", "accent"),
		}),
		tern.ui.rule("Hottest files"),
	}
	if #heat.hottest > 0 then
		local max_edits = heat.hottest[1].edits
		local rows: { { Cell } } = {}
		for _, file in ipairs(heat.hottest) do
			table.insert(rows, {
				tern.ui.path(file.path, companyos_repo()),
				tern.ui.meter_cell(if max_edits > 0 then file.edits / max_edits else 0),
				tostring(file.edits),
				group_digits(file.lines),
			})
		end
		table.insert(content, tern.ui.table({
			{ id = "file", head = "File", grow = 1, truncate = "start" },
			{ id = "heat", head = "", priority = -1 },
			{ id = "edits", head = "Edits", align = "end" },
			{ id = "lines", head = "Lines", align = "end", priority = -2 },
		}, rows))
	else
		table.insert(content, tern.ui.text("No source file was edited in the last " .. tostring(heat.days) .. " days."))
	end
	if #heat.areas > 0 then
		local series: { { any } } = {}
		for _, area in ipairs(heat.areas) do
			table.insert(series, { area.name, area.edits })
		end
		table.insert(content, tern.ui.rule("Edits by area"))
		table.insert(content, tern.ui.bars(series))
	end
	table.insert(content, tern.ui.text({
		tern.ui.link("Open the full code map", code_map_url(state)),
		tern.ui.span("  ·  Edits are commits on the checked-out branch.", "muted"),
	}))
	return tern.ui.card("Code heat", content)
end

local function refresh_phase(state: ReadinessState): "checking" | "ready" | "error"
	local beads = ensure_beads_state(state)
	local heat = ensure_heat_state(state)
	if state.phase == "checking" or beads.phase == "checking" or heat.phase == "checking" then
		return "checking"
	elseif state.phase == "error" or beads.phase == "error" or heat.phase == "error" then
		return "error"
	end
	return "ready"
end

local function workspace_target(state: ReadinessState): string
	return state.url or (console_base() .. "/workspace/start")
end

-- The Console asks a browser for the operator key. `company-os open --print-url`
-- trades that key for a one-time link that signs the browser in, so the plugin
-- never reads the key. The link is opened here, in whichever browser Tern uses
-- for web links, because that browser is the one that needs the session. If
-- the launcher gives no link, the plain URL opens and the Console asks for
-- the key as before.
local SIGNED_IN_OPEN_TIMEOUT_MS = 15000

local function open_workspace_signed_in(state: ReadinessState, cx: BlockCx)
	local fallback = workspace_target(state)
	local argv = companyos_argv({ "open", "--print-url" })
	local started = argv ~= nil
		and pcall(tern.process.run, argv :: { string }, { timeout_ms = SIGNED_IN_OPEN_TIMEOUT_MS }, function(result: ProcessResult)
			local link = if result.status == 0 then string.match(trim(result.stdout), "^https?://%S+$") else nil
			if link ~= nil and string.sub(link, 1, #console_base() + 1) == console_base() .. "/" then
				cx:open(link)
			else
				cx:open(fallback)
			end
		end)
	if not started then
		cx:open(fallback)
	end
end

local function dock(state: ReadinessState): Node
	local hints: { Span | string } = {}
	local function add(parts: { Span })
		if #hints > 0 then
			table.insert(hints, tern.ui.span("   ", "muted"))
		end
		for _, part in ipairs(parts) do
			table.insert(hints, part)
		end
	end
	add(key_hint("r", "refresh"))
	add(key_hint("a", "approvals"))
	if state.log_path ~= nil then
		add(key_hint("l", "open log"))
	end
	add(key_hint("w", "open workspace"))
	add(key_hint("enter", "open bead in OMP"))
	local stamp = if state.checked_at ~= nil then " · checked " .. (state.checked_at :: string) else ""
	add({ tern.ui.span("read-only" .. stamp, "muted") })
	return tern.ui.col({
		tern.ui.row({ refresh_button(refresh_phase(state)), tern.ui.text(hints) }),
	})
end

local function busy(state: ReadinessState): boolean
	local beads = ensure_beads_state(state)
	local checking = (state.phase == "checking" or ops.busy(ensure_ops(state))) and not stale(state.started_at)
	local measuring = ensure_heat_state(state)
	return checking
		or (beads.phase == "checking" and not stale(beads.started_at))
		or (measuring.phase == "checking" and not stale(measuring.started_at, HEAT_STALE_S))
end

-- Opens a governed OMP session on one Beads issue; assigned after
-- tern_binary() below.
local open_in_omp: (state: ReadinessState, issue: BeadsIssue, cx: BlockCx) -> ()

local function move_selection(beads: BeadsState, delta: number): boolean
	local shown = if beads.expanded then #beads.items else math.min(#beads.items, BEADS_COLLAPSED_ROWS)
	if shown == 0 then
		return false
	end
	beads.selected = math.clamp(beads.selected + delta, 1, shown)
	return true
end

local function selected_issue(beads: BeadsState): BeadsIssue?
	if beads.phase ~= "ready" then
		return nil
	end
	return beads.items[beads.selected]
end

-- An item event's row: item ids end in `.b<row>` (see beads_card).
local function event_row(beads: BeadsState, ev: UiEvent): number?
	if type(ev.item) ~= "string" then
		return nil
	end
	local row = tonumber(string.match(ev.item, "%.b(%d+)$"))
	if row == nil or beads.items[row] == nil then
		return nil
	end
	if type(ev.id) == "string" then
		beads.list_id = ev.id
	end
	return row
end

tern.block.define("readiness", {
	init = function(cx: BlockCx, _args: { string }, _saved: any): ReadinessState
		local state: ReadinessState = {
			phase = "checking",
			message = "Checking Company OS readiness…",
			url = nil,
			log_path = nil,
			checked_at = nil,
			api = nil,
			console = nil,
			attempt = 0,
			beads = new_beads_state(),
			heat = new_heat_state(),
			ops = ops.new_state(),
		}
		-- No usage record here: Tern re-runs init for an open cockpit on every
		-- plugin reload. Opening it is counted as `palette:readiness-cockpit`.
		refresh(state, cx, false)
		return state
	end,
	view = function(state: ReadinessState, _cx: BlockCx): BlockView
		-- Until this computer is logged in, every company read fails, so the
		-- setup checklist replaces those sections; afterwards it sits last.
		local company = ensure_ops(state)
		local main: { Node } = { health_card(state) }
		if ops.setup_blocks_everything(company) then
			table.insert(main, ops.setup_card(company))
		else
			table.insert(main, ops.waiting_card(company))
			table.insert(main, ops.agents_card(company))
			table.insert(main, ops.setup_card(company))
		end
		table.insert(main, beads_card(ensure_beads_state(state)))
		table.insert(main, heat_card(state, ensure_heat_state(state)))
		return {
			main = tern.ui.col(main),
			dock = dock(state),
		}
	end,
	title = function(state: ReadinessState): string
		if state.phase == "error" then
			return "Company OS cockpit · not ready"
		end
		return "Company OS cockpit"
	end,
	key = function(state: ReadinessState, key: Key, cx: BlockCx): boolean
		if key.ctrl or key.alt or key.meta then
			return false
		end
		local beads = ensure_beads_state(state)
		if key.name == "up" or key.name == "k" then
			return move_selection(beads, -1)
		elseif key.name == "down" or key.name == "j" then
			return move_selection(beads, 1)
		elseif key.name == "enter" then
			local issue = selected_issue(beads)
			if issue ~= nil then
				usage.record("host", "cockpit:key:open-omp")
				open_in_omp(state, issue, cx)
			end
			return issue ~= nil
		elseif key.name == "e" then
			usage.record("host", "cockpit:key:expand")
			beads.expanded = not beads.expanded
			move_selection(beads, 0)
			return true
		elseif key.name == "v" then
			usage.record("host", "cockpit:key:view")
			local next_view: BeadsView = "ready"
			for index, view in ipairs(BEADS_VIEWS) do
				if view == beads.view then
					next_view = BEADS_VIEWS[index % #BEADS_VIEWS + 1]
				end
			end
			beads.view = next_view
			beads.selected = 1
			refresh_beads(state, cx, true)
			return true
		end
		if key.name == "f5" or key.name == "r" then
			usage.record("host", "cockpit:key:refresh")
			if not busy(state) then
				refresh(state, cx, true)
			end
			return true
		elseif key.name == "l" and state.log_path ~= nil then
			usage.record("host", "cockpit:key:log")
			cx:open(state.log_path :: string)
			return true
		elseif key.name == "w" then
			usage.record("host", "cockpit:key:workspace")
			open_workspace_signed_in(state, cx)
			return true
		elseif key.name == "a" then
			usage.record("host", "cockpit:key:approvals")
			cx:open(ops.approvals_url(ops_context()))
			return true
		elseif key.name == "c" then
			usage.record("host", "cockpit:key:connectors")
			cx:open(ops.connectors_url(ops_context()))
			return true
		end
		local index = tonumber(key.name)
		if index ~= nil and index >= 1 and index <= 9 then
			local url = ops.run_url(ensure_ops(state), index, ops_context())
			if url ~= nil then
				usage.record("host", "cockpit:key:run")
				cx:open(url)
			end
			return url ~= nil
		end
		return false
	end,
	event = function(state: ReadinessState, ev: UiEvent, cx: BlockCx)
		local beads = ensure_beads_state(state)
		if ev.ev == "select" or ev.ev == "activate" then
			local row = event_row(beads, ev)
			if row ~= nil then
				beads.selected = row
				if ev.ev == "activate" then
					usage.record("host", "cockpit:click:open-omp")
					open_in_omp(state, beads.items[row], cx)
				end
			end
			return
		end
		if ev.ev == "action" and ev.act == "beads-view" and type(ev.value) == "string" and BEADS_VIEW_LABEL[ev.value :: BeadsView] ~= nil then
			usage.record("host", "cockpit:click:view")
			beads.view = ev.value :: BeadsView
			beads.selected = 1
			refresh_beads(state, cx, true)
			return
		end
		if ev.ev == "action" and ev.act == "refresh" and not busy(state) then
			usage.record("host", "cockpit:click:refresh")
			refresh(state, cx, true)
		end
	end,
})

-- Self-heal. Under heavy machine load Tern disables a hook that overruns its
-- budget until `tern plugin reload`: a window hook or Carly export (logged in
-- tern.log; a failed window `load` drops every palette action) or a host hook
-- (logged in tern-daemon.log). Each case reads
-- `plugin hook exceeded its budget; disabled until reload plugin="companyos"`.
-- A disabled host `process` hook also silences this watcher's own scan, so a
-- scan whose callback never arrives counts as a disable too: on 2026-10-14 one
-- slow callback at daemon start left the cockpit on "Checking…" for hours.
-- Reloads happen at most once per 3 minutes and 6 times per hour; past the
-- hourly cap the machine is too loaded for a reload to help. Set
-- HSM_COMPANY_OS_TERN_SELF_HEAL=0 to turn it off.
local HEAL_KEY = "self_heal"
local HEAL_POLL_MS = 60000
local HEAL_MIN_GAP_S = 180
local HEAL_MAX_PER_HOUR = 6
local HEAL_SCAN_TIMEOUT_MS = 15000
-- Past the scan's timeout, Tern has killed it and owes the callback.
local HEAL_SCAN_LATE_MS = 45000
local HEAL_SCAN = [[for f in "$@"; do tail -c 262144 "$f" 2>/dev/null; done | grep 'plugin="companyos"' | grep 'disabled until reload' | sort | tail -n 1]]

type HealState = { handled: string, reloads: { number } }

local function heal_now_stamp(): string?
	local ok, stamp = pcall(os.date, "%Y-%m-%dT%H:%M:%S")
	if ok and type(stamp) == "string" then
		return stamp
	end
	return nil
end

-- When this VM loaded, on the log's local-time scale.
local heal_loaded_stamp = heal_now_stamp()

-- Seconds on a monotonic scale from a log timestamp's first 19 characters.
-- Months count as 31 days: exact within a month, never decreasing across one.
local function log_seconds(stamp: string): number?
	local y, mo, d, h, mi, s = string.match(stamp, "^(%d%d%d%d)%-(%d%d)%-(%d%d)T(%d%d):(%d%d):(%d%d)")
	if y == nil then
		return nil
	end
	local days = (tonumber(y) :: number) * 372 + (tonumber(mo) :: number) * 31 + (tonumber(d) :: number)
	return days * 86400 + (tonumber(h) :: number) * 3600 + (tonumber(mi) :: number) * 60 + (tonumber(s) :: number)
end

local function tern_binary(): string
	local configured = tern.getenv("HSM_TERN_BIN")
	if configured ~= nil and configured ~= "" then
		return configured
	end
	local home = tern.getenv("HOME") or ""
	for _, candidate in ipairs({ "/Applications/Tern.app/Contents/MacOS/tern", home .. "/.local/bin/tern" }) do
		local found, exists = pcall(tern.fs.exists, candidate)
		if found and exists then
			return candidate
		end
	end
	return "tern"
end

-- A Beads issue opens in a new Tern tab running governed AgentChat
-- (`companyos chat --start`): Company OS admits the run, and OMP starts with a
-- first message that briefs it on the issue and asks for a plan before any
-- edit. The cockpit itself still changes nothing. `tern new tab` runs the
-- command in a login shell (Node on PATH) with every argument passed as argv,
-- so issue titles never reach a shell parser.
open_in_omp = function(state: ReadinessState, issue: BeadsIssue, cx: BlockCx)
	-- Beads reads the local queue without a CLI grant; governed OMP needs one.
	-- Use the cockpit's login probe before opening a tab whose exit overlay
	-- would hide the CLI's actionable diagnostic. Refresh after signing in.
	local setup = ensure_ops(state).setup
	if setup.phase ~= "ready" or setup.data == nil then
		cx:toast("error", "Company OS login has not been checked", "Press R to refresh the cockpit, then open the bead again.")
		return
	end
	if not setup.data.logged_in then
		cx:toast("error", "Log in to Company OS before opening a bead", 'Run “Log this computer in to Company OS” from the palette, then press R in the cockpit.')
		return
	end
	local repo = companyos_repo()
	if repo == nil then
		cx:toast("error", "Company OS checkout not found", "Set HSM_COMPANY_OS_REPO.")
		return
	end
	if not string.match(issue.id, "^[%w%._%-]+$") then
		cx:toast("error", "Unexpected Beads id", issue.id)
		return
	end
	local start = "Work on Beads issue " .. issue.id .. ": " .. issue.title .. "\n\n"
		.. "Read it first with `br show " .. issue.id .. "`, then its dependencies and the code it touches. "
		.. "Before changing anything, post the AGENTS.md preflight and a short plan, and wait for my go-ahead. "
		.. "When work starts, claim it through `node scripts/br-governed.mjs` (AGENTS.md, Beads Discipline)."
	local argv = {
		tern_binary(), "new", "tab", "--cwd", repo, "--keep-open", "--",
		"/bin/zsh", "-l", "-c", 'exec "$0" "$@"',
		"/bin/bash", repo .. "/scripts/company-os", "chat", "--start", start,
	}
	local started, failure = pcall(tern.process.run, argv, { timeout_ms = 10000 }, function(result: ProcessResult)
		if result.status ~= 0 then
			cx:toast("error", "Could not open an OMP tab for " .. issue.id, trim(result.stderr))
		end
	end)
	if not started then
		cx:toast("error", "Could not open an OMP tab for " .. issue.id, tostring(failure))
	end
end

today.define({
	repo = companyos_repo,
	companyos_argv = companyos_argv,
	beads_candidates = beads_candidates,
	tern_binary = tern_binary,
	console_base = console_base,
	publish_status = publish_status,
})

local function read_heal_state(): HealState?
	local ok, stored = pcall(tern.kv.get, HEAL_KEY)
	if ok and type(stored) == "table" and type(stored.handled) == "string" and type(stored.reloads) == "table" then
		return stored :: HealState
	end
	return nil
end

local function write_heal_state(state: HealState)
	local ok, failure = pcall(tern.kv.set, HEAL_KEY, state)
	if not ok then
		tern.log.warn("companyos: could not store self-heal state", failure)
	end
end

local function heal_decide(now_stamp: string, disabled_stamp: string)
	local now = log_seconds(now_stamp)
	if now == nil then
		return
	end
	local state = read_heal_state()
	if state == nil and disabled_stamp == now_stamp then
		state = { handled = "", reloads = {} }
	end
	if state == nil then
		-- First run: older log lines predate this watcher.
		write_heal_state({ handled = disabled_stamp, reloads = {} })
		return
	end
	-- The reload or daemon start that began this VM cleared older disables.
	if disabled_stamp == "" or disabled_stamp <= state.handled
		or (heal_loaded_stamp ~= nil and disabled_stamp < (heal_loaded_stamp :: string)) then
		return
	end
	local recent: { number } = {}
	local last = -math.huge
	for _, at in ipairs(state.reloads) do
		if type(at) == "number" and now - at < 3600 then
			table.insert(recent, at)
			last = math.max(last, at)
		end
	end
	if now - last < HEAL_MIN_GAP_S then
		return
	end
	if #recent >= HEAL_MAX_PER_HOUR then
		tern.log.warn("companyos: hooks disabled again; self-heal paused after", HEAL_MAX_PER_HOUR, "reloads this hour")
		return
	end
	table.insert(recent, now)
	-- The reload also clears hooks disabled up to this scan.
	write_heal_state({ handled = if now_stamp > disabled_stamp then now_stamp else disabled_stamp, reloads = recent })
	tern.log.warn("companyos: hook disabled at", disabled_stamp, "- reloading plugins")
	-- The reload restarts this VM too, so nothing waits on the result.
	pcall(tern.process.run, { tern_binary(), "plugin", "reload" }, { timeout_ms = 30000 }, function(_result: ProcessResult) end)
end

-- tern.now() when the pending scan started; nil once its callback ran.
local heal_scan_since: number? = nil

local function heal_tick()
	tern.timer(HEAL_POLL_MS, heal_tick)
	if heal_scan_since ~= nil and tern.now() - (heal_scan_since :: number) > HEAL_SCAN_LATE_MS then
		local now_stamp = heal_now_stamp()
		if now_stamp ~= nil then
			tern.log.warn("companyos: process callbacks stopped arriving")
			heal_decide(now_stamp, now_stamp)
		end
	end
	local home = tern.getenv("HOME")
	if home == nil or home == "" then
		return
	end
	local logs = home .. "/Library/Logs/Tern/"
	local started = pcall(
		tern.process.run,
		{ "/bin/sh", "-c", HEAL_SCAN, "sh", logs .. "tern.log", logs .. "tern-daemon.log" },
		{ timeout_ms = HEAL_SCAN_TIMEOUT_MS },
		function(result: ProcessResult)
			heal_scan_since = nil
			local now_stamp = heal_now_stamp()
			if result.status ~= 0 or now_stamp == nil then
				return
			end
			heal_decide(now_stamp, string.sub(trim(result.stdout), 1, 19))
		end
	)
	-- A still-pending scan keeps its start time so a dead hook stays visible.
	if started and heal_scan_since == nil then
		heal_scan_since = tern.now()
	end
end

-- Start the status poller off the load path; load has its own 50 ms budget.
tern.timer(0, poll_status)
if tern.getenv("HSM_COMPANY_OS_TERN_SELF_HEAL") ~= "0" then
	tern.timer(5000, heal_tick)
end
