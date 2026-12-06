-- Property: the monster registry and the spawn tables agree, per datapack --
-- data-otservbr-global and data-canary are ALTERNATIVE datapacks, each loaded
-- by its own server, so each has its own MonsterType registry: within one
-- datapack every MonsterType name is registered at most once, and every spawn
-- reference (world XML and raid files) resolves to a registered MonsterType.
-- Resolution is CASE-INSENSITIVE: both the registration key
-- (Monsters::tryAddMonsterType) and the lookup (Monsters::getMonsterType, via
-- Monster::createMonster for spawns and raid events) are asLowerCaseString in
-- src/creatures/monsters/monsters.cpp. Spawn intervals stay inside the engine
-- band [1, 86400] seconds. In raid files the live spawn markup is <monster
-- name=...> children of <areaspawn> (AreaSpawnEvent::configureRaidEvent reads
-- them, raids.cpp:484) and <singlespawn name=...>; both are swept.
--
-- Families: F-lua-content-spawn, F-content-monster-attributes,
-- F-registry-uniqueness (monster slice), F-spawn-registration-contract.
--
-- Run from the repository root: lua tests/lua/property_monster_spawns.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

local function readfile(path)
	local file = assert(io.open(root .. "/" .. path, "rb"))
	local data = file:read("*a")
	file:close()
	return data
end

local function fileExists(path)
	local file = io.open(root .. "/" .. path, "rb")
	if file then
		file:close()
		return true
	end
	return false
end

local function sortedLuaFiles(dir)
	local files = {}
	local pipe = io.popen("find " .. root .. "/" .. dir .. " -name '*.lua' 2>/dev/null")
	for line in pipe:lines() do
		files[#files + 1] = line
	end
	pipe:close()
	table.sort(files)
	return files
end

-- one registry per datapack; keys are the lowercased registration names,
-- exactly the keys the engine's Monsters map uses
local DATAPACKS = {
	{
		name = "data-otservbr-global",
		monsterDir = "data-otservbr-global/monster",
		worldFile = "data-otservbr-global/world/otservbr-monster.xml",
		raidsDir = "data-otservbr-global/raids",
		minRegistry = 1000,
		minSpawns = 500,
		minRaidMonsters = 100,
	},
	{
		name = "data-canary",
		monsterDir = "data-canary/monster",
		worldFile = "data-canary/world/canary-monster.xml",
		raidsDir = "data-canary/raids",
		minRegistry = 50,
		minSpawns = 0, -- the canary world ships no monster spawns yet
		minRaidMonsters = 0,
	},
}

local totalRegistrations, totalSpawns, totalRaidMonsters, totalRaids = 0, 0, 0, 0

for _, pack in ipairs(DATAPACKS) do
	local ownerOf = {}
	local registrations = 0

	local function register(name, relative)
		registrations = registrations + 1
		local key = name:lower()
		if ownerOf[key] then
			fail("duplicate MonsterType registration '" .. name .. "' in " ..
				relative .. " (" .. pack.name .. "), already registered by " .. ownerOf[key])
		end
		ownerOf[key] = relative
	end

	for _, file in ipairs(sortedLuaFiles(pack.monsterDir)) do
		local source = readfile(file)
		local relative = file:gsub(root .. "/", "", 1)
		local literal = source:match('Game%.createMonsterType%s*%(%s*"([^"]+)"%s*%)')
		local internal = source:match('local%s+internalNpcName%s*=%s*"([^"]*)"')
		if source:find('Game%.createMonsterType%s*%(%s*internalNpcName%s*%)') and internal then
			register(internal, relative)
		elseif literal then
			register(literal, relative)
		end
	end

	if registrations < pack.minRegistry then
		fail("suspiciously small monster registry for " .. pack.name .. ": " ..
			registrations .. " -- walker is broken")
	end
	totalRegistrations = totalRegistrations + registrations

	-- world spawns resolve (case-insensitively) and keep the engine interval band
	local spawns = 0
	if fileExists(pack.worldFile) then
		for line in io.lines(root .. "/" .. pack.worldFile) do
			if line:find("<monster%s+name=") then
				local name = line:match('name="([^"]*)"')
				local spawntime = line:match('spawntime="([^"]*)"')
				spawns = spawns + 1
				if not name or not spawntime then
					fail("malformed spawn line in " .. pack.worldFile .. ": " .. line:sub(1, 80))
				end
				local interval = tonumber(spawntime)
				if not interval then
					fail("non-numeric spawntime '" .. spawntime .. "' for monster '" .. name ..
						"' in " .. pack.worldFile)
				end
				if interval < 1 or interval > 86400 then
					fail("spawntime " .. interval .. "s for monster '" .. name .. "' in " ..
						pack.worldFile .. " outside the engine band [1, 86400] seconds")
				end
				if not ownerOf[name:lower()] then
					fail("spawn references monster '" .. name .. "' in " .. pack.worldFile ..
						" but no " .. pack.name .. " monster file registers that MonsterType")
				end
			end
		end
	end
	if spawns < pack.minSpawns then
		fail("suspiciously small sweep in " .. pack.worldFile .. ": " .. spawns ..
			" spawns -- walker is broken")
	end
	totalSpawns = totalSpawns + spawns

	-- raid definitions: every raid file listed by raids.xml must exist, and
	-- every monster name it references resolves (case-insensitively)
	local raidsListed, raidMonsters = 0, 0
	local raidList = pack.raidsDir .. "/raids.xml"
	if fileExists(raidList) then
		for line in io.lines(root .. "/" .. raidList) do
			local file = line:match('file="([^"]+)"')
			if file then
				raidsListed = raidsListed + 1
				local path = pack.raidsDir .. "/" .. file
				local ok, contents = pcall(readfile, path)
				if not ok then
					fail(raidList .. " lists '" .. file .. "' but the raid file is missing")
				end
				for name in contents:gmatch('<monster%s+name="([^"]*)"') do
					raidMonsters = raidMonsters + 1
					if not ownerOf[name:lower()] then
						fail("raid " .. path .. " references monster '" .. name ..
							"' but no " .. pack.name .. " monster file registers that MonsterType")
					end
				end
				for name in contents:gmatch('<singlespawn%s+[^>]*name="([^"]*)"') do
					raidMonsters = raidMonsters + 1
					if not ownerOf[name:lower()] then
						fail("raid " .. path .. " singlespawn references monster '" .. name ..
							"' but no " .. pack.name .. " monster file registers that MonsterType")
					end
				end
			end
		end
	end
	if raidMonsters < pack.minRaidMonsters or raidsListed < 1 then
		fail("suspiciously small sweep in " .. pack.raidsDir .. ": " .. raidMonsters ..
			" raid monsters, " .. raidsListed .. " raids -- walker is broken")
	end
	totalRaids = totalRaids + raidsListed
	totalRaidMonsters = totalRaidMonsters + raidMonsters
end

print(string.format(
	"property_monster_spawns: OK (%d MonsterTypes registered once across %d datapacks; %d world spawns + %d raid monsters across %d raids all resolve case-insensitively; intervals in band)",
	totalRegistrations, #DATAPACKS, totalSpawns, totalRaidMonsters, totalRaids))
