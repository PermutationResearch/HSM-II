--!strict

type ReadinessState = {
	phase: "checking" | "ready" | "error",
	message: string,
	url: string?,
	attempt: number,
}

local function trim(value: string): string
	return (string.gsub(string.gsub(value, "^%s+", ""), "%s+$", ""))
end

local function cli_path(): string?
	local configured = tern.getenv("HSM_COMPANY_OS_CLI")
	if configured ~= nil and configured ~= "" then
		return configured
	end
	local home = tern.getenv("HOME")
	if home == nil or home == "" then
		return nil
	end
	return home .. "/.local/bin/companyos"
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

	local cli = cli_path()
	if cli == nil then
		state.phase = "error"
		state.message = "HOME is unavailable. Set HSM_COMPANY_OS_CLI to the Company OS CLI path."
		if mounted then
			cx:render()
		end
		return
	end

	local ok, failure = pcall(function()
		tern.process.run({ cli, "status" }, { timeout_ms = 15000 }, function(result: ProcessResult)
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
end

local function refresh_button(): Node
	return tern.ui.el("button", {
		text = "Refresh readiness",
		actions = { click = "refresh" },
		attrs = { ["aria-label"] = "Refresh Company OS readiness" },
	})
end

tern.block.define("readiness", {
	init = function(cx: BlockCx, _args: { string }, _saved: any): ReadinessState
		local state: ReadinessState = {
			phase = "checking",
			message = "Checking Company OS readiness…",
			url = nil,
			attempt = 0,
		}
		refresh(state, cx, false)
		return state
	end,
	view = function(state: ReadinessState, _cx: BlockCx): BlockView
		local detail: { Node } = {
			tern.ui.text(state.message),
		}
		if state.url ~= nil then
			table.insert(detail, tern.ui.text(tern.ui.link(state.url, state.url)))
		end
		local fraction = if state.phase == "ready" then 1 else 0
		local label = if state.phase == "checking" then "Checking" elseif state.phase == "ready" then "Ready" else "Needs attention"
		return {
			main = tern.ui.col({
				tern.ui.card("Company OS readiness", {
					tern.ui.progress(if state.phase == "checking" then nil else fraction, label),
					tern.ui.badge(label, if state.phase == "ready" then "good" elseif state.phase == "error" then "bad" else "accent"),
					tern.ui.col(detail),
				}),
				tern.ui.text(tern.ui.span("Status is a read-only snapshot. Refresh to check again.", "muted")),
			}),
			dock = tern.ui.col({ refresh_button() }),
		}
	end,
	title = function(_state: ReadinessState): string
		return "Company OS readiness"
	end,
	key = function(state: ReadinessState, key: Key, cx: BlockCx): boolean
		if key.name == "f5" or (key.name == "r" and not key.ctrl and not key.alt and not key.meta) then
			refresh(state, cx, true)
			return true
		end
		return false
	end,
	event = function(state: ReadinessState, ev: UiEvent, cx: BlockCx)
		if ev.ev == "action" and ev.act == "refresh" then
			refresh(state, cx, true)
		end
	end,
})
