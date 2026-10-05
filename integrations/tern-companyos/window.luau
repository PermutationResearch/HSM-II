--!strict

type Launch = {
	command: string,
	cwd: string?,
}

local AGENTCHAT_ACTION = "plugin.companyos.agentchat"

local function focused_cwd(cx: WindowCx): string?
	local focused = cx.session:focused()
	if focused == nil then
		return nil
	end

	for _, pane in cx.session:panes() do
		if pane.pane == focused and pane.cwd ~= "" then
			return pane.cwd
		end
	end

	return nil
end

local function open_cli(cx: WindowCx, command: string, label: string)
	local launch: Launch = {
		command = command,
		cwd = focused_cwd(cx),
	}
	if cx.layout:new_tab(launch) == nil then
		cx:toast("error", label .. " could not open")
	end
end

local function companyos_command(arguments: string): string
	local command = 'company_os_cli="${HSM_COMPANY_OS_CLI:-$HOME/.local/bin/companyos}"; if [ ! -x "$company_os_cli" ]; then printf "Company OS CLI is not executable: %s\\n" "$company_os_cli" >&2; exit 127; fi; exec "$company_os_cli"'
	if arguments == "" then
		return command
	end
	return command .. " " .. arguments
end

local function workspace_url(): string
	local port = tern.getenv("HSM_COMPANY_CONSOLE_PORT") or "3050"
	local numeric_port = tonumber(port)
	if not string.match(port, "^%d+$") or numeric_port == nil or numeric_port < 1 or numeric_port > 65535 then
		port = "3050"
	end
	return "http://127.0.0.1:" .. port .. "/workspace/start"
end

tern.command({
	id = "agentchat",
	title = "Company OS AgentChat — Start governed chat",
	icon = "sparkle",
	group = "Company OS",
	run = function (cx)
		open_cli(cx, companyos_command(""), "Company OS AgentChat")
	end,
})

tern.command({
	id = "workspace",
	title = "Open Company OS Console",
	icon = "file",
	group = "Company OS",
	run = function (cx)
		cx:open(workspace_url())
	end,
})

tern.command({
	id = "readiness",
	title = "Check Company OS readiness",
	icon = "terminal",
	group = "Company OS",
	run = function (cx)
		open_cli(cx, companyos_command("status"), "Company OS status")
	end,
})

tern.command({
	id = "readiness-cockpit",
	title = "Open Company OS readiness cockpit",
	icon = "activity",
	group = "Company OS",
	run = function(cx)
		if cx:new_block("companyos.readiness") == nil then
			cx:toast("error", "Company OS readiness cockpit could not open")
		end
	end,
})

tern.command({
	id = "connect-omp",
	title = "Connect OMP to Company OS (read-only)",
	icon = "terminal",
	group = "Company OS",
	run = function (cx)
		open_cli(cx, companyos_command("mcp connect omp"), "OMP connection setup")
	end,
})

tern.command({
	id = "check-omp",
	title = "Check OMP connection",
	icon = "terminal",
	group = "Company OS",
	run = function (cx)
		open_cli(cx, companyos_command("mcp doctor --client omp"), "OMP connection check")
	end,
})

tern.chrome.status(function (_pane)
	return {
		{
			text = "AgentChat",
			icon = "sparkle",
			tone = "accent",
			command = AGENTCHAT_ACTION,
		},
	}
end)
