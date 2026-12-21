--!strict
-- The native app owns queue identity, occurrences and playback confirmation.
-- Never emulate a queue-row selection by issuing index-counted Next commands.
local upcoming = require("./upcoming")
local M = {}
local serial = 0

function M.start(state, cx, choice, run, finish, live)
	serial += 1
	local token = string.format("%x-%x-%x-%d", os.time(), cx.pane, math.floor(tern.now()), serial)
	local deadline = tern.now() + 65000
	local observed = false
	local function complete(snapshot, message, result)
		state.selecting = false
		state.selection_label = nil
		state.busy = false
		state.queue_expected = nil
		if snapshot then state.upcoming = snapshot end
		state.command_error = message
		state.error = message
		state.queue_checked = -math.huge
		finish(result)
	end
	local poll
	local function wait()
		state.busy = true
		tern.timer(200, function()
			if not live() then return end
			poll()
		end)
	end
	poll = function()
		state.busy = true
		upcoming.read(function(snapshot)
			if not live() then return end
			state.busy = false
			if snapshot.process_error then complete(snapshot, snapshot.message); return end
			local selection = snapshot.selection
			if type(selection) == "table" and selection.token == token then
				observed = true
				if selection.status == "error" then
					complete(snapshot, selection.error or "Spotifast could not select that song. Choose it again from the refreshed queue.")
					return
				elseif selection.status == "confirmed" then
					if snapshot.current_uri == choice.uri then complete(snapshot, nil)
					else complete(snapshot, "Playback changed before the song selection finished. Choose your song again.") end
					return
				end
			elseif observed then
				complete(snapshot, "Another song selection replaced this request. Choose your song again if needed.")
				return
			end
			if snapshot.available then state.upcoming = snapshot end
			if tern.now() >= deadline then
				complete(snapshot, "Spotifast did not confirm the selected song. Refresh the queue and retry.")
			else wait() end
			cx:render()
		end)
	end
	state.selection_label = choice.title
	run({ "queue-play", choice.version, tostring(choice.index), choice.uri, token }, function(result)
		if result.status ~= 0 or result.timed_out then
			complete(nil, "Spotifast could not accept the song selection.", result)
		else wait() end
	end)
end

return M
