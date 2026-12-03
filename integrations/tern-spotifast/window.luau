--!strict

tern.command({
	id = "open",
	title = "Spotifast: Open mini player",
	run = function(cx: WindowCx)
		local focused = cx.session:focused()
		if not focused then
			cx.layout:new_tab({ block = "spotifast.mini" })
			return
		end
		local tab = cx.session:tab_of(focused)
		local player, target = nil, nil
		for _, pane in ipairs(cx.session:panes()) do
			if pane.tab == tab then
				if pane.block == "spotifast.mini" then player = pane.pane
				elseif pane.pane == focused or target == nil then target = pane.pane end
			end
		end
		if player and target then
			cx.layout:move(player, target, "right")
		elseif not player then
			player = cx.layout:split(focused, "right", { block = "spotifast.mini" })
		end
		if player then cx.session:event(player, { ev = "action", act = "compact" }) end
	end,
})
