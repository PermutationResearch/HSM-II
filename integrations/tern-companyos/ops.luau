--!strict

-- The cockpit's company sections: what waits on the user, what agents are
-- doing, and first-run setup. Everything here reads through the checkout's
-- operator CLI or local config files; no decision, run, or change starts
-- from the cockpit. host.luau owns the block and calls this module.

type Phase = "checking" | "ready" | "error"

type Section<T> = { phase: Phase, error: string?, data: T? }

type Approval = { id: string, label: string, risk: string, created: number?, expires: number? }
type Approvals = { total: number, checked: number, live: { Approval }, expired: number, oldest_expired: number? }

type WaitingTask = { number: string, title: string, owner: string?, created: number? }
type WaitingTasks = { items: { WaitingTask }, more: boolean }

type Run = { id: string, summary: string, source: string?, model: string?, at: number? }
type Agents = { running: { Run }, failed: { Run }, running_more: boolean }

type Setup = {
	logged_in: boolean,
	company: string?,
	connectors: number?,
	clients: { string },
	login_error: string?,
}

export type OpsState = {
	attempt: number,
	approvals: Section<Approvals>,
	tasks: Section<WaitingTasks>,
	agents: Section<Agents>,
	setup: Section<Setup>,
	-- Run ids in the order the Agents table numbers them (keys 1–9).
	run_keys: { string },
}

export type Context = { repo: string?, console_base: string }

local OPERATOR_CLI = "/services/company-os-mcp-server/dist/company-os-cli.js"
local CLI_TIMEOUT_MS = 20000
local SHOWN_APPROVALS = 5
local SHOWN_TASKS = 5
local SHOWN_RUNS = 5
local SHOWN_FAILURES = 3

local ops = {}

local function trim(value: string): string
	return (string.gsub(string.gsub(value, "^%s+", ""), "%s+$", ""))
end

local function first_line(value: string, limit: number): string
	local line = string.match(value, "^[^\n]*") or value
	line = trim(line)
	if #line > limit then
		line = string.sub(line, 1, limit - 1) .. "…"
	end
	return line
end

local function sentence(value: string): string
	return string.upper(string.sub(value, 1, 1)) .. string.sub(value, 2)
end

-- Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
-- days_from_civil), so UTC timestamps convert without os.time's local zone.
local function days_from_civil(y: number, m: number, d: number): number
	y = if m <= 2 then y - 1 else y
	local era = (if y >= 0 then y else y - 399) // 400
	local yoe = y - era * 400
	local mp = (m + 9) % 12
	local doy = (153 * mp + 2) // 5 + d - 1
	local doe = yoe * 365 + yoe // 4 - yoe // 100 + doy
	return era * 146097 + doe - 719468
end

-- Seconds since the epoch for "2026-10-03T09:12:27.98Z" or
-- "2026-10-06 02:36:11.66+00"; nil for anything else.
local function epoch(value: any): number?
	if type(value) ~= "string" then
		return nil
	end
	local y, mo, d, h, mi, s, rest = string.match(value, "^(%d+)%-(%d+)%-(%d+)[T ](%d+):(%d+):(%d+)%.?%d*(.*)$")
	if y == nil then
		return nil
	end
	local seconds = days_from_civil(tonumber(y) :: number, tonumber(mo) :: number, tonumber(d) :: number) * 86400
		+ (tonumber(h) :: number) * 3600 + (tonumber(mi) :: number) * 60 + (tonumber(s) :: number)
	local sign, offset_h, offset_m = string.match(rest :: string, "^([%+%-])(%d%d):?(%d?%d?)")
	if sign ~= nil then
		local offset = (tonumber(offset_h) :: number) * 3600 + (tonumber(offset_m) or 0) * 60
		seconds = if sign == "+" then seconds - offset else seconds + offset
	end
	return seconds
end

local function now(): number?
	local ok, value = pcall(os.time)
	if ok and type(value) == "number" then
		return value
	end
	return nil
end

local function span_of(seconds: number): string
	if seconds < 60 then
		return "<1m"
	elseif seconds < 3600 then
		return tostring(seconds // 60) .. "m"
	elseif seconds < 86400 then
		return tostring(seconds // 3600) .. "h"
	end
	return tostring(seconds // 86400) .. "d"
end

local function since(at: number?, clock: number?): string
	if at == nil or clock == nil then
		return "—"
	end
	return span_of(math.max(0, clock - at))
end

-- A desktop-launched Tern runs with PATH=/usr/bin:/bin:/usr/sbin:/sbin, so
-- the CLI's Node is looked up explicitly; window.luau resolves the same way.
local resolved_node: string? = nil

local function node_path(): string
	if resolved_node ~= nil then
		return resolved_node
	end
	local node = "node"
	local configured = tern.getenv("HSM_COMPANY_OS_NODE")
	if configured ~= nil and configured ~= "" then
		node = configured
	else
		for _, candidate in ipairs({ "/opt/homebrew/bin/node", "/usr/local/bin/node" }) do
			local found, exists = pcall(tern.fs.exists, candidate)
			if found and exists then
				node = candidate
				break
			end
		end
	end
	resolved_node = node
	return node
end

-- The environment for a process that runs Node: the resolved Node's directory
-- ahead of the minimal desktop PATH, so a script started with a bare `node`
-- (or that spawns one) finds the same Node. host.luau's code map uses it too.
local function node_env(): { [string]: string }
	local node_dir = string.match(node_path(), "^(.*)/[^/]+$")
	return {
		PATH = (if node_dir ~= nil then node_dir .. ":" else "") .. "/usr/bin:/bin:/usr/sbin:/sbin",
		NO_COLOR = "1",
		RUST_LOG = "error",
	}
end

ops.node_path = node_path
ops.node_env = node_env

-- The CLI's stored refresh token is single use and every command exchanges
-- it. Two commands at once both present the same token; the server rotates it
-- for the first, answers the second "revoked", and the CLI then deletes the
-- saved login. So everything in this plugin that runs the CLI goes through
-- one queue, one job at a time: the cockpit's reads and the Today read
-- (today.luau), whose script runs `company-os today`.
-- `start` begins the job and must call `finished` exactly once when it ends.
type Job = { owner: any, start: (finished: () -> ()) -> () }
local cli_queue: { Job } = {}
local cli_busy = false

local function decode_cli(text: string): any
	local ok, decoded = pcall(tern.json.decode, trim(text))
	if ok and type(decoded) == "table" then
		return decoded
	end
	return nil
end

local start_next_cli: () -> ()

-- Runs one operator CLI read and hands back its payload, or a one-line error.
local function run_cli_now(context: Context, arguments: { string }, done: (payload: any, failure: string?) -> ())
	local repo = context.repo
	if repo == nil then
		done(nil, "Company OS checkout not found. Set HSM_COMPANY_OS_REPO.")
		return
	end
	local cli = repo .. OPERATOR_CLI
	local found, exists = pcall(tern.fs.exists, cli)
	if not found or not exists then
		done(nil, "The operator CLI is not built: npm --prefix services/company-os-mcp-server run build")
		return
	end
	local argv = { node_path(), cli }
	for _, argument in ipairs(arguments) do
		table.insert(argv, argument)
	end
	local options: ProcessOptions = {
		cwd = repo,
		timeout_ms = CLI_TIMEOUT_MS,
		env = node_env(),
	}
	local started, failure = pcall(tern.process.run, argv, options, function(result: ProcessResult)
		if result.timed_out then
			done(nil, "`companyos " .. arguments[1] .. "` timed out.")
			return
		end
		-- Errors arrive as JSON on stdout or stderr depending on the command.
		local decoded = decode_cli(result.stdout) or decode_cli(result.stderr)
		if decoded ~= nil then
			if type(decoded.error) == "string" then
				done(nil, first_line(if type(decoded.message) == "string" then decoded.message else decoded.error, 160))
				return
			end
			-- `mcp status` reports failed checks as JSON and exits 1.
			if result.status == 0 or type(decoded.checks) == "table" then
				done(if type(decoded.payload) == "table" then decoded.payload else decoded, nil)
				return
			end
		end
		local diagnostics = trim(result.stderr)
		done(nil, if diagnostics ~= "" then first_line(diagnostics, 160) else "`companyos " .. arguments[1] .. "` exited " .. tostring(result.status) .. ".")
	end)
	if not started then
		done(nil, "Could not run the operator CLI: " .. tostring(failure))
	end
end

start_next_cli = function()
	if cli_busy then
		return
	end
	local job = table.remove(cli_queue, 1)
	if job == nil then
		return
	end
	cli_busy = true
	local ended = false
	local function finished()
		if ended then
			return
		end
		ended = true
		cli_busy = false
		start_next_cli()
	end
	-- A job that fails to start must not stall the queue.
	if not pcall(job.start, finished) then
		finished()
	end
end

-- Queues `start` behind every CLI job already waiting. `owner` names who
-- asked, so `drop_queued` removes only that caller's waiting jobs.
local function exclusive(owner: any, start: (finished: () -> ()) -> ())
	table.insert(cli_queue, { owner = owner, start = start })
	start_next_cli()
end

local function drop_queued(owner: any)
	for index = #cli_queue, 1, -1 do
		if cli_queue[index].owner == owner then
			table.remove(cli_queue, index)
		end
	end
end

ops.exclusive = exclusive

local function run_cli(owner: any, context: Context, arguments: { string }, done: (payload: any, failure: string?) -> ())
	exclusive(owner, function(finished)
		run_cli_now(context, arguments, function(payload, failure)
			-- A callback error must not stall the queue.
			pcall(done, payload, failure)
			finished()
		end)
	end)
end

-- Which AI clients carry a Company OS MCP entry: Claude Code (user or this
-- checkout's .mcp.json), Codex (config.toml), and OMP (agent mcp.json).
local CLIENT_SCAN = [[
h="$HOME"; r="$1"
grep -qsE '"(company-os|companyos)": *\{' "$h/.claude.json" "$r/.mcp.json" && echo "Claude Code"
grep -qsE '^\[mcp_servers\.("?company[-_]?os"?)\]' "$h/.codex/config.toml" && echo "Codex"
grep -qsE '"(company-os|companyos)": *\{' "$h/.omp/agent/mcp.json" && echo "OMP"
exit 0
]]

local function scan_clients(context: Context, done: ({ string }) -> ())
	local started = pcall(tern.process.run, { "/bin/sh", "-c", CLIENT_SCAN, "sh", context.repo or "" }, { timeout_ms = 5000 }, function(result: ProcessResult)
		local clients: { string } = {}
		for line in string.gmatch(result.stdout, "[^\n]+") do
			table.insert(clients, trim(line))
		end
		done(clients)
	end)
	if not started then
		done({})
	end
end

local function new_section<T>(): Section<T>
	return { phase = "checking", error = nil, data = nil }
end

function ops.new_state(): OpsState
	return {
		attempt = 0,
		approvals = new_section(),
		tasks = new_section(),
		agents = new_section(),
		setup = new_section(),
		run_keys = {},
	}
end

function ops.busy(state: OpsState): boolean
	return state.approvals.phase == "checking" or state.tasks.phase == "checking"
		or state.agents.phase == "checking" or state.setup.phase == "checking"
end

local function settle<T>(section: Section<T>, data: T?, failure: string?)
	if failure ~= nil then
		section.phase = "error"
		section.error = failure
		section.data = nil
	else
		section.phase = "ready"
		section.error = nil
		section.data = data
	end
end

local function read_approvals(payload: any): Approvals
	local list = if type(payload.approvals) == "table" then payload.approvals else {}
	local page = if type(payload.page) == "table" then payload.page else {}
	local clock = now()
	local live: { Approval } = {}
	local expired = 0
	local oldest_expired: number? = nil
	for _, item in ipairs(list) do
		if type(item) == "table" and type(item.id) == "string" then
			local created = epoch(item.created_at)
			local expires = epoch(item.expires_at)
			if expires ~= nil and clock ~= nil and expires <= clock then
				expired += 1
				if created ~= nil and (oldest_expired == nil or created < oldest_expired) then
					oldest_expired = created
				end
			else
				local reason = if type(item.policy_reason) == "string" and item.policy_reason ~= "" then item.policy_reason
					elseif type(item.action_type) == "string" then string.gsub(item.action_type, "_", " ")
					else "Approval request"
				table.insert(live, {
					id = item.id,
					label = sentence(reason),
					risk = if type(item.risk_level) == "string" then item.risk_level else "unknown",
					created = created,
					expires = expires,
				})
			end
		end
	end
	table.sort(live, function(a: Approval, b: Approval): boolean
		return (a.created or math.huge) < (b.created or math.huge)
	end)
	return {
		total = if type(page.total) == "number" then page.total else #list,
		checked = #list,
		live = live,
		expired = expired,
		oldest_expired = oldest_expired,
	}
end

local function read_tasks(payload: any): WaitingTasks
	local list = if type(payload.tasks) == "table" then payload.tasks else {}
	local items: { WaitingTask } = {}
	for _, task in ipairs(list) do
		if type(task) == "table" and type(task.title) == "string" then
			table.insert(items, {
				number = if task.display_number ~= nil then "#" .. tostring(task.display_number) else "",
				title = task.title,
				owner = if type(task.owner_persona) == "string" then string.gsub(task.owner_persona, "_", " ") else nil,
				created = epoch(task.created_at),
			})
		end
	end
	return { items = items, more = payload.next_offset ~= nil and payload.next_offset ~= tern.json.null }
end

local function read_runs(payload: any, time_field: string): { Run }
	local list = if type(payload.runs) == "table" then payload.runs else {}
	local runs: { Run } = {}
	for _, run in ipairs(list) do
		if type(run) == "table" and type(run.id) == "string" then
			local meta = if type(run.meta) == "table" then run.meta else {}
			table.insert(runs, {
				id = run.id,
				summary = if type(run.summary) == "string" and run.summary ~= "" then run.summary else "Agent run " .. string.sub(run.id, 1, 8),
				source = if type(run.external_system) == "string" then run.external_system else nil,
				model = if type(meta.effective_model) == "string" then meta.effective_model else nil,
				at = epoch(run[time_field]),
			})
		end
	end
	return runs
end

function ops.refresh(state: OpsState, cx: BlockCx, mounted: boolean, context: Context)
	-- Reads still queued from an earlier refresh would only be discarded.
	drop_queued(state)
	state.attempt += 1
	local attempt = state.attempt
	state.approvals = new_section()
	state.tasks = new_section()
	state.agents = new_section()
	state.setup = new_section()
	state.run_keys = {}
	if mounted then
		cx:render()
	end
	local function current(): boolean
		return attempt == state.attempt
	end

	run_cli(state, context, { "approvals", "--status", "pending", "--limit", "50" }, function(payload, failure)
		if current() then
			settle(state.approvals, if failure == nil then read_approvals(payload) else nil, failure)
			cx:render()
		end
	end)

	run_cli(state, context, { "task", "list", "--state", "waiting_admin", "--limit", tostring(SHOWN_TASKS) }, function(payload, failure)
		if current() then
			settle(state.tasks, if failure == nil then read_tasks(payload) else nil, failure)
			cx:render()
		end
	end)

	-- Running and failed runs are two reads; the section settles on the second.
	local running: { Run }? = nil
	local failed: { Run }? = nil
	local agents_failure: string? = nil
	local function settle_agents()
		if not current() or running == nil or failed == nil then
			return
		end
		if agents_failure ~= nil then
			settle(state.agents, nil, agents_failure)
		else
			local shown_running: { Run } = {}
			for index = 1, math.min(#running, SHOWN_RUNS) do
				table.insert(shown_running, running[index])
			end
			settle(state.agents, { running = shown_running, failed = failed :: { Run }, running_more = #running > SHOWN_RUNS }, nil)
			for _, run in ipairs(shown_running) do
				table.insert(state.run_keys, run.id)
			end
			for _, run in ipairs(failed :: { Run }) do
				table.insert(state.run_keys, run.id)
			end
		end
		cx:render()
	end
	run_cli(state, context, { "ps", "--status", "running", "--limit", "20" }, function(payload, failure)
		running = if failure == nil then read_runs(payload, "started_at") else {}
		agents_failure = agents_failure or failure
		settle_agents()
	end)
	run_cli(state, context, { "ps", "--status", "error", "--limit", tostring(SHOWN_FAILURES) }, function(payload, failure)
		failed = if failure == nil then read_runs(payload, "finished_at") else {}
		agents_failure = agents_failure or failure
		settle_agents()
	end)

	-- Setup: the CLI grant, company and connectors from `mcp status`, and the
	-- AI clients from their config files.
	local status_payload: any = nil
	local status_failure: string? = nil
	local status_done = false
	local clients: { string }? = nil
	local function settle_setup()
		if not current() or not status_done or clients == nil then
			return
		end
		local setup: Setup = { logged_in = false, company = nil, connectors = nil, clients = clients :: { string }, login_error = status_failure }
		if status_payload ~= nil then
			for _, check in ipairs(if type(status_payload.checks) == "table" then status_payload.checks else {}) do
				if type(check) == "table" and check.id == "cli_grant" then
					setup.logged_in = check.ok == true
				end
			end
			if type(status_payload.company_name) == "string" and status_payload.company_name ~= "" then
				setup.company = status_payload.company_name
			end
			local connectors = status_payload.connectors
			if type(connectors) == "table" and type(connectors.enabled) == "number" then
				setup.connectors = connectors.enabled
			end
		end
		settle(state.setup, setup, nil)
		cx:render()
	end
	run_cli(state, context, { "mcp", "status", "--json" }, function(payload, failure)
		status_payload = payload
		status_failure = failure
		status_done = true
		settle_setup()
	end)
	scan_clients(context, function(found)
		clients = found
		settle_setup()
	end)
end

local RISK_STYLE: { [string]: string } = { critical = "error strong", high = "error", medium = "strong", low = "muted" }

local function key_span(key: string): Span
	return tern.ui.span(key, "key")
end

local function loading(title: string, label: string): Node
	return tern.ui.card(title, { tern.ui.progress(nil, label) })
end

local function failed_card(title: string, message: string?): Node
	local card = tern.ui.card(title, {
		tern.ui.row({ tern.ui.badge("Unavailable", "error"), tern.ui.text(message or "The read failed.") }),
		tern.ui.text(tern.ui.span("If the CLI is not logged in, run “Log this computer in to Company OS” from the palette.", "muted")),
	})
	card.p = card.p or {}
	;(card.p :: any).tone = "warning"
	return card
end

function ops.waiting_card(state: OpsState): Node
	local title = "Waiting on you"
	local approvals_section, tasks_section = state.approvals, state.tasks
	if approvals_section.phase == "checking" and tasks_section.phase == "checking" then
		return loading(title, "Reading approvals and tasks waiting on an admin")
	end
	local clock = now()
	local content: { Node } = {}
	local live_count = 0
	local task_count = 0

	if approvals_section.phase == "error" then
		table.insert(content, tern.ui.text({ tern.ui.span("Approvals: ", "strong"), approvals_section.error or "unavailable" }))
	elseif approvals_section.data ~= nil then
		local approvals = approvals_section.data :: Approvals
		live_count = #approvals.live
		if live_count == 0 then
			table.insert(content, tern.ui.text({ tern.ui.span("✓ ", "strong"), "No approval needs your decision." }))
		else
			local rows: { { Cell } } = {}
			for index = 1, math.min(live_count, SHOWN_APPROVALS) do
				local item = approvals.live[index]
				table.insert(rows, {
					tern.ui.span(item.risk, RISK_STYLE[item.risk] or "muted"),
					item.label,
					since(item.created, clock),
					if item.expires == nil or clock == nil then tern.ui.span("—", "muted")
						else tern.ui.span("in " .. span_of(math.max(0, item.expires - clock)), if item.expires - clock < 3600 then "error" else "muted"),
				})
			end
			table.insert(content, tern.ui.table({
				{ id = "risk", head = "Risk" },
				{ id = "what", head = "Approval", grow = 1 },
				{ id = "waited", head = "Waiting", align = "end", priority = -1 },
				{ id = "expires", head = "Expires", align = "end", priority = -2 },
			}, rows))
		end
		if approvals.expired > 0 then
			local oldest = if approvals.oldest_expired ~= nil and clock ~= nil then ", oldest from " .. span_of(clock - approvals.oldest_expired) .. " ago" else ""
			table.insert(content, tern.ui.text(tern.ui.span(
				tostring(approvals.expired) .. " more expired without a decision" .. oldest .. ".",
				"muted"
			)))
		end
		if approvals.total > approvals.checked then
			table.insert(content, tern.ui.text(tern.ui.span(
				"Counted the first " .. tostring(approvals.checked) .. " of " .. tostring(approvals.total) .. " pending requests.",
				"muted"
			)))
		end
	end

	if tasks_section.phase == "error" then
		table.insert(content, tern.ui.text({ tern.ui.span("Tasks: ", "strong"), tasks_section.error or "unavailable" }))
	elseif tasks_section.data ~= nil then
		local tasks = tasks_section.data :: WaitingTasks
		task_count = #tasks.items
		if task_count > 0 then
			table.insert(content, tern.ui.rule("Tasks waiting on an admin"))
			local rows: { { Cell } } = {}
			for _, task in ipairs(tasks.items) do
				table.insert(rows, {
					tern.ui.span(task.number, "muted"),
					task.title,
					tern.ui.span(task.owner or "—", "muted"),
					since(task.created, clock),
				})
			end
			table.insert(content, tern.ui.table({
				{ id = "number", head = "#" },
				{ id = "title", head = "Task", grow = 1 },
				{ id = "owner", head = "Owner", priority = -2 },
				{ id = "waited", head = "Open for", align = "end", priority = -1 },
			}, rows))
			if tasks.more then
				table.insert(content, tern.ui.text(tern.ui.span("More tasks are waiting; the Console lists them all.", "muted")))
			end
		end
	end
	table.insert(content, tern.ui.text({ key_span("a"), tern.ui.span(" decide in the Console. The cockpit only reads.", "muted") }))

	local head: { Span | string } = { title }
	if live_count + task_count > 0 then
		table.insert(head, tern.ui.span("  " .. tostring(live_count + task_count), "strong"))
	end
	local card = tern.ui.card(head, content)
	if live_count > 0 then
		card.p = card.p or {}
		;(card.p :: any).tone = "warning"
	end
	return card
end

function ops.agents_card(state: OpsState): Node
	local title = "Agents at work"
	local section = state.agents
	if section.phase == "checking" then
		return loading(title, "Reading running and failed agent runs")
	elseif section.phase == "error" or section.data == nil then
		return failed_card(title, section.error)
	end
	local agents = section.data :: Agents
	local clock = now()
	local content: { Node } = {}
	-- Keys follow state.run_keys: running runs first, then failures.
	local next_key = 0
	local function key_for(_run: Run): Span
		next_key += 1
		return if next_key <= 9 then key_span(tostring(next_key)) else tern.ui.span(" ", "muted")
	end

	if #agents.running == 0 then
		table.insert(content, tern.ui.text(tern.ui.span("No agent is running right now.", "muted")))
	else
		local rows: { { Cell } } = {}
		for _, run in ipairs(agents.running) do
			table.insert(rows, {
				key_for(run),
				run.summary,
				tern.ui.span(run.model or run.source or "—", "muted"),
				since(run.at, clock),
			})
		end
		table.insert(content, tern.ui.table({
			{ id = "key", head = "" },
			{ id = "what", head = "Running", grow = 1 },
			{ id = "model", head = "Model", truncate = "middle", priority = -2 },
			{ id = "for", head = "For", align = "end", priority = -1 },
		}, rows))
		if agents.running_more then
			table.insert(content, tern.ui.text(tern.ui.span("More runs are active; “Open recent Company OS agent runs” lists them all.", "muted")))
		end
	end

	if #agents.failed > 0 then
		table.insert(content, tern.ui.rule("Recent failures"))
		local rows: { { Cell } } = {}
		for _, run in ipairs(agents.failed) do
			table.insert(rows, {
				key_for(run),
				tern.ui.span(run.summary, "error"),
				tern.ui.span(run.source or "—", "muted"),
				if run.at == nil or clock == nil then "—" else since(run.at, clock) .. " ago",
			})
		end
		table.insert(content, tern.ui.table({
			{ id = "key", head = "" },
			{ id = "what", head = "Failed", grow = 1 },
			{ id = "source", head = "From", priority = -2 },
			{ id = "when", head = "When", align = "end", priority = -1 },
		}, rows))
	end
	local keyed = math.min(#state.run_keys, 9)
	if keyed > 0 then
		table.insert(content, tern.ui.text({
			key_span("1"),
			tern.ui.span(if keyed > 1 then "–" else "", "muted"),
			if keyed > 1 then key_span(tostring(keyed)) else tern.ui.span("", "muted"),
			tern.ui.span(" open a run’s story: what it did and why.", "muted"),
		}))
	end

	local head: { Span | string } = { title }
	if #agents.running > 0 then
		table.insert(head, tern.ui.span("  " .. tostring(#agents.running) .. (if agents.running_more then "+" else "") .. " running", "muted"))
	end
	return tern.ui.card(head, content)
end

type Step = { done: boolean, label: { Span | string }, next_step: { Span | string } }

local function setup_steps(setup: Setup): { Step }
	local client_list = table.concat(setup.clients, ", ")
	return {
		{
			done = setup.logged_in,
			label = { "This computer is logged in" },
			next_step = { "Run “Log this computer in to Company OS” from the palette." },
		},
		{
			done = setup.company ~= nil,
			label = if setup.company ~= nil then { "Company: ", tern.ui.span(setup.company :: string, "strong") } else { "A company is selected" },
			next_step = { "Run ", tern.ui.span("companyos company use <slug>", "strong"), " in a tab." },
		},
		{
			done = (setup.connectors or 0) > 0,
			label = { if (setup.connectors or 0) > 0 then tostring(setup.connectors) .. " service(s) connected" else "A service is connected (email, CRM, …)" },
			next_step = { "Press ", key_span("c"), " to connect one in the Console." },
		},
		{
			done = #setup.clients > 0,
			label = { if #setup.clients > 0 then "AI clients connected: " .. client_list else "An AI client is connected" },
			next_step = { "Run “Connect Claude Code to Company OS” (or Codex, OMP) from the palette." },
		},
	}
end

-- A checklist until every step is done, then one line.
function ops.setup_card(state: OpsState): Node
	local title = "Setup"
	local section = state.setup
	if section.phase == "checking" then
		return loading(title, "Checking login, company, services, and AI clients")
	elseif section.data == nil then
		return failed_card(title, section.error)
	end
	local setup = section.data :: Setup
	local steps = setup_steps(setup)
	local remaining = 0
	for _, step in ipairs(steps) do
		if not step.done then
			remaining += 1
		end
	end
	if remaining == 0 then
		return tern.ui.text({
			tern.ui.span("✓ Setup complete", "strong"),
			tern.ui.span(
				" · " .. (setup.company or "") .. " · " .. tostring(setup.connectors) .. " service(s) · " .. table.concat(setup.clients, ", "),
				"muted"
			),
		})
	end
	local content: { Node } = {}
	for _, step in ipairs(steps) do
		local label: { Span | string } = { tern.ui.span(if step.done then "✓  " else "○  ", if step.done then "strong" else "error") }
		for _, part in ipairs(step.label) do
			table.insert(label, part)
		end
		table.insert(content, tern.ui.text(label))
		if not step.done then
			local next_line: { Span | string } = { tern.ui.span("    ", "muted") }
			for _, part in ipairs(step.next_step) do
				table.insert(next_line, part)
			end
			table.insert(content, tern.ui.text(next_line))
		end
	end
	if setup.login_error ~= nil then
		table.insert(content, tern.ui.text(tern.ui.span(setup.login_error :: string, "muted")))
	end
	local head: { Span | string } = { title, tern.ui.span("  " .. tostring(#steps - remaining) .. " of " .. tostring(#steps) .. " done", "muted") }
	return tern.ui.card(head, content)
end

function ops.setup_blocks_everything(state: OpsState): boolean
	local setup = state.setup.data
	return setup ~= nil and not (setup :: Setup).logged_in
end

-- The Console page for the run behind key `index`, if any.
function ops.run_url(state: OpsState, index: number, context: Context): string?
	local id = state.run_keys[index]
	if id == nil then
		return nil
	end
	return context.console_base .. "/workspace/runs/" .. id
end

function ops.approvals_url(context: Context): string
	return context.console_base .. "/workspace/approvals"
end

function ops.connectors_url(context: Context): string
	return context.console_base .. "/workspace/credentials"
end

return ops
