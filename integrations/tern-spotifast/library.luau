--!strict
-- Local playlist browsing and a program-owned query field. No credential access.
local M = {}
local python = tern.getenv("TERN_SPOTIFAST_PYTHON")
if not python or python == "" then python = if tern.runtime.os == "macos" then "/usr/bin/python3" else "python3" end

function M.refresh(state, cx, live)
	if state.library_loading then return end
	state.library_loading = true
	local function complete(value)
		if not live() then return end
		state.library_loading = false
		state.library = value
		cx:render()
		if (value.lookup_remaining or 0) > 0 and state.library_open then
			tern.timer(1000, function()
				if live() and state.library_open and not state.library_starting then M.refresh(state, cx, live) end
			end)
		end
	end
	local ok = pcall(function()
		tern.process.run({ python, "-B", tern.plugin.dir .. "/library_snapshot.py", "--resolve", "--titles-cache", tern.plugin.data .. "/playlist-titles.json" }, { timeout_ms = 12000 }, function(result)
			local parsed, value = pcall(tern.json.decode, result.stdout)
			if result.status == 0 and not result.timed_out and parsed and type(value) == "table" and type(value.rows) == "table" then
				complete(value)
			else complete({ rows = {}, message = "Saved playlists are unavailable. Enter a playlist name or link above." }) end
		end)
	end)
	if not ok then complete({ rows = {}, message = "Python 3 is needed to read saved playlists. You can still enter a name or link." }) end
end

function M.toggle(state, cx, live)
	state.library_open = not state.library_open
	state.library_error = nil
	if state.library_open then
		state.library_query, state.library_cursor, state.library_anchor = "", 0, nil
		state.library_query_id = nil
		state.playlist = true
		M.refresh(state, cx, live)
	else cx:frame({ { "focus", nil } }) end
end

function M.pick(state, token)
	if type(token) ~= "string" or not state.library_open or state.library_starting then return nil end
	local version, index = token:match("^([a-f0-9]+):(%d+)$")
	local row = if version == state.library.version then state.library.rows[tonumber(index)] else nil
	return if row then row.uri else nil
end

function M.query(state)
	local query = (state.library_query or ""):match("^%s*(.-)%s*$")
	if query == "" then state.library_error = "Enter a playlist name or Spotify playlist link."; return nil end
	local id = query:match("^spotify:playlist:([A-Za-z0-9]+)$")
		or query:match("^https://open%.spotify%.com/playlist/([A-Za-z0-9]+)%??[^%s]*$")
	if id and #id == 22 then return "playlist_uri", "spotify:playlist:" .. id end
	local matches = {}
	for _, item in ipairs(state.library.rows or {}) do
		if item.named and item.title:lower() == query:lower() then table.insert(matches, item.uri) end
	end
	if #matches == 1 then return "playlist_uri", matches[1] end
	if #matches > 1 then state.library_error = "Several saved playlists have this name. Choose one below."; return nil end
	if query:find("://", 1, true) or query:match("^spotify:") then
		state.library_error = "Use a Spotify playlist link or a playlist name."
		return nil
	end
	return "playlist_search", query
end

local function units(text)
	local count = 0
	for _, code in utf8.codes(text) do count += if code > 65535 then 2 else 1 end
	return count
end

local function byte_at(text, offset)
	local total, boundary = 0, 0
	for index, code in utf8.codes(text) do
		if total >= offset then return index - 1 end
		total += if code > 65535 then 2 else 1
		boundary = index + #utf8.char(code) - 1
	end
	return boundary
end

function M.cursor(state)
	return units((state.library_query or ""):sub(1, state.library_cursor or 0))
end

local function replace(state, from, to, text)
	if type(text) ~= "string" or text:find("[%z\1-\31\127]") then return end
	local query = state.library_query or ""
	local next_query = query:sub(1, from) .. text .. query:sub(to + 1)
	if #next_query > 512 then return end
	state.library_query, state.library_cursor, state.library_anchor = next_query, from + #text, nil
	state.library_error = nil
end

function M.edit(state, ev)
	local query = state.library_query or ""
	if type(ev.from) ~= "number" or type(ev.to) ~= "number" or ev.len ~= units(query) then return end
	replace(state, byte_at(query, ev.from), byte_at(query, ev.to), ev.text)
end

function M.key(state, key, cx)
	local query, cursor = state.library_query or "", state.library_cursor or 0
	if key.name == "escape" then return "library_toggle" end
	if key.name == "f5" then return "library_refresh" end
	if key.name == "enter" then return "library_search" end
	if (key.meta or key.ctrl) and key.name == "a" then
		state.library_anchor, state.library_cursor = 0, #query
		return nil
	end
	if key.meta or key.ctrl or key.alt then return nil end
	local from, to = math.min(cursor, state.library_anchor or cursor), math.max(cursor, state.library_anchor or cursor)
	local previous = if cursor > 0 then (utf8.offset(query, -1, cursor + 1) or 1) - 1 else 0
	local following = if cursor < #query then (utf8.offset(query, 2, cursor + 1) or (#query + 1)) - 1 else #query
	if key.name == "backspace" then replace(state, if from ~= to then from else previous, to, "")
	elseif key.name == "delete" then replace(state, from, if from ~= to then to else following, "")
	elseif key.name == "left" or key.name == "right" or key.name == "home" or key.name == "end" then
		if key.shift then state.library_anchor = state.library_anchor or cursor else state.library_anchor = nil end
		state.library_cursor = if key.name == "left" then previous elseif key.name == "right" then following elseif key.name == "home" then 0 else #query
	elseif key.text then replace(state, from, to, key.text) end
	return nil
end

return M
