--!strict
local model = require("./model")
local upcoming = require("./upcoming")
local ui = tern.ui
local M = {}

local function el(class, text, children)
	return ui.node("el", { tag = "div", class = class, text = text }, children)
end

function M.render(state)
	local snapshot = state.upcoming
	local rows = {}
	if state.connected and state.track then
		table.insert(rows, el("wa-current-row", nil, {
			el("wa-song-label", "▶ " .. state.track.artist .. " - " .. state.track.title),
			el("wa-song-duration", model.time(state.track.duration)),
		}))
	end
	local enabled = state.connected and not state.selecting and upcoming.fresh(snapshot)
	for index, song in ipairs(snapshot.rows or {}) do
		table.insert(rows, ui.node("el", {
			tag = "button", class = "wa-song", key = (snapshot.version or "") .. ":" .. tostring(index),
			role = "queue_play=" .. tostring(index),
			title = "Play " .. song.title .. " in Spotifast",
			disabled = not enabled, attrs = { ["aria-disabled"] = if enabled then "false" else "true" },
			actions = if enabled then { click = "queue_pick=" .. (snapshot.version or "") .. ":" .. tostring(index) } else {},
		}, {
			el("wa-song-label", tostring(index) .. ". " .. song.artist .. " - " .. song.title),
			el("wa-song-duration", model.time(song.duration)),
		}))
	end
	if #snapshot.rows == 0 then
		table.insert(rows, el("wa-queue-empty", snapshot.message or "No upcoming songs. Choose a playlist below to start another one."))
	end
	local stamp = "Live queue"
	if state.selecting then stamp = "Selecting " .. (state.selection_label or "song") .. "…"
	elseif snapshot.pending then stamp = "Loading playlist…"
	elseif not snapshot.available then stamp = "Waiting for Spotifast"
	elseif snapshot.selectable == false then stamp = snapshot.message or "Refreshing queue…"
	elseif snapshot.message then stamp = snapshot.message
	elseif snapshot.source == "saved_resume" then stamp = "Saved queue · select a song to resume"
	end
	return el("wa-playlist", nil, {
		el("wa-queue-header", nil, { el("wa-queue-corner-left"), el("wa-queue-heading", "UP NEXT"), el("wa-queue-corner-right") }),
		el("wa-queue-list", nil, rows),
		el("wa-queue-footer", nil, {
			el("wa-queue-stamp", stamp),
			ui.node("el", { tag = "button", class = "wa-queue-choose", text = "Choose playlist", role = "choose_playlist",
				title = "Choose a playlist inside Tern", actions = { click = "library_toggle" } }),
			ui.node("el", { tag = "button", class = "wa-queue-refresh", text = "↻", role = "queue_refresh",
				title = "Read Spotifast's live queue", actions = { click = "queue_refresh" } }),
		}),
	})
end

return M
