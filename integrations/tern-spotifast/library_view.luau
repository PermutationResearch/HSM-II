--!strict
local library = require("./library")
local ui = tern.ui
local M = {}

local function el(class, text, children)
	return ui.node("el", { tag = "div", class = class, text = text }, children)
end

function M.render(state)
	local rows = {}
	local query = (state.library_query or ""):lower()
	local enabled = state.connected and not state.library_starting and not state.selecting
	for index, item in ipairs(state.library.rows or {}) do
		if query ~= "" and not item.title:lower():find(query, 1, true) and not item.uri:lower():find(query, 1, true) then continue end
		table.insert(rows, ui.node("el", {
			tag = "button", class = "wa-song wa-library-row", key = item.uri,
			role = "library_pick=" .. tostring(index), title = "Play " .. item.title,
			attrs = { ["aria-disabled"] = if enabled then "false" else "true" },
			actions = if enabled then { click = "library_pick=" .. state.library.version .. ":" .. tostring(index) } else {},
		}, {
			el("wa-library-label", item.title),
			el("wa-library-detail", if not item.named then "Name unavailable" elseif item.recent then "Recent" else "Saved"),
		}))
	end
	return el("wa-playlist", nil, {
		el("wa-queue-header", nil, { el("wa-queue-corner-left"), el("wa-queue-heading", "PLAYLISTS"), el("wa-queue-corner-right") }),
		el("wa-library-search", nil, {
			ui.node("input", { key = "playlist_query", role = "playlist_query", text = state.library_query or "",
				cursor = library.cursor(state), placeholder = "Playlist name or Spotify playlist link", aria = "Playlist name or Spotify playlist link" }),
			ui.node("el", { tag = "button", class = "wa-queue-choose", text = "Play playlist", role = "library_search",
				title = "Play this playlist link, or Spotify's best playlist match for the name",
				actions = if enabled then { click = "library_search" } else {},
				attrs = { ["aria-disabled"] = if enabled then "false" else "true" } }),
		}),
		el("wa-library-message", state.library_error or (if state.library_starting then "Starting playlist…"
			elseif state.library_loading then "Reading saved playlists…" else state.library.message)),
		el("wa-library-hint", "Type a name to filter. Play uses a saved exact match, otherwise Spotify’s best match."),
		el("wa-queue-list wa-library-list", nil, rows),
		el("wa-queue-footer", nil, {
			el("wa-queue-stamp", tostring(#(state.library.rows or {})) .. " saved playlists"),
			ui.node("el", { tag = "button", class = "wa-queue-choose", text = "Back to queue", role = "library_back", actions = { click = "library_toggle" } }),
			ui.node("el", { tag = "button", class = "wa-queue-refresh", text = "↻", role = "library_refresh", title = "Refresh saved playlists", actions = { click = "library_refresh" } }),
		}),
	})
end

return M
