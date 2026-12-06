-- Property: the god item/storage talkactions obey their parameter contracts
-- -- /i creates a charged item with a count inside [0, declaredCharges] (0 =
-- the engine's "full charges" sentinel) and refuses tiers outside [1, 10];
-- /getstorage answers every malformed parameter with a cancel message and
-- never dereferences a player storage for insufficient parameters.
--
-- Families: F-talkaction-input-validation, F-input-parameter-validation.
--
-- Seeded generator: charge bands around 0/1/max, tiers at the [1, 10]
-- boundaries plus random tiers; every failure message carries the seed.
--
-- Run from the repository root: lua tests/lua/property_create_item_talkaction.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local SEED = 20261206

local state = SEED % 2147483647
local function random(m, n)
	state = (state * 48271) % 2147483647
	return m + (state % (n - m + 1))
end

MESSAGE_LOOK = 1
MESSAGE_EVENT_ADVANCE = 15
MESSAGE_STATUS_CONSOLE_ORANGE = 13
logCommand = function() end
logger = { warn = function() end, error = function() end, info = function() end, debug = function() end }
configKeys = {}
configManager = {
	getNumber = function()
		return 0
	end,
	getBoolean = function()
		return false
	end,
	getString = function()
		return ""
	end,
}

-- Player must exist before functions.lua loads (it indexes Player at load
-- time). manage_storage needs it to be (a) callable as a constructor
-- (`Player(name)` at the call sites) and (b) indexable, so the file can
-- assign `function Player.getStorageValueTalkaction`. A table with __call
-- gives both (LuaJIT and Lua 5.1 both honor __call; setmetatable on a
-- function is an error in both).
local subjectRef
Player = setmetatable({}, {
	__call = function(_, name)
		if name == "Testee" then
			return subjectRef
		end
		return nil
	end,
	__index = function()
		return function()
			return nil
		end
	end,
})

dofile(root .. "/" .. "data/libs/functions/string.lua")
-- the real logCommand (functions.lua) writes to CORE_DIRECTORY/logs; the
-- directory does not exist in a bare checkout, so io.open fails and it
-- returns without writing
CORE_DIRECTORY = root .. "/" .. "data"
dofile(root .. "/" .. "data/libs/functions/functions.lua")

CONST_SLOT_BACKPACK = 3
CONST_SLOT_WHEREEVER = 255
CONST_ME_MAGIC_GREEN = 13

local createdItems = {}
local lastPlayer

local function makePlayer()
	local player = { messages = {} }
	function player:sendCancelMessage(message)
		table.insert(self.messages, message)
	end
	function player:sendTextMessage(_, message)
		table.insert(self.messages, message)
	end
	function player:getName()
		return "Testee"
	end
	function player:addItem(itemId, count)
		table.insert(createdItems, { id = itemId, count = count })
		return { decay = function() end }
	end
	function player:addItemEx(item)
		return item
	end
	function player:getSlotItem()
		return nil
	end
	function player:getPosition()
		return { sendMagicEffect = function() end }
	end
	function player:save() end
	return player
end

-- build the players the talkactions act on; both resolve methods through the
-- Player object where manage_storage installed its helpers
local storageTarget
lastPlayer = makePlayer()
setmetatable(lastPlayer, { __index = Player })
storageTarget = makePlayer()
setmetatable(storageTarget, { __index = Player })
subjectRef = storageTarget
storageTarget.storedReads = {}
function storageTarget:getStorageValue(key)
	table.insert(self.storedReads, key)
	return -1
end
function storageTarget:setStorageValue(key, value)
	self.lastWrite = { key, value }
end

local talkactions = {}
function TalkAction(words)
	local action = {}
	function action:separator() end
	function action:groupType() end
	function action:register()
		talkactions[words] = action
	end
	return action
end

Game = {
	createItem = function(itemId, count)
		return {
			getCapacity = function()
				return 20
			end,
			getSize = function()
				return 0
			end,
			addItem = function()
				return nil
			end,
		}
	end,
}

-- the item under test: magic wall rune, 50 declared charges
local testItemCharges = 50
ItemType = function(idOrName)
	return {
		getId = function()
			return 2293
		end,
		getCharges = function()
			return testItemCharges
		end,
		isStackable = function()
			return false
		end,
		isFluidContainer = function()
			return false
		end,
		getName = function()
			return "magic wall rune"
		end,
	}
end

local ok, loadError = pcall(dofile, root .. "/" .. "data/scripts/talkactions/god/create_item.lua")
if not ok then
	error("seed=" .. SEED .. " create_item.lua did not load: " .. tostring(loadError), 0)
end
local storageOk, storageError = pcall(dofile, root .. "/" .. "data/scripts/talkactions/god/manage_storage.lua")
if not storageOk then
	error("seed=" .. SEED .. " manage_storage.lua did not load: " .. tostring(storageError), 0)
end
if not talkactions["/i"] or not talkactions["/getstorage"] or not talkactions["/setstorage"] then
	error("seed=" .. SEED .. " talkactions missing: /i, /getstorage and /setstorage must register", 0)
end

-- P1: charged /i creation clamps the count into [0, declaredCharges]
local function checkCharged(countParam, case)
	createdItems = {}
	local param = "2293, " .. countParam
	local ran = pcall(talkactions["/i"].onSay, lastPlayer, "/i", param)
	if not ran then
		error(string.format("seed=%d case=%s: /i %q raised an error", SEED, case, param), 0)
	end
	if #createdItems ~= 1 then
		error(string.format("seed=%d case=%s: /i %q created %d items, expected one charged item",
			SEED, case, param, #createdItems), 0)
	end
	local count = createdItems[1].count
	if type(count) ~= "number" then
		error(string.format("seed=%d case=%s: /i %q created a %s count", SEED, case, param, type(count)), 0)
	end
	if count < 0 or count > testItemCharges then
		error(string.format("seed=%d case=%s: /i %q created %s charges, outside [0, %d]",
			SEED, case, param, tostring(count), testItemCharges), 0)
	end
end

for index, countParam in ipairs({ "0", "1", "-1", "49", "50", "51", "1000", "4294967296", "1e309", "2.5", "nan", "garbage" }) do
	checkCharged(countParam, "charges[" .. index .. "] count=" .. countParam)
end

-- P2: tiers outside [1, 10] are refused and create nothing
local function checkTier(tierParam, case)
	createdItems = {}
	lastPlayer.messages = {}
	local param = "2293, 1, " .. tierParam
	local ran = pcall(talkactions["/i"].onSay, lastPlayer, "/i", param)
	if not ran then
		error(string.format("seed=%d case=%s: /i %q raised an error", SEED, case, param), 0)
	end
	local refused = false
	for _, message in ipairs(lastPlayer.messages) do
		if message == "Invalid tier count." then
			refused = true
		end
	end
	local tier = tonumber(tierParam)
	if tier and (tier < 1 or tier > 10) then
		if not refused then
			error(string.format("seed=%d case=%s: tier %s accepted (only [1, 10] is valid)", SEED, case,
				tierParam), 0)
		end
		if #createdItems ~= 0 then
			error(string.format("seed=%d case=%s: refused tier %s still created %d item(s)", SEED, case,
				tierParam, #createdItems), 0)
		end
	elseif tier then
		if refused then
			error(string.format("seed=%d case=%s: valid tier %s refused", SEED, case, tierParam), 0)
		end
	end
end

for _, tier in ipairs({ "-1", "0", "1", "10", "11", "100" }) do
	checkTier(tier, "tier boundary " .. tier)
end
for case = 1, 100 do
	checkTier(tostring(random(-20, 120)), "tier random " .. case)
end

-- P3: /getstorage answers malformed parameters and only dereferences a
-- player for well-formed ones
local function checkGetStorage(param, case)
	lastPlayer.messages = {}
	storageTarget.storedReads = {}
	local ran, runtimeError = pcall(talkactions["/getstorage"].onSay, lastPlayer, "/getstorage", param)
	if not ran then
		error(string.format("seed=%d case=%s: /getstorage %q raised %s", SEED, case, param,
			tostring(runtimeError)), 0)
	end
	if #lastPlayer.messages == 0 then
		error(string.format("seed=%d case=%s: /getstorage %q answered nothing", SEED, case, param), 0)
	end
	local malformed = param == "" or not param:find(",")
	if malformed and #storageTarget.storedReads > 0 then
		error(string.format("seed=%d case=%s: insufficient parameters %q still read storage %s",
			SEED, case, param, tostring(storageTarget.storedReads[1])), 0)
	end
end

for index, param in ipairs({ "", "god", "god, ", ",", "   ", "god,,", "Testee" }) do
	checkGetStorage(param, "malformed[" .. index .. "] " .. string.format("%q", param))
end
checkGetStorage("Testee, 10001", "well-formed numeric key")
checkGetStorage("Testee, wheel.scroll.abridged", "well-formed name key")

print(string.format(
	"property_create_item_talkaction: OK (seed=%d; charged counts clamped, tiers gated to [1,10] with %d cases, /getstorage sanitizes %d malformed params)",
	SEED, 106, 9))
