local feature = TalkAction("!autoloot")

local validValues = {
	"all",
	"on",
	"off",
}

-- Same classes the bestiary groups a monster's loot by (IOBestiary::calculateDifficult).
local rarityNames = {
	[1] = "Uncommon or rarer items",
	[2] = "Semi-Rare or rarer items",
	[3] = "Rare or rarer items",
	[4] = "Very Rare items",
}

local function raritySuffix()
	local minRarity = math.max(0, math.min(4, configManager.getNumber(configKeys.AUTOLOOT_MIN_RARITY)))
	if minRarity == 0 then
		return ""
	end
	return " Only " .. rarityNames[minRarity] .. " are collected automatically."
end

function feature.onSay(player, words, param)
	if not configManager.getBoolean(configKeys.AUTOLOOT) then
		return true
	end
	if configManager.getBoolean(configKeys.VIP_SYSTEM_ENABLED) and configManager.getBoolean(configKeys.VIP_AUTOLOOT_VIP_ONLY) and not player:isVip() then
		player:sendCancelMessage("You need to be VIP to use this command!")
		return true
	end
	if not table.contains(validValues, param) then
		local validValuesStr = table.concat(validValues, "/")
		player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "Invalid param specified. Usage: !autoloot [" .. validValuesStr .. "]")
		return true
	end

	if param == "all" then
		player:setFeature(Features.AutoLoot, 2)
		player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "AutoLoot is now enabled for all kills (including bosses)." .. raritySuffix())
	elseif param == "on" then
		player:setFeature(Features.AutoLoot, 1)
		player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "AutoLoot is now enabled for all regular kills (no bosses)." .. raritySuffix())
	elseif param == "off" then
		player:setFeature(Features.AutoLoot, 0)
		player:sendTextMessage(MESSAGE_EVENT_ADVANCE, "AutoLoot is now disabled.")
	end
	return true
end

feature:separator(" ")
feature:groupType("normal")
feature:register()
