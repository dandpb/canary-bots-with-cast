-- Property: the quest catalog is a consistent lattice -- every catalog module
-- loads against the real Storage table, declares a string name and a numeric
-- startStorageId owned by exactly one quest, gives every mission a numeric
-- missionId (unique per quest) and a numeric storageId, and declares
-- monotone stage windows (startValue <= endValue).
--
-- Families: F-lua-content-quest-revision, F-quest-storage-contract.
--
-- KNOWN LIVE COUNTEREXAMPLE (allow-listed, machine-checked): mission 14 of
-- 031_tibia_tales.lua sets storageId to the Storage GROUP
-- Storage.Quest.U8_1.ToOutfoxAFoxQuest (a table); Quests.lua compares
-- mission.storageId == numeric storage keys, so that mission can never track.
-- Fixing the datapack makes the allow-list stale and this test fails until
-- the entry is removed.
--
-- Run from the repository root: lua tests/lua/property_quest_catalog.lua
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
-- the engine provides configKeys as a global (config.lua keys); catalog
-- module 051_the_way_of_the_monk.lua reads configKeys.MONK_QUEST_TOTAL_SHRINES
configKeys = {}

local catalogDir = root .. "/" .. "data-otservbr-global/lib/core/quests/catalog"
local files = {}
local pipe = io.popen("find " .. catalogDir .. " -name '*.lua' 2>/dev/null")
for line in pipe:lines() do
	files[#files + 1] = line
end
pipe:close()
table.sort(files)

local quests, missions = 0, 0
local allowlistedLive = 0
local startOwners = {}
local allowlistedMissionStorage = {
	-- [relative file] = { missionIndex -> reason }
	["data-otservbr-global/lib/core/quests/catalog/031_tibia_tales.lua"] = {
		[14] = "storageId is the Storage group Storage.Quest.U8_1.ToOutfoxAFoxQuest (a table), never equal to a numeric storage key",
	},
}

for _, file in ipairs(files) do
	local relative = file:gsub(root .. "/", "", 1)
	if not relative:find("init%.lua$") then
		local loaded, quest = pcall(dofile, file)
		if not loaded then
			fail("quest catalog module " .. relative .. " does not load against the real Storage table: " ..
				tostring(quest))
		end
		if type(quest) ~= "table" then
			fail("quest catalog module " .. relative .. " returned " .. type(quest) .. ", expected a table")
		end
		quests = quests + 1
		local questName = quest.name or relative
		if type(quest.name) ~= "string" or #quest.name == 0 then
			fail("quest " .. relative .. " declares name=" .. tostring(quest.name) .. " (string required)")
		end
		if type(quest.startStorageId) ~= "number" then
			fail("quest " .. relative .. " startStorageId is " .. tostring(quest.startStorageId) ..
				" (numeric storage key required)")
		end
		local previousOwner = startOwners[quest.startStorageId]
		if previousOwner then
			fail("duplicate quest startStorageId " .. quest.startStorageId .. " claimed by both " ..
				previousOwner .. " and " .. relative)
		end
		startOwners[quest.startStorageId] = relative
		local allow = allowlistedMissionStorage[relative]
		local missionIds = {}
		for index, mission in pairs(quest.missions or {}) do
			if type(mission) ~= "table" then
				fail("quest " .. relative .. " mission " .. tostring(index) .. " is " .. type(mission))
			end
			missions = missions + 1
			local label = "quest " .. relative .. " mission " .. tostring(index) .. " (" ..
				tostring(mission.name) .. ")"
			if type(mission.missionId) ~= "number" then
				fail(label .. " missionId is " .. tostring(mission.missionId) .. " (number required)")
			end
			if missionIds[mission.missionId] then
				fail(label .. " reuses missionId " .. mission.missionId .. " already used by mission " ..
					missionIds[mission.missionId])
			end
			missionIds[mission.missionId] = tostring(index)
			if type(mission.storageId) ~= "number" then
				if allow and allow[index] then
					allow[index] = nil -- counterexample consumed, still live
					allowlistedLive = allowlistedLive + 1
				else
					fail(label .. " storageId is " .. type(mission.storageId) .. "=" ..
						tostring(mission.storageId) .. " (numeric storage key required)")
				end
			end
			if type(mission.startValue) ~= "number" or type(mission.endValue) ~= "number" then
				fail(label .. " stage window is " .. tostring(mission.startValue) .. ".." ..
					tostring(mission.endValue) .. " (numbers required)")
			end
			if mission.startValue > mission.endValue then
				fail(label .. " stage window is inverted: startValue " .. mission.startValue ..
					" > endValue " .. mission.endValue)
			end
		end
		-- a stale allow-list entry means the datapack was fixed
		if allow then
			for index, reason in pairs(allow) do
				fail("stale allow-list entry: " .. relative .. " mission " .. index ..
					" now has a numeric storageId (" .. reason .. ") -- remove it from allowlistedMissionStorage")
			end
		end
	end
end

local allowlistedRemaining = allowlistedLive

if quests < 40 or missions < 100 then
	fail("suspiciously small sweep: " .. quests .. " quests, " .. missions .. " missions -- walker is broken")
end

print(string.format(
	"property_quest_catalog: OK (%d quests, %d missions; start storages owned once; mission ids unique; windows monotone; %d allow-listed counterexample(s) still live)",
	quests, missions, allowlistedRemaining))
