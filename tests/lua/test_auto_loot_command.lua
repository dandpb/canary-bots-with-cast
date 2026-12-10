-- Run from the repository root: lua tests/lua/test_auto_loot_command.lua
-- The !autoloot talk action is production Lua; the config values and the player are
-- controlled at the binding boundary, so each case checks the feature value it stores
-- and the message it sends.

Features = { AutoLoot = "autoloot" }
configKeys = {
	AUTOLOOT = "autoloot",
	VIP_SYSTEM_ENABLED = "vipSystem",
	VIP_AUTOLOOT_VIP_ONLY = "vipOnly",
	AUTOLOOT_MIN_RARITY = "minRarity",
}
MESSAGE_EVENT_ADVANCE = 1
local values = {}
configManager = {
	getNumber = function(key)
		return values[key]
	end,
	getBoolean = function(key)
		return values[key]
	end,
}

dofile("data/libs/functions/tables.lua")

local actions = {}
function TalkAction(words)
	local action = {}
	function action:separator() end
	function action:groupType() end
	function action:register()
		actions[words] = self
	end
	return action
end

local player
dofile("data/scripts/talkactions/player/auto_loot.lua")

local passed, failed = 0, 0
local function test(name, callback)
	values = { autoloot = true, vipSystem = false, vipOnly = false, minRarity = 0 }
	player = { vip = true, features = {}, messages = {} }
	function player:setFeature(feature, value)
		self.features[feature] = value
	end
	function player:sendTextMessage(class, message)
		table.insert(self.messages, { class = class, text = message })
	end
	function player:sendCancelMessage(message)
		table.insert(self.messages, { cancel = true, text = message })
	end
	function player:isVip()
		return self.vip
	end

	local ok, reason = pcall(callback)
	if ok then
		passed = passed + 1
	else
		failed = failed + 1
		io.stderr:write(name .. ": " .. tostring(reason) .. "\n")
	end
end

local function say(param)
	assert(actions["!autoloot"].onSay(player, "!autoloot", param) == true)
end

local ENABLED_ALL = "AutoLoot is now enabled for all kills (including bosses)."
local ENABLED_ON = "AutoLoot is now enabled for all regular kills (no bosses)."
local DISABLED = "AutoLoot is now disabled."

local function assertMessage(text)
	assert(#player.messages == 1, "expected exactly one message, got " .. #player.messages)
	assert(player.messages[1].text == text, "unexpected message: " .. tostring(player.messages[1].text))
	assert(player.messages[1].class == MESSAGE_EVENT_ADVANCE)
end

test("each setting stores its feature value and sends its message", function()
	say("all")
	assert(player.features.autoloot == 2)
	assertMessage(ENABLED_ALL)
end)

test("on stores 1", function()
	say("on")
	assert(player.features.autoloot == 1)
	assertMessage(ENABLED_ON)
end)

test("off stores 0", function()
	say("off")
	assert(player.features.autoloot == 0)
	assertMessage(DISABLED)
end)

local suffixes = {
	[1] = " Only Uncommon or rarer items are collected automatically.",
	[2] = " Only Semi-Rare or rarer items are collected automatically.",
	[3] = " Only Rare or rarer items are collected automatically.",
	[4] = " Only Very Rare items are collected automatically.",
}
for rarity = 1, 4 do
	test("rarity floor " .. rarity .. " is reported when enabling", function()
		values.minRarity = rarity
		say("all")
		assert(player.features.autoloot == 2)
		assertMessage(ENABLED_ALL .. suffixes[rarity])
	end)
	test("rarity floor " .. rarity .. " is reported for regular kills only", function()
		values.minRarity = rarity
		say("on")
		assert(player.features.autoloot == 1)
		assertMessage(ENABLED_ON .. suffixes[rarity])
	end)
	test("rarity floor " .. rarity .. " is not reported when disabling", function()
		values.minRarity = rarity
		say("off")
		assert(player.features.autoloot == 0)
		assertMessage(DISABLED)
	end)
end

test("a floor below the class scale collects everything", function()
	values.minRarity = -1
	say("all")
	assertMessage(ENABLED_ALL)
end)

test("a floor above the class scale reads as the top class", function()
	values.minRarity = 99
	say("all")
	assertMessage(ENABLED_ALL .. suffixes[4])
end)

test("a switched-off AutoLoot changes nothing", function()
	values.autoloot = false
	say("all")
	say("off")
	assert(player.features.autoloot == nil)
	assert(#player.messages == 0)
end)

test("an invalid parameter is refused without touching the feature", function()
	say("everything")
	assert(player.features.autoloot == nil)
	assertMessage("Invalid param specified. Usage: !autoloot [all/on/off]")
end)

test("a non-VIP is refused when AutoLoot is VIP only", function()
	values.vipSystem = true
	values.vipOnly = true
	player.vip = false
	say("all")
	assert(player.features.autoloot == nil)
	assert(#player.messages == 1 and player.messages[1].cancel)
	assert(player.messages[1].text == "You need to be VIP to use this command!")
end)

test("a VIP keeps using a VIP-only AutoLoot", function()
	values.vipSystem = true
	values.vipOnly = true
	player.vip = true
	values.minRarity = 3
	say("all")
	assert(player.features.autoloot == 2)
	assertMessage(ENABLED_ALL .. suffixes[3])
end)

print(string.format("AutoLoot command: %d passed, %d failed", passed, failed))
if failed > 0 then
	os.exit(1)
end
