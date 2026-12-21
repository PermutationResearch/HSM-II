--!strict
local model = require("./model")
local playlist = require("./playlist")
local library_view = require("./library_view")
local ui = tern.ui
local M = {}

local function el(class: string, text: string?, children: { Node }?): Node
	return ui.node("el", { tag = "div", class = class, text = text }, children)
end

local function button(class: string, action: string, title: string, disabled: boolean?, text: string?): Node
	return ui.node("el", {
		tag = "button", class = "wa-button " .. class, text = text, key = action .. ":" .. title,
		role = action, title = title, disabled = disabled == true,
		actions = { click = action }, attrs = { ["aria-label"] = title },
	})
end

local function clock(seconds: number): Node
	local display = model.time(seconds):gsub(":", "")
	local digits = {}
	for i = 1, 4 do
		table.insert(digits, el("wa-digit wa-digit-" .. display:sub(i, i) .. " wa-digit-place-" .. tostring(i)))
	end
	return el("wa-clock", nil, digits)
end

function M.render(state, cx: BlockCx): Node
	local track = state.track
	local ready = state.connected and track ~= nil
	local disabled = not ready
	local playing = ready and track.state == "playing"
	local position = if track then track.position else 0
	local duration = if track then track.duration else 0
	local volume = if track then math.floor(track.volume) else 0
	local percent = if duration > 0 then position / duration * 100 else 0
	local seek, levels = {}, {}
	for i = 0, 24 do
		local point = i * 100 / 24
		table.insert(seek, button("wa-position-segment", "position=" .. tostring(point),
			"Seek to " .. model.time(duration * point / 100), disabled or duration == 0))
	end
	for level = 0, 100, 10 do
		table.insert(levels, button("wa-volume-segment", "volume=" .. tostring(level),
			"Set volume to " .. tostring(level) .. "%", disabled))
	end
	local title = if ready and track.title ~= "" then track.title else "NO TRACK LOADED"
	local artist = if ready then (if track.artist ~= "" then track.artist else "Unknown artist")
		elseif state.connected then "Choose a song or playlist below" else "Start Spotifast to connect"
	local main = {
		el("wa-titlebar"), clock(position),
		button("wa-menu", "details", "Show or hide track details (D)", false),
		el("wa-play-state " .. (if playing then "wa-playing" else "wa-paused")),
		el("wa-track", string.upper((if ready then artist .. " - " else "") .. title)),
		button("wa-previous", "previous", "Previous track (Left)", disabled),
		button("wa-play", "play", "Play", not state.connected), button("wa-pause", "pause", "Pause", disabled),
		button("wa-stop", "stop", "Pause playback", disabled),
		button("wa-next", "next", "Next track (Right)", disabled),
		button("wa-open", "show", "Open Spotifast", state.busy),
		button("wa-shuffle " .. (if track and track.shuffle then "wa-on" else ""), "shuffle", "Toggle shuffle (S)", disabled),
		button("wa-repeat " .. (if track and track.repeat_mode ~= "off" then "wa-on" else ""), "repeat_mode", "Cycle repeat (R)", disabled),
		button("wa-eq", "artwork", "Show or hide skin artwork", false),
		button("wa-library", "playlist", "Show or hide upcoming songs (P)", false),
		el("wa-volume-track wa-volume-frame-" .. tostring(math.floor(volume * 27 / 100))),
		el("wa-volume-thumb wa-volume-thumb-" .. tostring(volume)),
		el("wa-volume-hotspots", nil, levels), el("wa-position-track"),
		el("wa-position-thumb wa-position-thumb-" .. tostring(math.floor(percent))),
		el("wa-position-hotspots", nil, seek),
	}
	local canvas = el("wa-canvas", nil, { el("wa-main", nil, main) })
	if state.artwork then table.insert(canvas.c, el("wa-artwork")) end
	local panels = {
		el("wa-skin-shell" .. (if state.artwork then " wa-with-artwork" else ""), nil, { canvas }),
	}
	if state.playlist then table.insert(panels, if state.library_open then library_view.render(state) else playlist.render(state)) end
	local body = {
		el("wa-layout" .. (if state.artwork then " wa-layout-artwork" else "")
			.. (if state.playlist then "" else " wa-layout-no-playlist"), nil, panels),
	}
	if state.details then
		table.insert(body, el("wa-info", nil, {
			el("wa-info-title", title), el("wa-info-artist", artist),
			el("wa-info-details", (if playing then "PLAYING" elseif ready then string.upper(track.state)
				elseif state.connected then "STOPPED" else "OFFLINE")
				.. " · " .. model.time(position) .. " / " .. model.time(duration) .. " · " .. tostring(volume) .. "%"
				.. (if ready and track.device ~= "" then " · " .. track.device else "")),
			el("wa-info-album", if ready then track.album else ""),
		}))
		table.insert(body, el("wa-tools", nil, {
			button("wa-tool", "seek=-10", "Seek back 10 seconds", disabled or duration == 0, "−10s"),
			button("wa-tool", "seek=10", "Seek forward 10 seconds", disabled or duration == 0, "+10s"),
			button("wa-tool", "help", "Keyboard shortcuts", false, "?"),
			button("wa-tool", "refresh", "Refresh (F5)", state.busy, "↻"),
			el("wa-footer-status", if state.busy then "WORKING…" elseif state.connected then "CONNECTED / SPOTIFAST" else "WAITING FOR SPOTIFAST"),
		}))
	end
	if state.error then table.insert(body, el("wa-error", state.error)) end
	if state.help and state.details then table.insert(body, el("wa-help", "Space  play/pause · ← →  track · ↑ ↓  volume\nS  shuffle · R  repeat · O  open Spotifast · F5  refresh · D  details")) end
	return el("wa-player" .. (if state.details then " wa-expanded" else ""), nil, body)
end

return M
