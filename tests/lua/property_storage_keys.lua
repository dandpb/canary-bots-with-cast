-- Property: the Storage registry is injective -- every leaf is a number and
-- no two paths in the Storage table claim the same numeric key. Two features
-- sharing a storage id silently overwrite each other's quest progress; the
-- 2023 fix 01aeed1ff added a startup duplicate-key check for exactly this.
--
-- Families: F-lua-content-storage-key, F-quest-storage-keys (registry slice).
--
-- Run from the repository root: lua tests/lua/property_storage_keys.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

Storage = nil
local ok, loadError = pcall(dofile, root .. "/" .. "data-otservbr-global/lib/core/storages.lua")
if not ok or type(Storage) ~= "table" then
	fail("storages.lua did not define Storage as a table: " .. tostring(loadError))
end

local leaves, owners = 0, {}
local duplicates = {}

local function walk(table, path)
	for key, value in pairs(table) do
		local leafPath = path .. "." .. tostring(key)
		if type(value) == "table" then
			walk(value, leafPath)
		else
			leaves = leaves + 1
			if type(value) ~= "number" or value ~= math.floor(value) then
				fail("Storage leaf " .. leafPath .. " is " .. type(value) .. "=" ..
					tostring(value) .. " (storage keys must be integer numbers)")
			end
			local previous = owners[value]
			if previous then
				duplicates[value] = previous .. " AND " .. leafPath
			else
				owners[value] = leafPath
			end
		end
	end
end

walk(Storage, "Storage")

local duplicateCount = 0
for value, paths in pairs(duplicates) do
	duplicateCount = duplicateCount + 1
	fail("storage key " .. value .. " is claimed by both " .. paths)
end

-- the reserved engine bands (const.h): player-action storages must not leak
-- into the quest window either way; a value outside [100, 2^31-1] would
-- corrupt the database schema
for value, path in pairs(owners) do
	if value < 100 or value >= 2147483648 then
		fail("Storage leaf " .. path .. " = " .. value .. " outside the reserved registry range")
	end
end

if leaves < 1000 then
	fail("suspiciously small Storage table: " .. leaves .. " leaves -- loader is broken")
end

print(string.format(
	"property_storage_keys: OK (%d Storage leaves, all integer, all unique, all in range)",
	leaves))
