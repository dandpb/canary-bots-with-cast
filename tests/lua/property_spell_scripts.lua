-- Property: the spell registry is consistent -- every spell script in both
-- datapacks parses (loadfile), every declared spell:id / spell:name /
-- spell:words is unique inside its datapack (spells are looked up by words on
-- cast and by id on the client spell list; fix a6663d6aa was an id collision),
-- and ids stay clear of the uint16 protocol field.
--
-- Families: F-spell-structure (parse slice), F-registry-uniqueness (spell
-- slice).
--
-- KNOWN LIVE COUNTEREXAMPLES (allow-listed, machine-checked): spell ids 92
-- (enchant_staff / conjure_wand_of_darkness) and 174 (mud_attack /
-- magic_patch) are each declared twice in data/scripts/spells. Fixing the
-- datapack makes the allow-list stale and this test fails until it is
-- removed.
--
-- Run from the repository root: lua tests/lua/property_spell_scripts.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

local function readfile(path)
	local file = assert(io.open(path, "rb"))
	local data = file:read("*a")
	file:close()
	return data
end

-- duplicate spell ids already shipped on the branch (see header); value is
-- the sorted set of declaring files joined with " and "
local knownDuplicateIds = {
	["92"] = "data/scripts/spells/conjuring/conjure_wand_of_darkness.lua and data/scripts/spells/conjuring/enchant_staff.lua",
	["174"] = "data/scripts/spells/attack/mud_attack.lua and data/scripts/spells/healing/magic_patch.lua",
}

local idOwners = {} -- spellId -> { file, ... }

local function sweepDatapack(dir)
	local files = {}
	local pipe = io.popen("find " .. root .. "/" .. dir .. " -name '*.lua' 2>/dev/null")
	for line in pipe:lines() do
		files[#files + 1] = line
	end
	pipe:close()
	table.sort(files)

	local names, words = {}, {}
	local parsed = 0
	for _, file in ipairs(files) do
		local chunk, loadError = loadfile(file)
		if not chunk then
			fail("spell script " .. file:gsub(root .. "/", "", 1) .. " does not parse: " ..
				tostring(loadError))
		end
		parsed = parsed + 1
		local source = readfile(file)
		local relative = file:gsub(root .. "/", "", 1)
		for id in source:gmatch("spell:id%((%d+)%)") do
			if tonumber(id) > 65535 then
				fail("spell id " .. id .. " in " .. relative .. " overflows the uint16 client field")
			end
			local owners = idOwners[id]
			if not owners then
				owners = {}
				idOwners[id] = owners
			end
			owners[#owners + 1] = relative
		end
		for name in source:gmatch('spell:name%("([^"]*)"%)') do
			if name == "" then
				fail("empty spell:name in " .. relative)
			end
			if names[name] then
				fail("duplicate spell name '" .. name .. "' declared by both " ..
					names[name] .. " and " .. relative)
			end
			names[name] = relative
		end
		for wordSet in source:gmatch("spell:words%(([^)]*)%)") do
			for word in wordSet:gmatch('"([^"]*)"') do
				if word == "" then
					fail("empty spell:words string in " .. relative)
				end
				if words[word] then
					fail("duplicate spell words '" .. word .. "' declared by both " ..
						words[word] .. " and " .. relative)
				end
				words[word] = relative
			end
		end
	end
	return parsed
end

local totalParsed = 0
for _, dir in ipairs({ "data/scripts/spells", "data-canary/scripts/spells" }) do
	local parsed = sweepDatapack(dir)
	if parsed < 1 then
		fail("suspiciously small sweep in " .. dir .. ": " .. parsed .. " files -- walker is broken")
	end
	totalParsed = totalParsed + parsed
end

local idDeclarations, allowlistedLive = 0, 0
local livePairs = {}
for id, owners in pairs(idOwners) do
	idDeclarations = idDeclarations + #owners
	if #owners > 1 then
		local joined = table.concat(owners, " and ")
		local allowedPair = knownDuplicateIds[id]
		if allowedPair and allowedPair == joined then
			allowlistedLive = allowlistedLive + 1
			livePairs[id] = true
		else
			fail("duplicate spell id " .. id .. " declared by " .. joined ..
				(allowedPair and (" (allow-listed pair was " .. allowedPair .. ")") or ""))
		end
	end
end
for id, allowedPair in pairs(knownDuplicateIds) do
	if not livePairs[id] then
		fail("stale allow-list entry: spell id " .. id .. " collision (" .. allowedPair ..
			") no longer exists -- remove it from knownDuplicateIds")
	end
end

if totalParsed < 100 or idDeclarations < 100 then
	fail("suspiciously small sweep: " .. totalParsed .. " files, " .. idDeclarations ..
		" spell ids -- walker is broken")
end

print(string.format(
	"property_spell_scripts: OK (%d spell scripts parse; %d id declarations, names and words unique per datapack; %d allow-listed id collisions still live)",
	totalParsed, idDeclarations, allowlistedLive))
