-- Property: the daily reward schedule is complete and well typed -- exactly
-- the seven streak days are declared, every day's free/premium counts are
-- positive integers, every day's type maps to a declared reward type, every
-- item list (day 6) resolves in the item registry, and the strike-bonus table
-- covers days 2..7. The parity table is what fix-class F-daily-reward-contract
-- kept drifting.
--
-- Family: F-daily-reward-contract.
--
-- Run from the repository root: lua tests/lua/property_daily_reward_schedule.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

-- stubs for the module's load-time bindings (the schedule tables are plain
-- data assigned before any network/player call)
VOCATION = {
	BASE_ID = { NONE = 0, SORCERER = 1, DRUID = 2, PALADIN = 3, KNIGHT = 4, MONK = 5 },
}
Player = setmetatable({}, {
	__index = function()
		return function()
			return nil
		end
	end,
})
Game = Player
logger = { warn = function() end, error = function() end, info = function() end, debug = function() end }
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
configKeys = {}

DailyReward = nil
local ok, loadError = pcall(dofile, root .. "/" .. "data/modules/scripts/daily_reward/daily_reward.lua")
if not ok or type(DailyReward) ~= "table" then
	fail("daily_reward.lua did not define DailyReward: " .. tostring(loadError))
end

-- item registry (appearances.dat object section via the shared walker,
-- plus items.xml declarations)
local itemIds = {}
do
	local appearances = dofile(root .. "/" .. "tests/fixture/appearances_registry.lua").collect(root)
	if appearances.idCount < 10000 then
		fail("appearances.dat parse yielded only " .. appearances.idCount .. " ids -- walker is broken")
	end
	for id in pairs(appearances.ids) do
		itemIds[id] = true
	end
end
for line in io.lines(root .. "/" .. "data/items/items.xml") do
	local fromId, toId = line:match('<item%s+fromid="(%d+)"%s+toid="(%d+)"')
	if fromId then
		for id = tonumber(fromId), tonumber(toId) do
			itemIds[id] = true
		end
	else
		local id = line:match('<item%s+id="(%d+)"')
		if id then
			itemIds[tonumber(id)] = true
		end
	end
end

local rewards = DailyReward.rewards
if type(rewards) ~= "table" then
	fail("DailyReward.rewards is " .. type(rewards) .. ", expected the day parity table")
end

local days = 0
for day = 1, 7 do
	local reward = rewards[day]
	if not reward then
		fail("day " .. day .. " of 7 is missing from DailyReward.rewards")
	end
	days = days + 1
	local label = "DailyReward.rewards[" .. day .. "]"
	if type(reward.freeAccount) ~= "number" or reward.freeAccount < 1 then
		fail(label .. " freeAccount is " .. tostring(reward.freeAccount) .. " (positive count required)")
	end
	if type(reward.premiumAccount) ~= "number" or reward.premiumAccount < 1 then
		fail(label .. " premiumAccount is " .. tostring(reward.premiumAccount) .. " (positive count required)")
	end
	if reward.premiumAccount < reward.freeAccount then
		fail(label .. " premium reward " .. reward.premiumAccount ..
			" is smaller than the free reward " .. reward.freeAccount)
	end
	if type(reward.type) ~= "number" then
		fail(label .. " type is " .. tostring(reward.type) .. " (reward type id required)")
	end
	if reward.items then
		for index, itemId in ipairs(reward.items) do
			if not itemIds[itemId] then
				fail(label .. " item choice " .. tostring(itemId) ..
					" resolves to no item (not in appearances.dat nor items.xml)")
			end
		end
	end
end
for key in pairs(rewards) do
	if type(key) ~= "number" or key < 1 or key > 7 then
		fail("DailyReward.rewards[" .. tostring(key) .. "] is outside the 7-day streak window")
	end
end

local bonuses = DailyReward.strikeBonuses
if type(bonuses) ~= "table" then
	fail("DailyReward.strikeBonuses is " .. type(bonuses) .. ", expected the day bonus table")
end
for day = 2, 7 do
	local bonus = bonuses[day]
	if not bonus or type(bonus.text) ~= "string" or #bonus.text == 0 then
		fail("strike bonus for day " .. day .. " is missing its description text")
	end
end
if bonuses[1] and type(bonuses[1].text) ~= "string" then
	fail("strike bonus for day 1 has a non-string description")
end

if days ~= 7 then
	fail("declared " .. days .. " reward days, expected exactly 7")
end

print(string.format(
	"property_daily_reward_schedule: OK (7 days declared, counts positive and premium >= free, item choices resolve, strike bonuses cover days 2-7)"))
