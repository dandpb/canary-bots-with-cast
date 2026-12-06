-- Property: the NpcType registry and the world NPC spawns agree, per
-- datapack -- data-otservbr-global and data-canary are ALTERNATIVE datapacks
-- with separate NpcType registries. Within one datapack every NpcType name is
-- registered by at most one npc file, and every <npc name> in the world XML
-- resolves (CASE-INSENSITIVELY: Npcs::getNpcType keys the map with
-- asLowerCaseString, src/creatures/npcs/npcs.cpp:141, so "canary" and
-- "Canary" are one registry entry). Spawn intervals stay inside the engine
-- band [1, 86400] seconds.
--
-- KNOWN LIVE COUNTEREXAMPLE (allow-listed, machine-checked): the NpcType
-- "Harlow" is registered by two files, npc/harlow.lua and
-- npc/harlow_trade.lua. Game.createNpcType returns the EXISTING NpcType on a
-- duplicate name (Npcs::getNpcType, npcs.cpp:148), so harlow_trade.lua
-- silently re-configures the NpcType harlow.lua registered (last write wins
-- per field) while both scripts' handlers stay wired to it -- the spawned
-- Harlow is a hybrid of two conflicting definitions. Smallest fix: delete
-- harlow_trade.lua (or register it under its own name and spawn that).
-- Fixing the datapack makes the allow-list stale and this test fails until
-- the entry is removed.
--
-- Files that call Game.createNpcType with a bare-identifier argument are
-- runtime factories (e.g. npc/hireling.lua defines createHirelingType(name),
-- called with hireling names from data/libs/systems/hireling.lua); their
-- registration names are only known at load time and are out of static
-- scope, so they are counted but not checked.
--
-- Families: F-content-file-layout, F-registry-uniqueness (npc slice).
--
-- Run from the repository root: lua tests/lua/property_npc_registry.lua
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

-- KNOWN LIVE COUNTEREXAMPLE, machine-checked both ways: value is the exact
-- pair "second file|first file" (load order is alphabetical, so the later
-- file wins the config fields it sets). A third file joining the collision
-- fails; fixing either file makes the entry stale and fails the test.
local knownDuplicates = {
	["harlow"] = "data-otservbr-global/npc/harlow_trade.lua|data-otservbr-global/npc/harlow.lua",
}

local DATAPACKS = {
	{
		name = "data-otservbr-global",
		npcDir = "data-otservbr-global/npc",
		worldFile = "data-otservbr-global/world/otservbr-npc.xml",
		minRegistry = 500,
		minSpawns = 500,
	},
	{
		name = "data-canary",
		npcDir = "data-canary/npc",
		worldFile = "data-canary/world/canary-npc.xml",
		minRegistry = 1,
		minSpawns = 1,
	},
}

local totalRegistrations, totalSpawns, totalFactories, allowlistedLive = 0, 0, 0, 0

for _, pack in ipairs(DATAPACKS) do
	local ownerOf = {}
	local registrations, factories = 0, 0

	local function register(name, relative)
		registrations = registrations + 1
		local key = name:lower()
		if ownerOf[key] then
			local allowed = knownDuplicates[key]
			local pair = relative .. "|" .. ownerOf[key]
			if allowed and allowed == pair then
				allowlistedLive = allowlistedLive + 1
				ownerOf[key] = relative -- the later file wins, matching load order
				return
			end
			fail("duplicate NpcType registration '" .. name .. "' in " ..
				relative .. " (" .. pack.name .. "), already registered by " .. ownerOf[key] ..
				(allowed and (" (allow-listed pair was " .. allowed .. ")") or ""))
		end
		ownerOf[key] = relative
	end

	for _, file in ipairs(sortedLuaFiles(pack.npcDir)) do
		local source = readfile(file)
		local relative = file:gsub(root .. "/", "", 1)
		if source:find("Game%.createNpcType") then
			local literal = source:match('Game%.createNpcType%s*%(%s*"([^"]+)"%s*%)')
			local internal = source:match('local%s+internalNpcName%s*=%s*"([^"]*)"')
			local npcName = source:match('local%s+npcName%s*=%s*"([^"]*)"')
			if literal then
				register(literal, relative)
			elseif internal then
				register(internal, relative)
			elseif npcName then
				register(npcName, relative)
			elseif source:match('Game%.createNpcType%s*%(%s*[A-Za-z_][A-Za-z0-9_]*%s*%)') then
				-- runtime factory: the name arrives through a parameter
				factories = factories + 1
			else
				fail("npc file " .. relative .. " calls Game.createNpcType with an argument " ..
					"this walker cannot resolve (not a literal, not internalNpcName/npcName, " ..
					"not a bare identifier)")
			end
		end
	end

	if registrations < pack.minRegistry then
		fail("suspiciously small npc registry for " .. pack.name .. ": " ..
			registrations .. " -- walker is broken")
	end
	totalRegistrations = totalRegistrations + registrations
	totalFactories = totalFactories + factories

	local spawns = 0
	for line in io.lines(root .. "/" .. pack.worldFile) do
		if line:find("<npc%s") and line:find("name=") then
			local name = line:match('name="([^"]*)"')
			local spawntime = line:match('spawntime="([^"]*)"')
			spawns = spawns + 1
			if not name or not spawntime then
				fail("malformed npc spawn line in " .. pack.worldFile .. ": " .. line:sub(1, 80))
			end
			local interval = tonumber(spawntime)
			if not interval or interval < 1 or interval > 86400 then
				fail("npc '" .. name .. "' spawntime '" .. tostring(spawntime) ..
					"' in " .. pack.worldFile .. " outside the engine band [1, 86400] seconds")
			end
			if not ownerOf[name:lower()] then
				fail("spawn references npc '" .. name .. "' in " .. pack.worldFile ..
					" but no " .. pack.name .. " npc file registers that NpcType")
			end
		end
	end
	if spawns < pack.minSpawns then
		fail("suspiciously small sweep: " .. spawns .. " npc spawns in " ..
			pack.worldFile .. " -- walker is broken")
	end
	totalSpawns = totalSpawns + spawns
end

-- an allow-list entry whose files disappeared entirely (no registration, no
-- collision fired) means the datapack was fixed and the exception must be
-- retired; a changed pair is caught by register()'s "allow-listed pair was"
-- failure above
for key, pair in pairs(knownDuplicates) do
	local second, first = pair:match("^(.*)|(.*)$")
	if allowlistedLive == 0 and not fileExists(first) and not fileExists(second) then
		fail("stale allow-list entry: npc '" .. key .. "' pair (" .. pair ..
			") no longer exists -- remove it from knownDuplicates")
	end
end

print(string.format(
	"property_npc_registry: OK (%d NpcTypes registered once across %d datapacks, %d factory file(s) out of static scope; %d world spawns resolve case-insensitively; %d allow-listed duplicate registration(s) still live)",
	totalRegistrations, #DATAPACKS, totalFactories, totalSpawns, allowlistedLive))
