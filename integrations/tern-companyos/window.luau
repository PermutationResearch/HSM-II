--!strict

type Launch = {
	command: string,
	cwd: string?,
}

type StatusPhase = "checking" | "ready" | "error"

-- Tern disables a hook that exceeds its wall-clock budget (4 ms for chrome
-- formatters, 50 ms for every window call, 2 s for host calls) until the next
-- plugin reload. A process spawn or a stalled machine can blow 50 ms, so this
-- half never runs `company-os status` itself: host.luau polls it and stores
-- the phase under STATUS_KEY in `tern.kv` (shared by both halves). Here a cheap
-- timer only copies that phase into `status_cache`, which the pure formatter
-- reads, and calls `tern.chrome.refresh()` when it changed. Keep STATUS_KEY in
-- step with host.luau.
local STATUS_KEY = "status_phase"
local STATUS_SYNC_MS = 3000

local status_cache: { phase: StatusPhase } = { phase = "checking" }
local status_sync_started = false
local last_status_sync = -STATUS_SYNC_MS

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

-- A tab command that runs `br <arguments>`. The executable is
-- $HSM_COMPANY_OS_BR when set, else `br` on PATH, else ~/.local/bin/br (a
-- GUI-launched Tern shell often lacks that directory on PATH). When none is
-- usable it says so and still leaves a shell open, so the message stays
-- readable. host.luau resolves the same order for the cockpit block.
local function beads_command(arguments: string): string
	local resolve = 'company_os_br="${HSM_COMPANY_OS_BR:-}"; '
		.. 'if [ -z "$company_os_br" ]; then company_os_br="$(command -v br 2>/dev/null)"; fi; '
		.. 'if [ -z "$company_os_br" ] && [ -x "$HOME/.local/bin/br" ]; then company_os_br="$HOME/.local/bin/br"; fi; '
	local run = 'if [ -z "$company_os_br" ] || [ ! -x "$company_os_br" ]; then '
		.. 'printf "Beads CLI (br) not found. Put br on PATH, install it at ~/.local/bin/br, or set HSM_COMPANY_OS_BR. Tried: %s\\n" "${company_os_br:-PATH and ~/.local/bin/br}" >&2; '
		.. 'else RUST_LOG=error "$company_os_br" ' .. arguments .. '; fi; '
	return resolve .. run .. 'exec "${SHELL:-/bin/zsh}" -l'
end

local function workspace_url(): string
	local port = tern.getenv("HSM_COMPANY_CONSOLE_PORT") or "3050"
	local numeric_port = tonumber(port)
	if not string.match(port, "^%d+$") or numeric_port == nil or numeric_port < 1 or numeric_port > 65535 then
		port = "3050"
	end
	return "http://127.0.0.1:" .. port .. "/workspace/start"
end

local function sync_status()
	last_status_sync = tern.now()
	local ok, stored = pcall(tern.kv.get, STATUS_KEY)
	if not ok then
		return
	end
	local phase: StatusPhase = "checking"
	if stored == "ready" or stored == "error" then
		phase = stored
	end
	if status_cache.phase ~= phase then
		status_cache.phase = phase
		tern.chrome.refresh()
	end
end

-- The timer re-arms before it works, so one failed sync cannot end the chain.
local function status_tick()
	tern.timer(STATUS_SYNC_MS, status_tick)
	sync_status()
end

local function ensure_status_sync()
	if status_sync_started then
		return
	end
	status_sync_started = true
	tern.timer(0, status_tick)
end

-- Segments are built once: the formatter allocates nothing and does no IO.
local READY_SEGMENTS: { StatusSegment } =
	{ { text = "Company OS", icon = "sparkle", command = "plugin.companyos.agentchat" } }
local ERROR_SEGMENTS: { StatusSegment } = {
	{
		text = "Company OS not ready",
		icon = "sparkle",
		tone = "error",
		command = "plugin.companyos.readiness-cockpit",
	},
}
local CHECKING_SEGMENTS: { StatusSegment } = {
	{ text = "Company OS …", icon = "sparkle", tone = "muted", command = "plugin.companyos.readiness-cockpit" },
}

tern.chrome.status(function(_pane: StatusPaneInfo): { StatusSegment }?
	local phase = status_cache.phase
	if phase == "ready" then
		return READY_SEGMENTS
	elseif phase == "error" then
		return ERROR_SEGMENTS
	end
	return CHECKING_SEGMENTS
end)

tern.on("window_start", function(_cx: WindowCx)
	ensure_status_sync()
end)
-- A plugin reload does not necessarily replay `window_start`.
ensure_status_sync()

-- Tern disables the timer hook for the rest of the session if one call ever
-- overruns, which would freeze the segment. Focus changes are a different
-- hook, so they keep the segment fresh as a throttled fallback.
tern.on("focus", function(_ev: FocusEvent, _cx: WindowCx)
	if tern.now() - last_status_sync >= STATUS_SYNC_MS then
		sync_status()
	end
end)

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
