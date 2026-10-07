--!strict

-- Local usage counts: which palette actions, status-line clicks, cockpit keys
-- and Carly tools people actually use, so the cockpit is trimmed and reordered
-- on evidence. Each event is one JSON line, {"t": epoch seconds, "e": name},
-- in <plugin data>/usage/<YYYY-MM-DD>.<half>.jsonl. Nothing else is written:
-- no arguments, output, or Company OS data. The files stay on this machine;
-- scripts/company-os-tern-usage.mjs summarises them.
-- Set HSM_COMPANY_OS_TERN_USAGE=0 to stop recording.
--
-- Callers run under Tern's hook budgets (50 ms on the window half's UI
-- thread), so a record is one read and rewrite of today's small file, capped
-- in size, and every failure is swallowed: counting never breaks the action
-- it counts. Two windows writing the same day file at the same instant can
-- lose one line; for human clicks that is rare enough to ignore.

-- About 4,000 events a day; past this the day stops recording rather than
-- making each click slower.
local MAX_DAY_BYTES = 262144

local usage = {}

local enabled: boolean? = nil
local dir_ready = false

local function write_event(half: string, event: string)
	if enabled == nil then
		enabled = tern.getenv("HSM_COMPANY_OS_TERN_USAGE") ~= "0"
	end
	if not enabled then
		return
	end
	local dir = tern.plugin.data .. "/usage"
	if not dir_ready then
		if not tern.fs.exists(dir) then
			tern.fs.mkdir(dir)
		end
		dir_ready = true
	end
	local path = dir .. "/" .. os.date("%Y-%m-%d") .. "." .. half .. ".jsonl"
	-- A read over the cap raises, which ends recording for the day.
	local existing = if tern.fs.exists(path) then tern.fs.read(path, MAX_DAY_BYTES) else ""
	tern.fs.write(path, existing .. tern.json.encode({ t = os.time(), e = event }) .. "\n")
end

function usage.record(half: "window" | "host", event: string)
	pcall(write_event, half, event)
end

return usage
