--!strict

export type Track = {
	state: string,
	title: string,
	artist: string,
	album: string,
	position: number,
	duration: number,
	volume: number,
	shuffle: boolean,
	repeat_mode: string,
	device: string,
}

local M = {}

-- Keep empty fields, including an empty final device. Trimming whitespace
-- would remove tabs and silently move fields onto the wrong controls.
function M.parse(raw: string): (Track?, string?)
	local clean = raw:gsub("[\r\n]+$", "")
	-- The native CLI uses this valid one-word reply before playback starts.
	-- Keep the app connected so its queue and playlist picker remain usable.
	if clean == "stopped" then return nil, nil end
	local fields = string.split(clean, "\t")
	if #fields < 12 then
		return nil, "Spotifast returned incomplete track data. Update Spotifast and retry."
	end
	local position, duration, volume = tonumber(fields[5]), tonumber(fields[6]), tonumber(fields[7])
	if not position or not duration or not volume or position ~= position or duration ~= duration
		or volume ~= volume or math.abs(position) == math.huge or math.abs(duration) == math.huge
		or math.abs(volume) == math.huge then
		return nil, "Spotifast returned invalid playback values."
	end
	return {
		state = fields[1], title = fields[2], artist = fields[3], album = fields[4],
		position = math.clamp(position / 1000, 0, math.max(0, duration / 1000)),
		duration = math.max(0, duration / 1000), volume = math.clamp(volume, 0, 100),
		shuffle = fields[8] == "on", repeat_mode = fields[9], device = fields[12],
	}, nil
end

function M.time(seconds: number): string
	local whole = math.max(0, math.floor(seconds))
	return string.format("%02d:%02d", math.floor(whole / 60), whole % 60)
end

-- Actions are an allowlist. No shell, user strings, track names or arbitrary
-- incoming event values can become executable commands.
function M.command(action: string, value: any, track: Track?): { string }?
	local direct = {
		previous = "previous", play = "play", pause = "pause", next = "next",
		["play-pause"] = "play-pause", shuffle = "shuffle", repeat_mode = "repeat", show = "show",
		stop = "pause",
	}
	if direct[action] then
		return { direct[action] }
	elseif action == "playlist_uri" and type(value) == "string" then
		local id = value:match("^spotify:playlist:([A-Za-z0-9]+)$")
		if id and #id == 22 then return { "play-uri", value } end
	elseif action == "playlist_search" and type(value) == "string" then
		if #value > 0 and #value <= 512 and not value:find("[%z\1-\31\127]") then
			return { "play-search", "--kind", "playlist", "--", value }
		end
	elseif action == "volume" then
		local n = tonumber(value)
		if n and n == n and n >= 0 and n <= 100 then
			return { "volume", tostring(math.floor(n)) }
		end
	elseif action == "seek" and track and track.duration > 0 then
		local n = tonumber(value)
		if n and (n == -10 or n == 10) then
			return { "seek-to", tostring(math.floor(math.clamp(track.position + n, 0, track.duration))) }
		end
	elseif action == "position" and track and track.duration > 0 then
		local n = tonumber(value)
		if n and n == n and n >= 0 and n <= 100 then
			return { "seek-to", tostring(math.floor(track.duration * n / 100)) }
		end
	end
	return nil
end

return M
