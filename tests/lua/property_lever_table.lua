-- Property: every LeverAction entry is wired correctly -- a lever action id
-- maps to an item id (number or the deliberate "no item" false) and an
-- itemPos that is a NON-EMPTY LIST of numeric positions with z inside the map
-- band [0, 15]: the loader walks 1..#itemPos, so a single position written
-- without the enclosing list is silently skipped and the lever never gets its
-- action id.
--
-- Families: F-boss-lever-contract (static slice), F-lua-content-lever-boss
-- (config-table slice).
--
-- KNOWN LIVE COUNTEREXAMPLES (allow-listed, machine-checked): entries 50160
-- and 57234 write itemPos as a single position; loadLuaMapAction's
-- `for i = 1, #value.itemPos` loop never runs for them. Fixing the datapack
-- makes the allow-list stale and this test fails until it is removed.
--
-- Run from the repository root: lua tests/lua/property_lever_table.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

Storage = nil
local ok, loadError = pcall(dofile, root .. "/" .. "data-otservbr-global/lib/core/storages.lua")
if not ok or type(Storage) ~= "table" then
	fail("storages.lua did not define Storage: " .. tostring(loadError))
end

LeverAction = nil
local leverOk, leverError = pcall(dofile, root .. "/" .. "data-otservbr-global/startup/tables/lever.lua")
if not leverOk or type(LeverAction) ~= "table" then
	fail("lever.lua did not define LeverAction: " .. tostring(leverError))
end

-- entries that ship itemPos as a single position (see header)
local knownSinglePosition = {
	[50160] = "itemPos written as one position, loadLuaMapAction's #itemPos loop skips it",
	[57234] = "itemPos written as one position, loadLuaMapAction's #itemPos loop skips it",
}

local entries, positions, allowlistedLive = 0, 0, 0
for actionId, entry in pairs(LeverAction) do
	entries = entries + 1
	local where = "LeverAction[" .. tostring(actionId) .. "]"
	if type(actionId) ~= "number" then
		fail(where .. " uses a non-numeric action id")
	end
	if type(entry) ~= "table" then
		fail(where .. " is " .. type(entry) .. ", expected a config table")
	end
	if type(entry.itemId) ~= "number" and entry.itemId ~= false then
		fail(where .. " itemId is " .. type(entry.itemId) .. "=" .. tostring(entry.itemId) ..
			" (number or false required)")
	end
	local itemPos = entry.itemPos
	if type(itemPos) == "table" and type(itemPos.x) == "number" then
		-- a single position: silently ignored by the #itemPos loader loop
		if knownSinglePosition[actionId] then
			knownSinglePosition[actionId] = nil
			allowlistedLive = allowlistedLive + 1
		else
			fail(where .. " writes itemPos as a single position instead of a list; " ..
				"the loader's 1..#itemPos walk never runs and the lever stays unwired")
		end
		itemPos = nil
	end
	if type(itemPos) ~= "table" or #itemPos == 0 then
		if itemPos ~= nil then
			fail(where .. " itemPos is empty (no tile would receive the action id)")
		end
	else
		for index, pos in ipairs(itemPos) do
			positions = positions + 1
			local label = where .. " itemPos[" .. index .. "]"
			if type(pos) ~= "table" or type(pos.x) ~= "number" or type(pos.y) ~= "number" or type(pos.z) ~= "number" then
				fail(label .. " is not a numeric {x, y, z} position")
			end
			if pos.z < 0 or pos.z > 15 then
				fail(label .. " z=" .. pos.z .. " outside the map z band [0, 15]")
			end
			if pos.x <= 0 or pos.y <= 0 then
				fail(label .. " has non-positive coordinates x=" .. pos.x .. " y=" .. pos.y)
			end
		end
	end
end

for actionId, reason in pairs(knownSinglePosition) do
	if LeverAction[actionId] then
		fail("stale allow-list entry: LeverAction[" .. actionId .. "] (" .. reason ..
			") still exists but was not matched -- inspect and remove it from knownSinglePosition")
	end
end

if entries < 20 or positions < 20 then
	fail("suspiciously small sweep: " .. entries .. " levers, " .. positions ..
		" positions -- loader is broken")
end

print(string.format(
	"property_lever_table: OK (%d lever entries, %d positions in band; %d allow-listed single-position counterexample(s) still live)",
	entries, positions, allowlistedLive))
