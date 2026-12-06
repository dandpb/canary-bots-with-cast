-- Property: the gamestore catalog is complete and sellable -- every module
-- satisfies the loader contract init.lua enforces (a name, a rookgaard flag,
-- and offers or subclasses as tables), every item offer's itemtype resolves
-- in the item registry, every mount offer's id exists in mounts.xml, every
-- outfit offer's id exists in outfits.xml, and prices are non-negative
-- integers. parent_categories.lua is the structural module (parent category
-- records whose subclasses must name real offer catalogs), not an offer
-- catalog. Fixes 6f47dfa5d and 4e216a828 were exactly offers drifting from
-- the definitions they reference.
--
-- Family: F-store-offer-contract (catalog slice).
--
-- Run from the repository root: lua tests/lua/property_gamestore_offers.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local function fail(message)
	error("seed=none (deterministic sweep) " .. message, 0)
end

-- item registry: appearances.dat object ids (shared walker, object section
-- exactly as Items::loadFromProtobuf reads it) + items.xml declarations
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

-- mount and outfit registries
local mountIds = {}
for line in io.lines(root .. "/" .. "data/XML/mounts.xml") do
	local id = line:match('<mount%s+id="(%d+)"')
	if id then
		mountIds[tonumber(id)] = true
	end
end

local outfitLooktypes = {}
for line in io.lines(root .. "/" .. "data/XML/outfits.xml") do
	local looktype = line:match('looktype="(%d+)"')
	if looktype then
		outfitLooktypes[tonumber(looktype)] = true
	end
end

local mountCount = 0
for _ in pairs(mountIds) do
	mountCount = mountCount + 1
end
if mountCount == 0 then
	fail("mounts.xml parse yielded nothing -- walker is broken")
end
local looktypeCount = 0
for _ in pairs(outfitLooktypes) do
	looktypeCount = looktypeCount + 1
end
if looktypeCount == 0 then
	fail("outfits.xml parse yielded no looktypes -- walker is broken")
end

-- load the real GameStore enums and the catalog modules with minimal stubs
Player = setmetatable({}, {
	__index = function()
		return function()
			return nil
		end
	end,
})
GameStore = dofile(root .. "/" .. "data/libs/gamestore/constants.lua")
if type(GameStore.OfferTypes) ~= "table" then
	fail("data/libs/gamestore/constants.lua did not define GameStore.OfferTypes")
end
CORE_DIRECTORY = root .. "/data"
configKeys = {}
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
dofile(root .. "/" .. "data/libs/systems/hireling.lua")

-- KNOWN LIVE COUNTEREXAMPLE (allow-listed, machine-checked): the house parent
-- category lists subclass 'Hirelings Dresses' but the only hireling-dress
-- catalog declares its name as 'Hireling Dresses'
-- (house_hireling_dresses.lua), so that subclass entry names no catalog and
-- cannot group it in the store UI. Smallest fix: rename the subclass entry to
-- 'Hireling Dresses'. Fixing the datapack makes the allow-list stale and this
-- test fails until the entry is removed.
local knownSubclassMismatches = {
	["Hirelings Dresses"] = "data/modules/scripts/gamestore/catalog/parent_categories.lua lists subclass 'Hirelings Dresses' but no catalog module declares that name (house_hireling_dresses.lua declares 'Hireling Dresses')",
}

local catalogDir = root .. "/" .. "data/modules/scripts/gamestore/catalog"
local files = {}
local pipe = io.popen("find " .. catalogDir .. " -name '*.lua' 2>/dev/null")
for line in pipe:lines() do
	files[#files + 1] = line
end
pipe:close()
table.sort(files)

-- the structural module: parent categories whose subclasses name real
-- catalogs (init.lua loads it separately from the offer modules)
local parents = {}
local parentCount = 0
do
	local ok, parentsTable = pcall(dofile, catalogDir .. "/parent_categories.lua")
	if not ok or type(parentsTable) ~= "table" then
		fail("catalog module parent_categories.lua does not load: " .. tostring(parentsTable))
	end
	for key, category in pairs(parentsTable) do
		local label = "parent_categories." .. tostring(key)
		if type(category) ~= "table" then
			fail(label .. " is " .. type(category) .. ", expected a category table")
		end
		if type(category.name) ~= "string" or #category.name == 0 then
			fail(label .. " declares name=" .. tostring(category.name) .. " (string required)")
		end
		if category.rookgaard == nil then
			fail(label .. " does not declare the rookgaard flag")
		end
		if type(category.subclasses) ~= "table" or #category.subclasses == 0 then
			fail(label .. " subclasses is " .. tostring(category.subclasses) .. " (non-empty list required)")
		end
		parents[key] = category
		parentCount = parentCount + 1
	end
end

local categories, offers = 0, 0
local declaredCatalogNames = {}
local ITEM, STACKABLE, CHARGES, MOUNT, OUTFIT, OUTFIT_ADDON, ITEM_BED =
	GameStore.OfferTypes.OFFER_TYPE_ITEM,
	GameStore.OfferTypes.OFFER_TYPE_STACKABLE,
	GameStore.OfferTypes.OFFER_TYPE_CHARGES,
	GameStore.OfferTypes.OFFER_TYPE_MOUNT,
	GameStore.OfferTypes.OFFER_TYPE_OUTFIT,
	GameStore.OfferTypes.OFFER_TYPE_OUTFIT_ADDON,
	GameStore.OfferTypes.OFFER_TYPE_ITEM_BED

for _, file in ipairs(files) do
	local relative = file:gsub(root .. "/", "", 1)
	if not relative:find("init%.lua$") and not relative:find("parent_categories%.lua$") then
		local ok, category = pcall(dofile, file)
		if not ok then
			fail("catalog module " .. relative .. " does not load: " .. tostring(category))
		end
		if type(category) ~= "table" then
			fail("catalog module " .. relative .. " returned " .. type(category) .. ", expected a table")
		end
		-- the loader contract from catalog/init.lua (name must be truthy --
		-- premium_time.lua computes its name from a local -- and rookgaard
		-- must be set; offers or subclasses, tables when present)
		if not category.name then
			fail("catalog module " .. relative .. " declares no name")
		end
		if category.rookgaard == nil then
			fail("catalog module " .. relative .. " does not declare the rookgaard flag")
		end
		if category.offers == nil and category.subclasses == nil then
			fail("catalog module " .. relative .. " declares neither offers nor subclasses")
		end
		if category.offers ~= nil and type(category.offers) ~= "table" then
			fail("catalog module " .. relative .. " offers is " .. type(category.offers) ..
				" (table required)")
		end
		if type(category.name) == "string" then
			declaredCatalogNames[category.name] = relative
		end
		categories = categories + 1
		for index, offer in ipairs(category.offers or {}) do
			offers = offers + 1
			local label = relative .. " offer " .. index .. " (" .. tostring(offer.name) .. ")"
			if type(offer.price) ~= "number" or offer.price ~= math.floor(offer.price) or offer.price < 0 then
				fail(label .. " price is " .. tostring(offer.price) .. " (non-negative integer required)")
			end
			local kind = offer.type
			if kind == ITEM or kind == STACKABLE or kind == CHARGES then
				if not itemIds[offer.itemtype] then
					fail(label .. " itemtype " .. tostring(offer.itemtype) ..
						" resolves to no item (not in appearances.dat nor items.xml)")
				end
			elseif kind == MOUNT then
				if not mountIds[offer.id] then
					fail(label .. " mount id " .. tostring(offer.id) .. " is not declared in mounts.xml")
				end
			elseif kind == OUTFIT or kind == OUTFIT_ADDON then
				for _, sex in ipairs({ "female", "male" }) do
					local looktype = offer.sexId and offer.sexId[sex]
					if not looktype or not outfitLooktypes[looktype] then
						fail(label .. " " .. sex .. " looktype " .. tostring(looktype) ..
							" is not declared in outfits.xml")
					end
				end
			elseif kind == ITEM_BED then
				local bedItems = offer.itemtype
				if type(bedItems) == "table" then
					for _, bedItemId in ipairs(bedItems) do
						if not itemIds[bedItemId] then
							fail(label .. " bed itemtype " .. tostring(bedItemId) ..
								" resolves to no item (not in appearances.dat nor items.xml)")
						end
					end
				elseif not itemIds[bedItems] then
					fail(label .. " bed itemtype " .. tostring(bedItems) ..
						" resolves to no item (not in appearances.dat nor items.xml)")
				end
			end
		end
	end
end

-- every subclass named by a parent category must be a real catalog's name
-- (allow-listed mismatches stay visible and stale-check)
local allowlistedMismatchesLive = 0
local matchedMismatches = {}
for parentKey, parent in pairs(parents) do
	for _, subclass in ipairs(parent.subclasses) do
		if not declaredCatalogNames[subclass] then
			if knownSubclassMismatches[subclass] then
				allowlistedMismatchesLive = allowlistedMismatchesLive + 1
				matchedMismatches[subclass] = true
			else
				fail("parent_categories." .. tostring(parentKey) .. " lists subclass '" ..
					tostring(subclass) .. "' but no catalog module declares that name")
			end
		end
	end
end
for subclass, reason in pairs(knownSubclassMismatches) do
	if not matchedMismatches[subclass] then
		if declaredCatalogNames[subclass] then
			fail("stale allow-list entry: subclass '" .. subclass .. "' is now declared by " ..
				declaredCatalogNames[subclass] .. " -- remove it from knownSubclassMismatches")
		else
			fail("stale allow-list entry: subclass '" .. subclass .. "' (" .. reason ..
				") no longer appears in parent_categories.lua -- remove it from knownSubclassMismatches")
		end
	end
end

if categories < 15 or offers < 100 then
	fail("suspiciously small sweep: " .. categories .. " catalogs, " .. offers ..
		" offers -- walker is broken")
end

print(string.format(
	"property_gamestore_offers: OK (%d catalog modules + %d parent categories, %d offers: itemtypes/mounts/outfits all resolve, prices are non-negative integers; %d allow-listed subclass mismatch(es) still live)",
	categories, parentCount, offers, allowlistedMismatchesLive))
