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
}

type ReadinessState = {
	phase: "checking" | "ready" | "error",
	message: string,
	url: string?,
	attempt: number,
	beads: BeadsState?,
	heat: HeatState?,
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

-- HSM_COMPANY_OS_BR, else the installer's ~/.local/bin/br when it exists,
-- else `br` from PATH. window.luau resolves the same order for its tabs.
local function beads_command(): { string }
	local configured = tern.getenv("HSM_COMPANY_OS_BR")
	if configured ~= nil and configured ~= "" then
		return { configured }
	end
	local home = tern.getenv("HOME")
	if home ~= nil and home ~= "" then
		local installed = home .. "/.local/bin/br"
		local found, exists = pcall(tern.fs.exists, installed)
		if found and exists then
			return { installed }
		end
	end
	return { "br" }
end

-- The status line's data. The host polls `company-os status` and publishes
-- the phase in the plugin's kv store; the window half only reads it. The
-- window runs on Tern's UI thread, where spawning the check from a timer
-- pushed that hook past its 50 ms budget under memory pressure and Tern
-- disabled it until reload, freezing the segment.
local STATUS_KEY = "status"
local STATUS_POLL_MS = 60000
local STATUS_TIMEOUT_MS = 15000
local status_seq: number? = nil

local function status_url(result: ProcessResult): string?
	if result.status ~= 0 then
		return nil
	end
	return string.match(trim(result.stdout), "^company%-os:%s*(https?://%S+)")
end

-- `seq` changes on every publish so the window can tell a fresh "ready"
-- from a poller that stopped; the two VMs share no clock.
local function publish_status(phase: "ready" | "error")
	if status_seq == nil then
		local ok, previous = pcall(tern.kv.get, STATUS_KEY)
		status_seq = if ok and type(previous) == "table" and type(previous.seq) == "number" then previous.seq else 0
	end
	local seq = (status_seq :: number) + 1
	status_seq = seq
	local ok, failure = pcall(tern.kv.set, STATUS_KEY, { phase = phase, seq = seq })
	if not ok then
		tern.log.warn("companyos: could not publish status", failure)
	end
end

local function poll_status()
	local argv = companyos_argv({ "status" })
	if argv == nil then
		publish_status("error")
		tern.timer(STATUS_POLL_MS, poll_status)
		return
	end
	local ok = pcall(function()
		tern.process.run(argv, { timeout_ms = STATUS_TIMEOUT_MS }, function(result: ProcessResult)
			publish_status(if status_url(result) ~= nil then "ready" else "error")
			tern.timer(STATUS_POLL_MS, poll_status)
		end)
	end)
	if not ok then
		publish_status("error")
		tern.timer(STATUS_POLL_MS, poll_status)
	end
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

	local br = beads_command()
	local stats_argv = { br[1], "stats", "--no-activity", "--json" }
	local options: ProcessOptions = { timeout_ms = 10000, cwd = cwd, env = { RUST_LOG = "error" } }
	local ok, failure = pcall(function()
		tern.process.run(stats_argv, options, function(stats_result: ProcessResult)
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

			local ready_argv = { br[1], "ready", "--limit", "5", "--json" }
			local ready_ok, ready_failure = pcall(function()
				tern.process.run(ready_argv, options, function(ready_result: ProcessResult)
					if attempt ~= beads.attempt then
						return
					end
					if ready_result.status ~= 0 then
						fail_beads(state, cx, attempt, error_message(ready_result, "Ready Beads list"), true)
						return
					end
					local list_ok, issues = pcall(tern.json.decode, trim(ready_result.stdout))
					if not list_ok or type(issues) ~= "table" then
						fail_beads(state, cx, attempt, "Beads returned an unreadable ready list.", true)
						return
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
					beads.items = items
					beads.phase = "ready"
					beads.message = "Read-only Beads snapshot loaded."
					cx:render()
				end)
			end)
			if not ready_ok then
				fail_beads(state, cx, attempt, "Could not list ready Beads: " .. tostring(ready_failure), true)
			end
		end)
	end)
	if not ok then
		fail_beads(state, cx, attempt, "Could not run Beads: " .. tostring(failure), mounted)
	end
end

local HEAT_TOP = 8
local HEAT_AREAS = 6

local function new_heat_state(): HeatState
	return {
		phase = "checking",
		message = "Measuring source files and recent commits…",
		days = 60,
		totals = nil,
		hottest = {},
		areas = {},
		attempt = 0,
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

-- Reads `company-os map --summary`: totals, the hottest files, and per-area
-- rollups for the checkout. Measuring a cold checkout can take a while.
local function refresh_heat(state: ReadinessState, cx: BlockCx, mounted: boolean)
	local heat = ensure_heat_state(state)
	heat.attempt += 1
	local attempt = heat.attempt
	heat.phase = "checking"
	heat.message = "Measuring source files and recent commits…"
	heat.totals = nil
	heat.hottest = {}
	heat.areas = {}
	if mounted then
		cx:render()
	end

	local argv = companyos_argv({ "map", "--summary", "--top", tostring(HEAT_TOP) })
	if argv == nil then
		fail_heat(state, cx, attempt, "Company OS CLI is unavailable. Set HSM_COMPANY_OS_CLI to its path.", mounted)
		return
	end
	local options: ProcessOptions = { timeout_ms = 60000, cwd = companyos_repo() }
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
		refresh_heat(state, cx, mounted)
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
			if url ~= nil then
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
	refresh_heat(state, cx, mounted)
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
			tern.ui.text(tern.ui.span("Put br on PATH or set HSM_COMPANY_OS_BR; set HSM_COMPANY_OS_REPO if this checkout differs.", "muted")),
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
-- known, else the local Console port window.luau also uses.
local function code_map_url(state: ReadinessState): string
	local origin = if state.url ~= nil then string.match(state.url, "^(https?://[^/]+)") else nil
	if origin == nil then
		local port = tern.getenv("HSM_COMPANY_CONSOLE_PORT") or "3050"
		local numeric_port = tonumber(port)
		if not string.match(port, "^%d+$") or numeric_port == nil or numeric_port < 1 or numeric_port > 65535 then
			port = "3050"
		end
		origin = "http://127.0.0.1:" .. port
	end
	return origin .. "/workspace/map"
end

local function heat_card(state: ReadinessState, heat: HeatState): Node
	if heat.phase == "checking" then
		return tern.ui.card("Code heat", {
			tern.ui.row({
				tern.ui.badge("MEASURING", "accent"),
				tern.ui.text("Counting lines and recent edits for every source file…"),
			}),
			tern.ui.progress(nil, "Measuring the checkout"),
		})
	elseif heat.phase == "error" or heat.totals == nil then
		return tern.ui.card("Code heat", {
			tern.ui.row({
				tern.ui.badge("UNAVAILABLE", "bad"),
				tern.ui.text("The code map could not be loaded."),
			}),
			tern.ui.text(heat.message),
		})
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

tern.block.define("readiness", {
	init = function(cx: BlockCx, _args: { string }, _saved: any): ReadinessState
		local state: ReadinessState = {
			phase = "checking",
			message = "Checking Company OS readiness…",
			url = nil,
			attempt = 0,
			beads = new_beads_state(),
			heat = new_heat_state(),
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
			heat_card(state, ensure_heat_state(state)),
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
			if refresh_phase(state) == "checking" then
				return true
			end
			refresh(state, cx, true)
			return true
		end
		return false
	end,
	event = function(state: ReadinessState, ev: UiEvent, cx: BlockCx)
		if ev.ev == "action" and ev.act == "refresh" then
			if refresh_phase(state) == "checking" then
				return
			end
			refresh(state, cx, true)
		end
	end,
})

-- Start the status poller off the load path; load has its own 50 ms budget.
tern.timer(0, poll_status)
