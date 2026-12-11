--!strict

local model = require("./model")
local player = require("./view")
local upcoming = require("./upcoming")
local selection = require("./queue_selection")
local library = require("./library")

-- Resolve once on the host. GUI-launched Tern need not inherit a shell PATH.
local function executable(): string
	local override = tern.getenv("TERN_SPOTIFAST_CLI")
	if override and override ~= "" then return override end
	if tern.runtime.os == "macos" then
		local candidates = {
			"/Applications/Spotifast.app/Contents/MacOS/Spotifast",
			(tern.getenv("HOME") or "") .. "/Applications/Spotifast.app/Contents/MacOS/Spotifast",
		}
		for _, path in ipairs(candidates) do
			if tern.fs.exists(path) then return path end
		end
	end
	return "spotifast"
end

local cli = executable()
upcoming.configure(cli)
local active: { [number]: any } = {}
local refresh
local action

local function failure(result: ProcessResult): string
	if result.timed_out then return "Spotifast did not respond within 5 seconds. Retry when it is ready." end
	local message = result.stderr:gsub("%s+$", "")
	if message == "" then message = result.stdout:gsub("%s+$", "") end
	if message == "" then message = "Spotifast exited with code " .. tostring(result.status) end
	return string.sub(message, 1, 500)
end

local function run(state, cx: BlockCx, args: { string }, done)
	if state.busy then return end
	state.busy = true
	local argv = { cli }
	for _, arg in ipairs(args) do table.insert(argv, arg) end
	local ok = pcall(function()
		tern.process.run(argv, { timeout_ms = 5000 }, function(result)
			if active[cx.pane] ~= state then return end
			state.busy = false
			done(result)
			cx:render()
		end)
	end)
	if not ok then
		state.busy = false
		state.connected = false
		state.selecting = false
		state.library_starting = false
		state.queue_expected = nil
		state.track = nil
		state.error = "Cannot start the Spotifast CLI. Install Spotifast or set TERN_SPOTIFAST_CLI in Tern's host environment."
		cx:render()
	end
end

refresh = function(state, cx: BlockCx)
	run(state, cx, { "now-playing", "--raw" }, function(result)
		state.connected = result.status == 0 and not result.timed_out
		if state.connected then
			local track, message = model.parse(result.stdout)
			state.track = track
			state.error = message or state.command_error
			state.connected = message == nil
		else
			state.track = nil
			state.error = failure(result)
		end
		if not state.connected then
			-- Never replay playback changes after an offline reconnect.
			state.queue = {}
			state.selecting = false
			state.library_starting = false
			state.queue_expected = nil
			state.upcoming = upcoming.empty("Start Spotifast to see upcoming songs.")
		elseif #state.queue > 0 then
			local next_action = table.remove(state.queue, 1)
			action(state, cx, next_action.name, next_action.value)
		end
	end)
end

action = function(state, cx: BlockCx, name: string, value: any)
	if name == "compact" then state.details = false; state.help = false; state.artwork = true; state.playlist = true; return end
	if name == "help" then state.details = true; state.help = not state.help; return end
	if name == "details" then state.details = not state.details; return end
	if name == "artwork" then state.artwork = not state.artwork; return end
	if name == "playlist" then state.playlist = not state.playlist; return end
	if name == "library_toggle" then library.toggle(state, cx, function() return active[cx.pane] == state end); return end
	if name == "library_refresh" then library.refresh(state, cx, function() return active[cx.pane] == state end); return end
	if name == "library_pick" then
		value = library.pick(state, value)
		if not value then return end
		name = "playlist_uri"
	elseif name == "library_search" then
		if not state.library_open or state.library_starting then return end
		name, value = library.query(state)
		if not name then return end
	end

	if name == "queue_refresh" then
		upcoming.refresh(state, cx, function() return active[cx.pane] == state end)
		return
	end
	if name == "refresh" then refresh(state, cx); return end
	if not state.connected and name ~= "show" then return end
	if name == "queue_pick" then
		if type(value) ~= "string" then return end
		local version, raw_index = value:match("^([a-f0-9]+):(%d+)$")
		if version ~= state.upcoming.version then
			state.command_error = "The queue changed. Pick your song again from the refreshed list."
			state.error = state.command_error
			return
		end
		local index = tonumber(raw_index)
		local song = if index and index == math.floor(index) then state.upcoming.rows[index] else nil
		if state.selecting or not song or not upcoming.fresh(state.upcoming) then return end
		-- The native app validates this exact queue occurrence before playing it.
		state.selecting = true
		name, value = "queue_select", { index = index, uri = song.uri, title = song.title, version = state.upcoming.version }
	end
	if name == "queue_select" then
		if type(value) ~= "table" or type(value.index) ~= "number" or value.index ~= math.floor(value.index)
			or value.index < 1 or value.index > 100 or type(value.uri) ~= "string" or type(value.version) ~= "string" then return end
	end

	local args = model.command(name, value, state.track)
	if not args and name ~= "queue_select" then return end
	local starting_playlist = name == "playlist_uri" or name == "playlist_search"
	if starting_playlist then state.library_starting = true end
	if state.busy then
		if #state.queue < 16 then
			table.insert(state.queue, { name = name, value = value })
		else
			state.error = "Spotifast is busy. Wait for the queued controls to finish."
			if name == "queue_select" then state.selecting = false end
			if starting_playlist then state.library_starting = false end
		end
		return
	end
	if name == "queue_select" then
		selection.start(state, cx, value,
			function(argv, done) run(state, cx, argv, done) end,
			function(result)
				if result then state.command_error = failure(result); state.error = state.command_error end
				refresh(state, cx)
			end,
			function() return active[cx.pane] == state end)
		return
	end

	run(state, cx, args, function(result)
		if starting_playlist then state.library_starting = false end
		if result.status ~= 0 or result.timed_out then
			state.command_error = failure(result)
			state.error = state.command_error
		else
			state.command_error = nil
			state.error = nil
			if starting_playlist then
				state.library_open = false
				state.queue_expected = { playlist = true, context = if name == "playlist_uri" then value else nil,
					version = state.upcoming.version, updated_at = state.upcoming.updated_at, since = tern.now() }
				state.upcoming = upcoming.empty("Loading playlist…")
				state.queue_checked = -math.huge
				cx:frame({ { "focus", nil } })
			end
		end
		refresh(state, cx)
	end)
end

tern.block.define("mini", {
	init = function(cx: BlockCx, _args, saved)
		local state = { busy = false, connected = false, help = saved and saved.help == true,
			details = saved and saved.details == true,
			artwork = not saved or saved.artwork ~= false, playlist = not saved or saved.playlist ~= false,
			track = nil, error = nil, command_error = nil, queue = {}, cx = cx,
			library = { rows = {}, message = "Choose a saved playlist or enter its name or link." },
			library_open = false, library_loading = false, library_query = "", library_cursor = 0,
			upcoming = upcoming.empty("Reading Spotifast's live queue…"), queue_reading = false, queue_checked = -math.huge }
		active[cx.pane] = state
		refresh(state, cx)
		return state
	end,
	view = function(state, cx) return { main = tern.ui.col({ player.render(state, cx) }) } end,
	title = function(state)
		return if state.track and state.track.title ~= "" then state.track.title .. " · Spotifast" else "Spotifast Mini Player"
	end,
	save = function(state) return { help = state.help, artwork = state.artwork, details = state.details, playlist = state.playlist } end,
	features = { "edit" },
	event = function(state, ev: UiEvent, cx: BlockCx)
		if state.library_open and ev.ev == "focus" then state.library_query_id = ev.id; cx:frame({ { "focus", ev.id } }); return end
		if state.library_open and ev.ev == "edit" and ev.id == state.library_query_id then library.edit(state, ev); return end
		if ev.ev == "action" and type(ev.act) == "string" then action(state, cx, ev.act, ev.value) end
	end,
	key = function(state, key: Key, cx: BlockCx)
		if state.library_open then
			local command = library.key(state, key, cx)
			if command then action(state, cx, command, nil) end
			return true
		end
		if key.ctrl or key.alt or key.meta then return false end
		local keys = { space = "play-pause", left = "previous", right = "next", s = "shuffle",
			r = "repeat_mode", o = "show", d = "details", p = "playlist", f5 = "refresh", ["?"] = "help" }
		if key.name == "up" or key.name == "down" then
			if state.track then action(state, cx, "volume", math.clamp(state.track.volume + (if key.name == "up" then 5 else -5), 0, 100)) end
		elseif keys[key.name] then action(state, cx, keys[key.name], nil)
		else return false end
		return true
	end,
})

-- One host timer, no window pollers. Drop closed panes before launching work;
-- a retained BlockCx alone does not prove that its pane still exists.
local function tick()
	tern.timer(2000, tick)
	if next(active) == nil then return end
	local live = {}
	for _, pane in ipairs(tern.pane.list()) do live[pane.pane] = true end
	for id, state in pairs(active) do
		if live[id] then
			refresh(state, state.cx)
			if tern.now() - state.queue_checked >= 2000 then
				upcoming.refresh(state, state.cx, function() return active[id] == state end)
			end
		else active[id] = nil end
	end
end
tern.timer(2000, tick)
