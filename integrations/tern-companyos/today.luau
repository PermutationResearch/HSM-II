--!strict

-- The Today block and the read behind the status line's count. What needs the
-- user is decided and tested in scripts/company-os-today.mjs; this module runs
-- that script, keeps its last report, and draws it: what is waiting on the
-- user, the urgent backlog, what agents are running and what to pick up next.
-- host.luau polls `read` once a minute and publishes the count, so the block
-- is where a click on the count lands, not a page to keep open. Every load
-- here reads. Enter opens a tab on the row's command: a read for every row
-- but the two blockers, whose rows name `company-os up` and `company-os
-- login`. host.luau supplies the checkout, CLI and Tern lookups and calls
-- `define`.

local ops = require("./ops")
local usage = require("./usage")

export type Deps = {
	repo: () -> string?,
	companyos_argv: (arguments: { string }) -> { string }?,
	beads_candidates: () -> { string },
	tern_binary: () -> string,
	console_base: () -> string,
	-- Publishes the status line's data: the phase and how many rows need the user.
	publish_status: (phase: "ready" | "error", needs: number?) -> (),
}

type SectionName = "needs" | "backlog" | "running" | "next"

type Row = {
	section: SectionName,
	kind: string,
	text: string,
	age: string,
	-- The command as the row shows it, and its argv for a new tab; nil when
	-- the script named no command the block may open.
	hint: string,
	argv: { string }?,
}

export type Report = {
	health_ok: boolean,
	-- "ready", or why the company rows were not read: "down", "logged_out", "error".
	company: string,
	needs: { Row },
	backlog: { Row },
	running: { Row },
	next_up: { Row },
	-- Blocked Beads; nil when Beads could not be read (`beads_error` says why).
	blocked: number?,
	beads_error: string?,
}

type TodayState = {
	-- The rows drawn (the backlog is cut when collapsed). `selected` is
	-- 1-based into `shown`.
	shown: { Row },
	hidden: number,
	selected: number,
	expanded: boolean,
	-- Each list's node id, learned from its first select event; Tern's
	-- `selected` prop needs the item's full id.
	list_ids: { [string]: string },
}

local SCRIPT = "/scripts/company-os-today.mjs"
-- The script's own reads time out inside this (status 15 s, then today 30 s).
local READ_TIMEOUT_MS = 60000
-- A read still running past this lost its callback and no longer blocks the next.
local STALE_S = 75
local BACKLOG_COLLAPSED = 5
local TEXT_LIMIT = 160

local today = {}

local deps: Deps

-- One read at a time feeds every open Today block and the status line.
local latest: Report? = nil
local failure: string? = nil
local checked_at: string? = nil
local read_started_at: number? = nil
local read_attempt = 0
local waiting: { (report: Report?) -> () } = {}
local open_blocks: { [TodayState]: BlockCx } = {}

local function trim(value: string): string
	return (string.gsub(string.gsub(value, "^%s+", ""), "%s+$", ""))
end

local function one_line(value: string): string
	local line = trim(string.match(value, "^[^\n]*") or value)
	if #line > TEXT_LIMIT then
		-- Cut on a UTF-8 boundary.
		local cut = TEXT_LIMIT
		while cut > 0 do
			local byte = string.byte(line, cut + 1)
			if byte == nil or byte < 0x80 or byte >= 0xC0 then
				break
			end
			cut -= 1
		end
		line = string.sub(line, 1, cut) .. "…"
	end
	return line
end

local function clock(): string?
	local ok, stamp = pcall(os.date, "%H:%M:%S")
	if ok and type(stamp) == "string" then
		return stamp
	end
	return nil
end

-- The command with a long id cut to its first eight characters, for display.
local function shorten(command: string, id: any): string
	if type(id) ~= "string" or #id <= 13 then
		return command
	end
	local from, to = string.find(command, id, 1, true)
	if from == nil or to == nil then
		return command
	end
	return string.sub(command, 1, from - 1) .. string.sub(id, 1, 8) .. "…" .. string.sub(command, to + 1)
end

-- A row's `open` ({tool, args}) as an argv. The script fills `open` only for
-- the reads it allows (and the two blocker commands); this half only maps the
-- two tool names to this machine's binaries and opens nothing else.
local function open_argv(open: any): { string }?
	if type(open) ~= "table" or type(open.args) ~= "table" then
		return nil
	end
	local args: { string } = {}
	for _, arg in ipairs(open.args) do
		if type(arg) ~= "string" then
			return nil
		end
		table.insert(args, arg)
	end
	if open.tool == "company-os" then
		return deps.companyos_argv(args)
	elseif open.tool == "br" then
		table.insert(args, 1, deps.beads_candidates()[1])
		return args
	end
	return nil
end

local function read_rows(list: any, section: SectionName): { Row }?
	if type(list) ~= "table" then
		return nil
	end
	local rows: { Row } = {}
	for _, item in ipairs(list) do
		if type(item) ~= "table" or type(item.kind) ~= "string" or type(item.text) ~= "string" then
			return nil
		end
		local command = if type(item.next) == "string" then item.next else ""
		table.insert(rows, {
			section = section,
			kind = item.kind,
			text = one_line(item.text),
			age = if type(item.age) == "string" then item.age else "",
			hint = shorten(command, item.id),
			argv = open_argv(item.open),
		})
	end
	return rows
end

local function read_report(stdout: string): Report?
	local ok, decoded = pcall(tern.json.decode, trim(stdout))
	if not ok or type(decoded) ~= "table" or decoded.schema ~= "company_os.tern_today.v1" then
		return nil
	end
	local needs = read_rows(decoded.needs, "needs")
	local backlog = read_rows(decoded.backlog, "backlog")
	local running = read_rows(decoded.running, "running")
	local next_up = read_rows(decoded.next_up, "next")
	if needs == nil or backlog == nil or running == nil or next_up == nil
		or type(decoded.health) ~= "table" or type(decoded.company) ~= "string" then
		return nil
	end
	return {
		health_ok = decoded.health.ok == true,
		company = decoded.company,
		needs = needs,
		backlog = backlog,
		running = running,
		next_up = next_up,
		blocked = if type(decoded.blocked) == "number" then decoded.blocked else nil,
		beads_error = if type(decoded.beads_error) == "string" then one_line(decoded.beads_error) else nil,
	}
end

local function reading(): boolean
	return read_started_at ~= nil and os.time() - (read_started_at :: number) <= STALE_S
end

local function rebuild(state: TodayState)
	local shown: { Row } = {}
	local hidden = 0
	if latest ~= nil then
		-- In the order the cards are drawn, so the arrow keys walk down the page.
		for _, row in ipairs(latest.needs) do
			table.insert(shown, row)
		end
		for _, row in ipairs(latest.running) do
			table.insert(shown, row)
		end
		for index, row in ipairs(latest.backlog) do
			if state.expanded or index <= BACKLOG_COLLAPSED then
				table.insert(shown, row)
			else
				hidden += 1
			end
		end
		for _, row in ipairs(latest.next_up) do
			table.insert(shown, row)
		end
	end
	state.shown = shown
	state.hidden = hidden
	state.selected = math.clamp(state.selected, 1, math.max(1, #shown))
end

local function render_blocks()
	for state, cx in pairs(open_blocks) do
		rebuild(state)
		-- A pane that closed without `unmount` must not stop the others.
		pcall(function()
			cx:render()
		end)
	end
end

-- Reads today's report once, however many callers ask while it runs. `done`
-- gets the report, or nil when the script could not produce one (`failure`
-- then says why and the last good report stays on screen). The script runs
-- `company-os today`, so it takes its turn in the CLI queue (ops.luau).
function today.read(done: ((report: Report?) -> ())?)
	if done ~= nil then
		table.insert(waiting, done)
	end
	if reading() then
		return
	end
	read_attempt += 1
	local attempt = read_attempt
	read_started_at = os.time()

	local function finish(report: Report?, why: string?)
		if attempt ~= read_attempt then
			return
		end
		read_started_at = nil
		failure = why
		if report ~= nil then
			latest = report
			checked_at = clock()
			deps.publish_status(if report.health_ok then "ready" else "error", #report.needs)
		end
		local callbacks = waiting
		waiting = {}
		render_blocks()
		for _, callback in ipairs(callbacks) do
			pcall(callback, report)
		end
	end

	ops.exclusive(today, function(finished: () -> ())
		local function ended(report: Report?, why: string?)
			finished()
			finish(report, why)
		end
		local repo = deps.repo()
		if repo == nil then
			ended(nil, "Company OS checkout not found. Set HSM_COMPANY_OS_REPO.")
			return
		end
		local argv = { ops.node_path(), repo .. SCRIPT, "--json" }
		local options: ProcessOptions = { cwd = repo, timeout_ms = READ_TIMEOUT_MS, env = ops.node_env() }
		local started, problem = pcall(tern.process.run, argv, options, function(result: ProcessResult)
			if result.timed_out then
				ended(nil, "Reading today's list timed out after 60 seconds.")
				return
			end
			local report = if result.status == 0 then read_report(result.stdout) else nil
			if report ~= nil then
				ended(report, nil)
				return
			end
			-- Node prints the source location first; the line that says why comes later.
			local diagnostics = one_line(string.match(result.stderr, "\n(%a*Error: [^\n]*)") or result.stderr)
			ended(nil, if diagnostics ~= "" then diagnostics else "scripts/company-os-today.mjs gave no readable report (exit " .. tostring(result.status) .. ").")
		end)
		if not started then
			ended(nil, "Could not run Node for today's list: " .. tostring(problem))
		end
	end)
	render_blocks()
end

-- A new tab on the row's command. `tern new tab` runs it in a login shell
-- (Node on PATH for the launcher) with every argument passed as argv, so
-- nothing a row carries reaches a shell parser.
local function open_row(row: Row, cx: BlockCx)
	if row.argv == nil then
		cx:toast("error", "This row has no command the block can open", row.hint)
		return
	end
	local tern_bin = deps.tern_binary()
	local argv: { string } = { tern_bin, "new", "tab", "--json" }
	local repo = deps.repo()
	if repo ~= nil then
		table.insert(argv, "--cwd")
		table.insert(argv, repo)
	end
	for _, part in ipairs({ "--keep-open", "--", "/bin/zsh", "-l", "-c", 'exec "$0" "$@"' }) do
		table.insert(argv, part)
	end
	for _, part in ipairs(row.argv :: { string }) do
		table.insert(argv, part)
	end
	local started, problem = pcall(tern.process.run, argv, { timeout_ms = 10000 }, function(result: ProcessResult)
		if result.status ~= 0 then
			cx:toast("error", "Could not open a tab for " .. row.hint, trim(result.stderr))
			return
		end
		-- `tern new tab` leaves the window on this tab; show the new one.
		local ok, opened = pcall(tern.json.decode, trim(result.stdout))
		if ok and type(opened) == "table" and type(opened.block) == "number" then
			pcall(tern.process.run, { tern_bin, "focus", string.format("%.0f", opened.block) }, { timeout_ms = 10000 }, function(_focused: ProcessResult) end)
		end
	end)
	if not started then
		cx:toast("error", "Could not open a tab for " .. row.hint, tostring(problem))
	end
end

local KIND_STYLE: { [string]: string } = {
	down = "error strong",
	login = "error strong",
	error = "error",
	approve = "strong",
	failed = "error",
	P0 = "error strong",
}

-- One section's rows as a selectable list. Item keys hold the row's index in
-- `shown`, so an event's item id ends in `.t<index>`.
local function section_list(state: TodayState, section: SectionName): Node?
	local items: { Node } = {}
	local selected_here = false
	for index, row in ipairs(state.shown) do
		if row.section == section then
			local chosen = index == state.selected
			selected_here = selected_here or chosen
			local label: { Span | string } = { tern.ui.span(if chosen then "▸ " else "  ", "strong") }
			if section ~= "running" then
				table.insert(label, tern.ui.span(row.kind .. "  ", KIND_STYLE[row.kind] or "muted"))
			end
			table.insert(label, row.text)
			table.insert(items, tern.ui.node("item", {
				key = "t" .. tostring(index),
				label = label,
				detail = { tern.ui.span("→ " .. row.hint, "muted") },
				value = { tern.ui.span(row.age, "muted") },
			}))
		end
	end
	if #items == 0 then
		return nil
	end
	local props: { [string]: any } = { key = section }
	local list_id = state.list_ids[section]
	if selected_here and list_id ~= nil then
		props.selected = list_id .. ".t" .. tostring(state.selected)
	end
	return tern.ui.node("list", props, items)
end

local function muted(text: string): Node
	return tern.ui.text(tern.ui.span(text, "muted"))
end

local function count_head(title: string, count: number, style: string): { Span | string }
	local head: { Span | string } = { title }
	if count > 0 then
		table.insert(head, tern.ui.span("  " .. tostring(count), style))
	end
	return head
end

local function needs_card(state: TodayState): Node
	local content: { Node } = {}
	if reading() and latest == nil then
		table.insert(content, tern.ui.progress(nil, "Reading Company OS and Beads"))
	end
	if failure ~= nil then
		table.insert(content, tern.ui.text({
			tern.ui.span(if latest ~= nil then "Not refreshed: " else "Could not read today's list: ", "error strong"),
			failure :: string,
		}))
		table.insert(content, muted("Try it in a terminal: node scripts/company-os-today.mjs"))
	end
	local count = 0
	if latest ~= nil then
		count = #latest.needs
		table.insert(content, section_list(state, "needs") or tern.ui.text({ tern.ui.span("✓ ", "strong"), "Nothing is waiting on you." }))
	end
	local card = tern.ui.card(count_head("Needs you", count, "strong"), content)
	if count > 0 then
		local props: { [string]: any } = card.p or {}
		props.tone = "warning"
		card.p = props
	end
	return card
end

local function backlog_card(state: TodayState, report: Report): Node?
	if #report.backlog == 0 and report.beads_error == nil then
		return nil
	end
	local content: { Node } = {}
	local list = section_list(state, "backlog")
	if list ~= nil then
		table.insert(content, list)
	end
	if state.hidden > 0 then
		table.insert(content, tern.ui.text({
			tern.ui.span(tostring(state.hidden) .. " more · ", "muted"),
			tern.ui.span("e", "key"),
			tern.ui.span(" show all", "muted"),
		}))
	end
	if report.beads_error ~= nil then
		table.insert(content, tern.ui.text({ tern.ui.span("Beads: ", "strong"), report.beads_error :: string }))
	end
	local head = count_head("Urgent backlog", #report.backlog, "muted")
	table.insert(head, tern.ui.span("  P0 Beads and P1 bugs", "muted"))
	return tern.ui.card(head, content)
end

local function running_card(state: TodayState, report: Report): Node?
	-- Without the company's rows, "no agent is running" would be a guess.
	if report.company ~= "ready" then
		return nil
	end
	return tern.ui.card(count_head("Agents running", #report.running, "muted"), {
		section_list(state, "running") or muted("No agent is running right now."),
	})
end

local function next_card(state: TodayState, report: Report): Node?
	if report.blocked == nil then
		return nil
	end
	local head: { Span | string } = { "Next up", tern.ui.span("  " .. tostring(report.blocked) .. " blocked", "muted") }
	return tern.ui.card(head, { section_list(state, "next") or muted("Nothing unblocked is ready to pick up.") })
end

local function dock(state: TodayState): Node
	local hints: { Span | string } = {}
	local function add(key: string, label: string)
		table.insert(hints, tern.ui.span(if #hints > 0 then "   " else "", "muted"))
		table.insert(hints, tern.ui.span(key, "key"))
		table.insert(hints, tern.ui.span(" " .. label, "muted"))
	end
	add("r", "refresh")
	add("↑↓", "select")
	add("enter", "open the row's command in a tab")
	if state.hidden > 0 or state.expanded then
		add("e", if state.expanded then "collapse" else "show all")
	end
	add("a", "approvals")
	add("w", "workspace")
	if checked_at ~= nil then
		table.insert(hints, tern.ui.span("   checked " .. (checked_at :: string), "muted"))
	end
	-- `el` through the node builder, as the cockpit's refresh control does.
	local refresh_button = tern.ui.node("el", {
		tag = "button",
		text = if reading() then "Checking…" else "↻ Refresh",
		actions = { click = "refresh" },
		attrs = { ["aria-label"] = "Read Company OS and Beads again" },
	})
	return tern.ui.col({ tern.ui.row({ refresh_button, tern.ui.text(hints) }) })
end

local function move_selection(state: TodayState, delta: number): boolean
	if #state.shown == 0 then
		return false
	end
	state.selected = math.clamp(state.selected + delta, 1, #state.shown)
	return true
end

-- An item event's row: item ids end in `.t<index>` (see section_list).
local function event_row(state: TodayState, ev: UiEvent): number?
	if type(ev.item) ~= "string" then
		return nil
	end
	local index = tonumber(string.match(ev.item, "%.t(%d+)$"))
	if index == nil or state.shown[index] == nil then
		return nil
	end
	if type(ev.id) == "string" then
		state.list_ids[state.shown[index].section] = ev.id
	end
	return index
end

function today.define(provided: Deps)
	deps = provided
	tern.block.define("today", {
		init = function(cx: BlockCx, _args: { string }, _saved: any): TodayState
			local state: TodayState = { shown = {}, hidden = 0, selected = 1, expanded = false, list_ids = {} }
			-- No usage record here: Tern re-runs init for an open block on every
			-- plugin reload. Opening it is counted as `palette:today`.
			-- The read starts before this block is listed, so a read that fails
			-- at once does not render a block that is not mounted yet.
			today.read(nil)
			open_blocks[state] = cx
			rebuild(state)
			return state
		end,
		unmount = function(state: TodayState, _cx: BlockCx)
			open_blocks[state] = nil
		end,
		view = function(state: TodayState, _cx: BlockCx): BlockView
			local main: { Node } = { needs_card(state) }
			local function add(card: Node?)
				if card ~= nil then
					table.insert(main, card)
				end
			end
			if latest ~= nil then
				add(running_card(state, latest))
				add(backlog_card(state, latest))
				add(next_card(state, latest))
			end
			return { main = tern.ui.col(main), dock = dock(state) }
		end,
		title = function(_state: TodayState): string
			local count = if latest ~= nil then #latest.needs else 0
			if count > 0 then
				return "Today · " .. tostring(count) .. (if count == 1 then " needs you" else " need you")
			end
			return "Today"
		end,
		key = function(state: TodayState, key: Key, cx: BlockCx): boolean
			if key.ctrl or key.alt or key.meta then
				return false
			end
			if key.name == "up" or key.name == "k" then
				return move_selection(state, -1)
			elseif key.name == "down" or key.name == "j" then
				return move_selection(state, 1)
			elseif key.name == "enter" then
				local row = state.shown[state.selected]
				if row ~= nil then
					usage.record("host", "today:key:open")
					open_row(row, cx)
				end
				return row ~= nil
			elseif key.name == "e" then
				usage.record("host", "today:key:expand")
				state.expanded = not state.expanded
				rebuild(state)
				return true
			elseif key.name == "f5" or key.name == "r" then
				usage.record("host", "today:key:refresh")
				today.read(nil)
				return true
			elseif key.name == "a" then
				usage.record("host", "today:key:approvals")
				cx:open(ops.approvals_url({ repo = deps.repo(), console_base = deps.console_base() }))
				return true
			elseif key.name == "w" then
				usage.record("host", "today:key:workspace")
				cx:open(deps.console_base() .. "/workspace/start")
				return true
			end
			return false
		end,
		event = function(state: TodayState, ev: UiEvent, cx: BlockCx)
			if ev.ev == "select" or ev.ev == "activate" then
				local index = event_row(state, ev)
				if index ~= nil then
					state.selected = index
					if ev.ev == "activate" then
						usage.record("host", "today:click:open")
						open_row(state.shown[index], cx)
					end
				end
				return
			end
			if ev.ev == "action" and ev.act == "refresh" then
				usage.record("host", "today:click:refresh")
				today.read(nil)
			end
		end,
	})
end

return today
