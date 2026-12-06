-- Property: every STATIC NPC shop offer is economically sane -- the offered
-- clientId resolves in the item registry, prices are non-negative integers,
-- and a sold item never costs more than the same NPC buys it for (no
-- sell-back arbitrage). Offer itemName is display text only (the engine shop
-- takes the id from clientId; e.g. ahmet.lua sells "candelabrum" for id 2912
-- whose items.xml name is "lit candelabrum"), so names are not cross-checked.
-- Offer tables whose clientId is COMPUTED (clientId = tonumber(itemId) or a
-- bare variable, e.g. test_server.lua builds its offer list by parsing
-- items.xml at load time) are construction sites, not static offers, and are
-- out of static scope; only literal clientIds are checked.
--
-- Families: F-lua-content-npc-offer, F-content-quest-npc (shop slice).
-- The 2024 fixes (2401aed11, ff4c8cd26, 26820658c) were exactly price and
-- offer-table defects.
--
-- Run from the repository root: lua tests/lua/property_npc_shops.lua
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

-- registry: appearances.dat object ids (shared walker, object section exactly
-- as Items::loadFromProtobuf reads it) plus items.xml declarations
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

-- offers: one-line leaf tables containing clientId (nested braces excluded by
-- the character class, so %b{} containers are not matched). Only offers whose
-- clientId is a numeric literal are checked; computed clientIds are skipped
-- (see header), a non-literal non-computed expression fails.
local offers, computedOffers, shopFiles = 0, 0, 0
for _, file in ipairs(sortedLuaFiles("data-otservbr-global/npc")) do
	local source = readfile(file:gsub(root .. "/", "", 1))
	if source:find("clientId") then
		shopFiles = shopFiles + 1
		local relative = file:gsub(root .. "/", "", 1)
		for entry in source:gmatch("%{[^{}]*clientId[^{}]*%}") do
			local idText = entry:match("clientId%s*=%s*(-?%d+)")
			if not idText then
				if entry:match("clientId%s*=%s*tonumber%s*%(") or entry:match("clientId%s*=%s*[A-Za-z_][A-Za-z0-9_.]*%s*[,}]") then
					computedOffers = computedOffers + 1 -- runtime-computed, out of static scope
				else
					fail("shop offer with an unresolvable clientId expression in " .. relative ..
						" " .. entry:gsub("%s+", " "):sub(1, 80))
				end
			else
				offers = offers + 1
				local where = relative .. " offer " .. entry:gsub("%s+", " "):sub(1, 80)
				local id = tonumber(idText)
				if not id or id < 1 then
					fail("shop offer without positive clientId in " .. where)
				end
				if not itemIds[id] then
					fail("dangling shop clientId " .. idText .. " in " .. where ..
						" (not in appearances.dat nor items.xml)")
				end
				local buy = entry:match("buy%s*=%s*(-?%d+)")
				local sell = entry:match("sell%s*=%s*(-?%d+)")
				if buy and tonumber(buy) < 0 then
					fail("negative buy price " .. buy .. " in " .. where)
				end
				if sell and tonumber(sell) < 0 then
					fail("negative sell price " .. sell .. " in " .. where)
				end
				if buy and sell and tonumber(sell) > tonumber(buy) then
					fail("arbitrage offer: sell " .. sell .. " > buy " .. buy .. " in " .. where)
				end
			end
		end
	end
end

if shopFiles < 100 or offers < 1000 then
	fail("suspiciously small sweep: " .. shopFiles .. " shop files, " .. offers ..
		" offers -- walker is broken")
end

print(string.format(
	"property_npc_shops: OK (%d shop files, %d static offers checked, %d computed offers out of static scope: ids resolve, prices monotone)",
	shopFiles, offers, computedOffers))
