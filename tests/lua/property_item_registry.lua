-- Property: every item id the datapack references by number resolves in the
-- item registry (appearances.dat object ids + items.xml declarations), every
-- loot/corpse/shop numeric reference is a positive in-range integer, and the
-- registry itself is sane.
--
-- Families: F-lua-content-item-identity, F-content-wrong-reference,
-- F-data-item-id-conversion.
--
-- Run from the repository root: lua tests/lua/property_item_registry.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function readfile(path)
	local file = assert(io.open(root .. "/" .. path, "rb"))
	local data = file:read("*a")
	file:close()
	return data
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

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

-- ---------------------------------------------------------------------------
-- Registry: appearance object ids (shared walker, parsed from the object
-- section exactly as Items::loadFromProtobuf reads it) plus items.xml
-- declarations (id= and fromid..toid).
-- ---------------------------------------------------------------------------
local itemIds = {}

local function addItemId(id)
	if type(id) ~= "number" or id ~= math.floor(id) or id < 1 or id > 65535 then
		fail("registry id out of uint16 range: " .. tostring(id))
	end
	itemIds[id] = true
end

local appearanceCount = 0
do
	local appearances = dofile(root .. "/" .. "tests/fixture/appearances_registry.lua").collect(root)
	if appearances.idCount < 10000 then
		fail("appearances.dat parse yielded only " .. appearances.idCount .. " object ids; parser is broken")
	end
	for id in pairs(appearances.ids) do
		addItemId(id)
		appearanceCount = appearanceCount + 1
	end
end

local itemCount = 0
for line in io.lines(root .. "/" .. "data/items/items.xml") do
	local fromId, toId = line:match('<item%s+fromid="(%d+)"%s+toid="(%d+)"')
	if fromId then
		fromId, toId = tonumber(fromId), tonumber(toId)
		if not fromId or not toId or fromId > toId then
			fail("items.xml range entry with inverted bounds: fromid=" .. tostring(fromId) .. " toid=" .. tostring(toId))
		end
		for id = fromId, toId do
			addItemId(id)
		end
		itemCount = itemCount + (toId - fromId) + 1
	else
		local id = line:match('<item%s+id="(%d+)"')
		if id then
			addItemId(tonumber(id))
			itemCount = itemCount + 1
		end
	end
end
if itemCount < 1000 then
	fail("items.xml parse yielded only " .. itemCount .. " items; parser is broken")
end

local function itemIdExists(id)
	return itemIds[id] or false
end

-- ---------------------------------------------------------------------------
-- Every numeric item reference in the datapack resolves.
-- ---------------------------------------------------------------------------
local checks = 0

local function extractLootBlock(source, key)
	local start = source:find(key .. "%s*=%s*{")
	if not start then
		return nil
	end
	local open = source:find("{", start)
	local depth, i = 0, open
	while i <= #source do
		local c = source:sub(i, i)
		if c == "{" then
			depth = depth + 1
		elseif c == "}" then
			depth = depth - 1
			if depth == 0 then
				return source:sub(open, i)
			end
		end
		i = i + 1
	end
	return nil
end

local function checkReferencedId(id, where)
	checks = checks + 1
	if not id then
		fail("non-numeric item reference at " .. where)
	end
	if id <= 0 then
		fail("non-positive item id " .. id .. " at " .. where)
	end
	if not itemIdExists(id) then
		fail("dangling item id " .. id .. " at " .. where .. " (not in appearances.dat nor items.xml)")
	end
end

for _, dir in ipairs({ "data-otservbr-global/monster", "data-canary/monster" }) do
	for _, file in ipairs(sortedLuaFiles(dir)) do
		local source = readfile(file:gsub(root .. "/", "", 1))
		local loot = extractLootBlock(source, "monster%.loot")
		if loot then
			local relative = file:gsub(root .. "/", "", 1)
			for entry in loot:gsub("^{", ""):gsub("}$", ""):gmatch("%b{}") do
				local id = entry:match("id%s*=%s*(%-?%d+)")
				if id then
					checkReferencedId(tonumber(id), relative .. " loot entry " .. entry:sub(1, 60))
				end
			end
		end
		local corpse = source:match("monster%.corpse%s*=%s*(%d+)")
		if corpse and tonumber(corpse) > 0 then
			checkReferencedId(tonumber(corpse), file:gsub(root .. "/", "", 1) .. " monster.corpse")
		end
	end
end

for _, file in ipairs(sortedLuaFiles("data-otservbr-global/npc")) do
	local source = readfile(file:gsub(root .. "/", "", 1))
	local relative = file:gsub(root .. "/", "", 1)
	for id in source:gmatch("clientId%s*=%s*(%d+)") do
		checkReferencedId(tonumber(id), relative .. " shop clientId")
	end
end

print(string.format(
	"property_item_registry: OK (%d registry ids from %d appearances + %d items.xml entries; %d referenced ids all resolve)",
	appearanceCount + itemCount, appearanceCount, itemCount, checks))
