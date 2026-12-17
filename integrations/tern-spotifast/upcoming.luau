--!strict
-- Queue state comes from the running app, independently of its session file.
local M = {}
local cli = "spotifast"

function M.configure(executable: string)
	cli = executable
end

function M.empty(message: string)
	return { available = false, rows = {}, message = message }
end

function M.read(done)
	local ok = pcall(function()
		tern.process.run({ cli, "queue", "--raw" }, { timeout_ms = 5000 }, function(result)
			local parsed, value = pcall(tern.json.decode, result.stdout)
			if result.status ~= 0 or result.timed_out or not parsed or type(value) ~= "table" or type(value.rows) ~= "table" then
				local message = "Spotifast's live queue is unavailable. Retry when the app is ready."
				if result.stderr:find("unrecognized subcommand", 1, true) then
					message = "Spotifast needs the native queue-control update before songs can be selected here."
				end
				local failed = M.empty(message)
				failed.process_error = true
				done(failed)
				return
			end
			value.live = true
			if value.available then
				if value.source ~= "local_engine" and value.source ~= "remote_api" and value.source ~= "saved_resume" then
					local failed = M.empty("Spotifast needs the native queue-control update before songs can be selected here.")
					failed.process_error = true
					done(failed); return
				end
				if type(value.version) ~= "string" or not value.version:match("^[a-f0-9]+$") or #value.rows > 100 then
					done(M.empty("Spotifast returned an unsupported live queue.")); return
				end
				for _, row in ipairs(value.rows) do
					if type(row) ~= "table" or type(row.uri) ~= "string" or not row.uri:match("^spotify:[a-z]+:[A-Za-z0-9]+$")
						or type(row.title) ~= "string" or type(row.artist) ~= "string" or type(row.duration) ~= "number"
						or row.duration ~= row.duration or row.duration < 0 or row.duration == math.huge then
						done(M.empty("Spotifast returned an unsupported live queue item.")); return
					end
				end
			end
			done(value)
		end)
	end)
	if not ok then done(M.empty("Cannot start Spotifast's queue reader.")) end
end

function M.refresh(state, cx: BlockCx, live)
	if state.queue_reading or state.selecting or not state.connected then return end
	state.queue_reading = true
	state.queue_checked = tern.now()
	M.read(function(value)
		if not live() then return end
		state.queue_reading = false
		if not state.connected then
			state.upcoming = M.empty("Start Spotifast to see upcoming songs.")
		elseif state.selecting then
			-- A response started before the click cannot replace its selection.
		elseif state.queue_expected then
			local expected = state.queue_expected
			if value.available and value.context_uri and (not expected.context or value.context_uri == expected.context) then
				state.upcoming = value
				state.queue_expected = nil
			elseif tern.now() - expected.since > 30000 then
				state.upcoming = M.empty("The playlist could not be loaded. Choose a playlist below to retry.")
				state.queue_expected = nil
			end
		else state.upcoming = value end
		cx:render()
	end)
end

function M.fresh(snapshot): boolean
	return snapshot and snapshot.live == true and snapshot.available == true
		and snapshot.selectable ~= false and not snapshot.pending
end

return M
