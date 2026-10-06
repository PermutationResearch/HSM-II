--!strict

type Launch = {
	command: string,
	cwd: string?,
}

type StatusPhase = "checking" | "ready" | "error"

-- How often the status line re-runs `company-os status` (about 0.2 s each).
local STATUS_POLL_MS = 60000
local STATUS_TIMEOUT_MS = 15000

-- The status line formatter must stay pure and fast (Tern disables a chrome
-- formatter that exceeds its 4 ms budget), so it only reads this cache. The
-- poller below owns all process IO and calls `tern.chrome.refresh()`.
local status_cache: { phase: StatusPhase } = { phase = "checking" }
local status_polling = false

local function trim(value: string): string
	return (string.gsub(string.gsub(value, "^%s+", ""), "%s+$", ""))
end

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

local function beads_command(arguments: string): string
	local command = 'company_os_br="${HSM_COMPANY_OS_BR:-$HOME/.local/bin/br}"; if [ ! -x "$company_os_br" ]; then printf "Beads CLI is not executable: %s\\n" "$company_os_br" >&2; exit 127; fi; RUST_LOG=error "$company_os_br"'
	return command .. " " .. arguments .. '; exec "${SHELL:-/bin/zsh}" -l'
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

local function set_status(phase: StatusPhase)
	if status_cache.phase ~= phase then
		status_cache.phase = phase
		tern.chrome.refresh()
	end
end

local function poll_status()
	local argv = companyos_argv({ "status" })
	if argv == nil then
		set_status("error")
		tern.timer(STATUS_POLL_MS, poll_status)
		return
	end
	local ok = pcall(function()
		tern.process.run(argv, { timeout_ms = STATUS_TIMEOUT_MS }, function(result: ProcessResult)
			local ready = result.status == 0
				and string.match(trim(result.stdout), "^company%-os:%s*https?://%S+") ~= nil
			set_status(if ready then "ready" else "error")
			tern.timer(STATUS_POLL_MS, poll_status)
		end)
	end)
	if not ok then
		set_status("error")
		tern.timer(STATUS_POLL_MS, poll_status)
	end
end

local function ensure_status_polling()
	if status_polling then
		return
	end
	status_polling = true
	tern.timer(0, poll_status)
end

tern.chrome.status(function(_pane: StatusPaneInfo): { StatusSegment }?
	local phase = status_cache.phase
	if phase == "ready" then
		return { { text = "Company OS", icon = "sparkle", command = "plugin.companyos.agentchat" } }
	elseif phase == "error" then
		return {
			{
				text = "Company OS not ready",
				icon = "sparkle",
				tone = "error",
				command = "plugin.companyos.readiness-cockpit",
			},
		}
	end
	return {
		{ text = "Company OS …", icon = "sparkle", tone = "muted", command = "plugin.companyos.readiness-cockpit" },
	}
end)

tern.on("window_start", function(_cx: WindowCx)
	ensure_status_polling()
end)
-- A plugin reload does not necessarily replay `window_start`.
ensure_status_polling()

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
