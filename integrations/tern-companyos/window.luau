--!strict

type Launch = {
	command: string,
	cwd: string?,
}

type StatusPhase = "checking" | "ready" | "error" | "stale"

-- host.luau polls `company-os status` every 60 s and publishes
-- `{phase, seq}` under this kv key. This half never spawns the check: it runs
-- on Tern's UI thread, where a spawn from a timer exceeded the 50 ms hook
-- budget under memory pressure and Tern disabled the hook until reload.
local STATUS_KEY = "status"
-- How often this half re-reads the published status (a small file read).
local STATUS_SYNC_MS = 5000
-- Focus and command events also re-read it, at most this often, so the
-- segment keeps updating if Tern disables any one of these hooks.
local STATUS_EVENT_SYNC_MS = 2000
-- Three missed host polls: the poller stopped, so stop claiming its result.
local STATUS_STALE_MS = 180000

-- The status formatter must stay pure and fast (Tern disables a chrome
-- formatter that exceeds its 4 ms budget), so it only reads `shown`.
local status_cache: {
	shown: StatusPhase,
	phase: StatusPhase,
	seq: number,
	changed_at: number,
	synced_at: number,
} = {
	shown = "checking",
	phase = "checking",
	seq = -1,
	changed_at = tern.now(),
	synced_at = -math.huge,
}
local status_syncing = false

local function shell_quote(value: string): string
	return "'" .. string.gsub(value, "'", "'\\''") .. "'"
end

local function focused_cwd(cx: WindowCx): string?
	-- Look the focused pane up directly: enumerating every pane in a window
	-- with many tabs pushed palette commands past Tern's 50 ms budget.
	local focused = cx.session:focused()
	if focused == nil then
		return nil
	end
	local pane = cx.session:pane(focused)
	if pane == nil or pane.cwd == "" then
		return nil
	end
	return pane.cwd
end

local function open_command(cx: WindowCx, command: string, label: string, cwd: string?)
	local launch: Launch = {
		command = command,
		cwd = if cwd == nil then focused_cwd(cx) else cwd,
	}
	if cx.layout:new_tab(launch) == nil then
		cx:toast("error", label .. " could not open")
	end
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

-- One Company OS command for every probe and action. host.luau resolves the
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

-- A tab command that runs Company OS, then leaves a login shell so the output
-- stays readable after the command exits.
local function companyos_command(arguments: { string }): string
	local argv = companyos_argv(arguments)
	if argv == nil then
		return 'printf "Company OS CLI is unavailable. Set HSM_COMPANY_OS_CLI or HSM_COMPANY_OS_REPO.\\n" >&2; exec "${SHELL:-/bin/zsh}" -l'
	end
	local quoted: { string } = {}
	for _, part in ipairs(argv) do
		table.insert(quoted, shell_quote(part))
	end
	return table.concat(quoted, " ") .. '; exec "${SHELL:-/bin/zsh}" -l'
end

-- HSM_COMPANY_OS_BR, else the installer's ~/.local/bin/br when it exists,
-- else `br` from the tab's PATH; host.luau resolves the same order.
local function beads_command(arguments: string): string
	local resolve = 'company_os_br="${HSM_COMPANY_OS_BR:-}"; if [ -z "$company_os_br" ]; then if [ -x "$HOME/.local/bin/br" ]; then company_os_br="$HOME/.local/bin/br"; else company_os_br="$(command -v br)"; fi; fi'
	local run = 'if [ -n "$company_os_br" ] && [ -x "$company_os_br" ]; then RUST_LOG=error "$company_os_br" ' .. arguments .. '; else printf "Beads CLI not found. Put br on PATH or set HSM_COMPANY_OS_BR.\\n" >&2; fi'
	return resolve .. "; " .. run .. '; exec "${SHELL:-/bin/zsh}" -l'
end

local function console_url(path: string): string
	local port = tern.getenv("HSM_COMPANY_CONSOLE_PORT") or "3050"
	local numeric_port = tonumber(port)
	if not string.match(port, "^%d+$") or numeric_port == nil or numeric_port < 1 or numeric_port > 65535 then
		port = "3050"
	end
	return "http://127.0.0.1:" .. port .. path
end

local function workspace_url(): string
	return console_url("/workspace/start")
end

local function sync_status()
	local now = tern.now()
	status_cache.synced_at = now
	local ok, published = pcall(tern.kv.get, STATUS_KEY)
	if ok and type(published) == "table" and type(published.seq) == "number"
		and (published.phase == "ready" or published.phase == "error")
		and published.seq ~= status_cache.seq then
		status_cache.seq = published.seq
		status_cache.phase = published.phase
		status_cache.changed_at = now
	end
	local shown: StatusPhase = if now - status_cache.changed_at > STATUS_STALE_MS then "stale" else status_cache.phase
	if shown ~= status_cache.shown then
		status_cache.shown = shown
		tern.chrome.refresh()
	end
end

local function sync_tick()
	-- Re-arm first so an error in this pass cannot end the loop.
	tern.timer(STATUS_SYNC_MS, sync_tick)
	sync_status()
end

local function sync_status_soon()
	if tern.now() - status_cache.synced_at >= STATUS_EVENT_SYNC_MS then
		sync_status()
	end
end

local function ensure_status_sync()
	if status_syncing then
		return
	end
	status_syncing = true
	tern.timer(0, sync_tick)
end

-- Built once at load so the 4 ms formatter only indexes a table: a pure
-- formatter still overran that budget once while the machine was under load.
local STATUS_SEGMENTS: { [string]: { StatusSegment } } = {
	ready = { { text = "Company OS", icon = "sparkle", command = "plugin.companyos.agentchat" } },
	error = {
		{ text = "Company OS not ready", icon = "sparkle", tone = "error", command = "plugin.companyos.readiness-cockpit" },
	},
	stale = {
		{ text = "Company OS status stale", icon = "sparkle", tone = "muted", command = "plugin.companyos.readiness-cockpit" },
	},
	checking = {
		{ text = "Company OS …", icon = "sparkle", tone = "muted", command = "plugin.companyos.readiness-cockpit" },
	},
}

tern.chrome.status(function(_pane: StatusPaneInfo): { StatusSegment }?
	return STATUS_SEGMENTS[status_cache.shown]
end)

tern.on("window_start", function(_cx: WindowCx)
	ensure_status_sync()
end)
tern.on("focus", function(_ev: any, _cx: WindowCx)
	sync_status_soon()
end)
tern.on("command_finished", function(_ev: any, _cx: WindowCx)
	sync_status_soon()
end)
-- A plugin reload does not necessarily replay `window_start`.
ensure_status_sync()

tern.command({
	id = "agentchat",
	title = "Company OS AgentChat — Start governed chat",
	icon = "sparkle",
	group = "Company OS",
	run = function(cx)
		open_command(cx, companyos_command({ "chat" }), "Company OS AgentChat", nil)
	end,
})

tern.command({
	id = "workspace",
	title = "Open Company OS Console",
	icon = "file",
	group = "Company OS",
	run = function(cx)
		cx:open(workspace_url())
	end,
})

tern.command({
	id = "code-map",
	title = "Open Company OS code map",
	icon = "file",
	group = "Company OS",
	run = function(cx)
		cx:open(console_url("/workspace/map"))
	end,
})

tern.command({
	id = "readiness",
	title = "Check Company OS readiness",
	icon = "terminal",
	group = "Company OS",
	run = function(cx)
		open_command(cx, companyos_command({ "status" }), "Company OS status", nil)
	end,
})

tern.command({
	id = "readiness-cockpit",
	title = "Open Company OS cockpit",
	icon = "activity",
	group = "Company OS",
	run = function(cx)
		-- `new_block` expects the manifest kind `<plugin>.<block>`, without
		-- the `plugin.` command/action namespace prefix.
		if cx:new_block("companyos.readiness", nil, "tab") == nil then
			cx:toast("error", "Company OS cockpit could not open")
		end
	end,
})

tern.command({
	id = "beads-ready",
	title = "Open Beads ready work",
	icon = "activity",
	group = "Company OS",
	run = function(cx)
		open_command(cx, beads_command("ready"), "Beads ready work", companyos_repo())
	end,
})

tern.command({
	id = "beads-blocked",
	title = "Open blocked Beads",
	icon = "activity",
	group = "Company OS",
	run = function(cx)
		open_command(cx, beads_command("blocked"), "Blocked Beads", companyos_repo())
	end,
})

tern.command({
	id = "connect-omp",
	title = "Connect OMP to Company OS (read-only)",
	icon = "terminal",
	group = "Company OS",
	run = function(cx)
		open_command(cx, companyos_command({ "mcp", "connect", "omp" }), "OMP connection setup", nil)
	end,
})

tern.command({
	id = "check-omp",
	title = "Check OMP connection",
	icon = "terminal",
	group = "Company OS",
	run = function(cx)
		open_command(cx, companyos_command({ "mcp", "doctor", "--client", "omp" }), "OMP connection check", nil)
	end,
})
