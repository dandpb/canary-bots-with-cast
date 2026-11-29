local errors, delivered = {}, {}
logger = {
	error = function(message) errors[#errors + 1] = message end,
}

local npc = {
	getId = function() return 10 end,
	getName = function() return "Karith" end,
	getPosition = function() return {} end,
	say = function(_, message) delivered[#delivered + 1] = message end,
}
Npc = setmetatable({}, {
	__call = function(_, id) if id == 10 then return npc end end
})

local player = {
	getId = function() return 20 end,
	getName = function() return "Tester" end,
	getLevel = function() return 30 end,
}
local online = true
Player = function(id) if online and id == 20 then return player end end
Blessings = {
	getBlessingCost = function() return 0 end,
	getPvpBlessingCost = function() return 0 end,
}
getFormattedWorldTime = function() return "12:00" end

local delayed
addEvent = function(callback, _, ...)
	delayed = { callback = callback, args = { ... } }
	return 1
end
stopEvent = function() end

dofile("data/npclib/npc.lua")
dofile("data/npclib/npc_system/npc_handler.lua")
local handler = setmetatable({
	eventSay = {},
	eventDelayedSay = {},
	talkDelayTimeForOutgoingMessages = 1,
	parseMessage = function(_, message) return message end,
}, { __index = NpcHandler })

handler:say("Welcome.", npc, player)
online = false
delayed.callback(unpack(delayed.args))
assert(#errors == 0, "A player leaving before a delayed NPC reply is not an error")
assert(#delivered == 0, "A departed player must not receive the delayed NPC reply")

online = true
handler:say("Welcome back.", npc, player)
delayed.callback(unpack(delayed.args))
assert(#delivered == 1 and delivered[1] == "Welcome back.", "An online player still receives the delayed NPC reply")
print("PASS: delayed NPC reply cancels for a departed player and still reaches an online player")
