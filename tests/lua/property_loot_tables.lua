-- Property: every LIVE monster loot entry is well formed by the engine's own
-- conventions -- a name that resolves to a declared item (case-insensitive;
-- the Item::items nameToItems index holds appearances.dat names plus items.xml
-- overrides, see Items::loadFromProtobuf and Items::parseItemNode) or an id
-- that resolves in the item registry, a non-negative integer chance, and a
-- maxCount >= 1 when present. Commented-out entries are dead code and are
-- stripped before scanning. Exact duplicate entries are NOT checked: 68
-- monsters in both datapacks ship duplicate gold-coin entries as deliberate
-- double-chance rolls, so the rule is a convention, not an invariant
-- (documented as uncovered in docs/spikes/delusional-prompts/properties-lua.md).
--
-- Family: F-lua-content-loot. The 2024 fixes (419ce43b5, 84ec236d1) were all
-- dangling names/ids or out-of-band chances; this sweeps every monster file.
--
-- Run from the repository root: lua tests/lua/property_loot_tables.lua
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

-- shared appearances.dat walker (object section only, exactly what the
-- engine's Items::loadFromProtobuf indexes)
local appearances = dofile(root .. "/" .. "tests/fixture/appearances_registry.lua").collect(root)
if appearances.idCount < 10000 or appearances.nameCount < 1000 then
	fail("appearances.dat parse yielded only " .. appearances.idCount .. " ids / " ..
		appearances.nameCount .. " names -- walker is broken")
end
local appearanceNameCount = appearances.nameCount

-- item registry and name index exactly as the engine builds them:
-- appearances.dat object ids/names (loadFromProtobuf) plus items.xml
-- declarations and name overrides (parseItemNode)
local itemIds = {}
for id in pairs(appearances.ids) do
	itemIds[id] = true
end
local declaredNames = {}
for lowerName in pairs(appearances.names) do
	declaredNames[lowerName] = true
end
for line in io.lines(root .. "/" .. "data/items/items.xml") do
	local fromId, toId, name = line:match('<item%s+fromid="(%d+)"%s+toid="(%d+)"[^>]*name="([^"]*)"')
	if fromId then
		for id = tonumber(fromId), tonumber(toId) do
			itemIds[id] = true
		end
		declaredNames[name:lower()] = true
	else
		local id, plainName = line:match('<item%s+id="(%d+)"[^>]*name="([^"]*)"')
		if id then
			itemIds[tonumber(id)] = true
			declaredNames[plainName:lower()] = true
		end
	end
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

local function extractLootBlock(source)
	local start = source:find("monster%.loot%s*=%s*{")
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

local monsters, entries, namedResolved = 0, 0, 0
for _, dir in ipairs({ "data-otservbr-global/monster", "data-canary/monster" }) do
	for _, file in ipairs(sortedLuaFiles(dir)) do
		-- strip comments first: a commented-out entry is dead code, not loot
		local source = readfile(file:gsub(root .. "/", "", 1))
		source = source:gsub("%-%-%[%[.-%]%]", "")
		source = source:gsub("%-%-[^\n]*", "")
		local loot = extractLootBlock(source)
		if loot then
			monsters = monsters + 1
			local relative = file:gsub(root .. "/", "", 1)
			for entry in loot:gsub("^{", ""):gsub("}$", ""):gmatch("%b{}") do
				local id = entry:match("id%s*=%s*(%-?%d+)")
				local name = entry:match('name%s*=%s*"([^"]*)"')
				if not id and not name then
					-- nested childLoot braces are handled by %b{}; anything
					-- without id and name is not a loot entry
				else
					entries = entries + 1
					local where = relative .. " loot entry {" .. (name or "id " .. id) .. ", chance = " ..
						(entry:match("chance%s*=%s*(-?[%d%.]+)") or "?") .. "}"
					if name then
						local resolved = declaredNames[name:lower()]
						if id and itemIds[tonumber(id)] then
							resolved = true -- id form takes precedence, name is cosmetic
						end
						if not resolved then
							fail("loot name '" .. name .. "' in " .. relative ..
								" resolves to no items.xml name (case-insensitive)")
						end
						namedResolved = namedResolved + 1
					elseif id then
						local idNum = tonumber(id)
						if not itemIds[idNum] then
							fail("dangling loot id " .. id .. " in " .. relative ..
								" (not in appearances.dat nor items.xml)")
						end
					end
					local chanceText = entry:match("chance%s*=%s*(-?[%d%.]+)")
					if not chanceText then
						fail("loot entry without numeric chance in " .. where)
					end
					local chance = tonumber(chanceText)
					if chance ~= math.floor(chance) then
						fail("fractional loot chance " .. chanceText .. " in " .. where ..
							" (LootBlock.chance is uint32; a fraction silently truncates)")
					end
					if chance < 0 then
						fail("negative loot chance " .. chanceText .. " in " .. where ..
							" (negative wraps to a huge uint32 and drops always)")
					end
					local maxCount = entry:match("maxCount%s*=%s*(%-?%d+)")
					if maxCount and tonumber(maxCount) < 1 then
						fail("loot maxCount " .. maxCount .. " < 1 in " .. where)
					end
				end
			end
		end
	end
end

if monsters < 100 or entries < 1000 then
	fail("suspiciously small sweep: " .. monsters .. " loot tables, " .. entries ..
		" entries -- walker is broken")
end

print(string.format(
	"property_loot_tables: OK (%d loot tables, %d entries, %d name-resolved against %d appearance names, all chances in band)",
	monsters, entries, namedResolved, appearanceNameCount))
