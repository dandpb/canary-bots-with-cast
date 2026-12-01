local quest = Storage.Quest.U14_15.TheWayOfTheMonk
local config = {
	{ pos = Position(32046, 31861, 5), storage = quest.DawnportFirstShrine },
	{ pos = Position(32082, 31879, 5), storage = quest.DawnportSecondShrine },
	{ pos = Position(32048, 31888, 6), storage = quest.DawnportThirdShrine },
	{ pos = Position(32067, 31915, 6), storage = quest.DawnportFourthShrine },
}

local Shrines = Action()
function Shrines.onUse(player, item, fromPosition, target, toPosition, isHotkey)
	if player:getVocation():getBaseId() ~= VOCATION.BASE_ID.MONK or player:getStorageValue(quest.QuestLine) < 1 then
		player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "Speak to Ambassador Manop about his invitation before visiting the shrines as a monk.")
		return true
	end

	for _, shrine in ipairs(config) do
		if fromPosition == shrine.pos then
			if player:getStorageValue(shrine.storage) >= 1 then
				player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "You have already honoured the ways of the Merudri at this shrine.")
				return true
			end

			player:setStorageValue(shrine.storage, 1)
			player:addExperience(50, true)
			player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "You honour the ways of the Merudri at the shrine of Darkness.")
			fromPosition:sendMagicEffect(37)

			if item:getId() == 50242 then
				item:transform(50244)
				addEvent(function()
					local tile = Tile(shrine.pos)
					local activeShrine = tile and tile:getItemById(50244)
					if activeShrine then
						activeShrine:transform(50242)
					end
				end, 30 * 1000)
			end
			return true
		end
	end
	return true
end

for _, shrine in ipairs(config) do
	Shrines:position(shrine.pos)
end
Shrines:register()
