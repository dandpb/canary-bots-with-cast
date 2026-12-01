-- In-server acceptance for a disposable native knight. See README.bot-progression.md.
local test = {}

-- Run after the startup migrations have saved offline characters, before activation.
function test.offlineSeedMarker(guid, expected)
	local player = assert(Game.getOfflinePlayer(guid))
	local inbox = assert(player:getSlotItem(CONST_SLOT_STORE_INBOX))
	assert(inbox:getCustomAttribute("canary-bot-loadout") == expected, "incorrect offline starter eligibility for " .. guid)
end

function test.seed(player)
	local bag = assert(player:getSlotItem(CONST_SLOT_BACKPACK))
	assert(bag:getId() == 2854 and bag:getSize() > 0, "starter backpack not stocked")
	assert(player:getSlotItem(CONST_SLOT_RING):getId() == 3099, "starter ring not active")
	assert(player:getSlotItem(CONST_SLOT_LEFT), "starter weapon missing")
end

function test.legacy(player, headId)
	for slot = CONST_SLOT_HEAD, CONST_SLOT_AMMO do
		local item = player:getSlotItem(slot)
		if slot == CONST_SLOT_HEAD and headId then
			assert(item and item:getId() == headId, "legacy helmet was replaced")
		else
			assert(not item, "legacy empty slot was filled: " .. slot)
		end
	end
end

local function record(item, path, rows)
	if not item then return end
	local charges = item:getAttribute(ITEM_ATTRIBUTE_CHARGES) or 0
	rows[#rows + 1] = table.concat({path, item:getId(), item:getCount(), charges}, ":")
	if item:isContainer() then
		for index = 0, item:getSize() - 1 do
			record(item:getItem(index), path .. "/" .. index, rows)
		end
	end
end

function test.signature(player)
	local rows = {}
	for slot = CONST_SLOT_HEAD, CONST_SLOT_AMMO do
		record(player:getSlotItem(slot), tostring(slot), rows)
	end
	return table.concat(rows, ",")
end

function test.prepare(player)
	test.seed(player)
	local bag = player:getSlotItem(CONST_SLOT_BACKPACK)
	local inner
	for i = 0, bag:getSize() - 1 do
		local child = bag:getItem(i)
		if child:isContainer() then inner = child; break end
	end
	assert(inner, "starter supplies missing")
	local item = player:getItemById(28540, true) or assert(bag:addItem(28540, 1))
	assert(item:moveTo(inner), "could not nest exercise item")
	item:setAttribute(ITEM_ATTRIBUTE_CHARGES, 137)
	assert(player:setSlotItem(CONST_SLOT_HEAD, 3355))
	player:getSlotItem(CONST_SLOT_ARMOR):setAttribute(ITEM_ATTRIBUTE_DESCRIPTION, "loadout witness")
	return test.signature(player)
end

function test.restored(player, expected)
	assert(player:getItemById(28540, true):getAttribute(ITEM_ATTRIBUTE_CHARGES) == 137)
	assert(player:getSlotItem(CONST_SLOT_HEAD):getId() == 3355)
	assert(player:getSlotItem(CONST_SLOT_ARMOR):getAttribute(ITEM_ATTRIBUTE_DESCRIPTION) == "loadout witness")
	assert(test.signature(player) == expected, "equipped or nested inventory changed")
end

local function reactivate(player)
	local name, guid = player:getName(), player:getGuid()
	assert(Game.botDeactivate(guid), "deactivation refused")
	assert(Game.botActivate(guid), "reactivation refused")
	assert(Game.botSetAIPaused(guid, true))
	return assert(Player(name))
end

function test.upgrade(player, legacy)
	assert(player:isBotPlayer() and player:getVocation():getBaseId() == 4)
	Game.botCommand("_global", "schedule off")
	Game.botCommand(player:getName(), "pin off")
	assert(player:setLevel(37))
	player = reactivate(player)
	local oldWeapon = assert(player:getSlotItem(CONST_SLOT_LEFT))
	assert(oldWeapon:getId() == 3284, "requires the standard level-37 knight loadout")
	if legacy then
		oldWeapon:removeCustomAttribute("canary-bot-issued-item")
	end
	local oldCount = player:getItemCount(3284)
	local armor = player:getSlotItem(CONST_SLOT_ARMOR)
	armor:setAttribute(ITEM_ATTRIBUTE_DESCRIPTION, "custom armor")
	assert(player:setLevel(38))
	player = reactivate(player)
	assert(player:getSlotItem(CONST_SLOT_LEFT):getId() == 13987, "catalog upgrade missing")
	assert(player:getItemCount(3284) == oldCount, "previous weapon lost or duplicated")
	assert(player:getSlotItem(CONST_SLOT_ARMOR):getAttribute(ITEM_ATTRIBUTE_DESCRIPTION) == "custom armor")
	local expected = test.signature(player)
	assert(test.signature(reactivate(player)) == expected, "repeated activation changed kit")
end

function test.imbuedUpgrade(player, legacy)
	assert(player:isBotPlayer() and player:getVocation():getBaseId() == 4)
	Game.botCommand("_global", "schedule off")
	Game.botCommand(player:getName(), "pin off")
	assert(player:setLevel(55))
	player = reactivate(player)
	local sword = assert(player:getSlotItem(CONST_SLOT_LEFT))
	assert(sword:getId() == 3281)
	local imbuement = sword:getImbuement()
	assert(type(imbuement) == "table" and imbuement.duration > 0, "requires an imbued giant sword")
	if legacy then sword:removeCustomAttribute("canary-bot-issued-item") end
	assert(player:setLevel(58))
	player = reactivate(player)
	assert(player:getSlotItem(CONST_SLOT_LEFT):getId() == 11657)
	local kept = assert(player:getItemById(3281, true)):getImbuement()
	assert(kept.id == imbuement.id and kept.duration == imbuement.duration, "stored imbuement changed")
end

function test.fullBackpackUpgrade(player)
	assert(player:isBotPlayer() and player:getVocation():getBaseId() == 4)
	Game.botCommand("_global", "schedule off")
	Game.botCommand(player:getName(), "pin off")
	assert(player:setLevel(37))
	player = reactivate(player)
	assert(player:getSlotItem(CONST_SLOT_LEFT):getId() == 3284)
	local fillerId = 3507 -- non-stackable, lightweight parcel label
	local function fill(container)
		for i = 0, container:getSize() - 1 do
			local child = container:getItem(i)
			if child:isContainer() then fill(child) end
		end
		for _ = container:getSize() + 1, container:getCapacity() do
			assert(container:addItem(fillerId, 1), "could not fill fixture container")
		end
		assert(container:getSize() == container:getCapacity())
	end
	local bag = assert(player:getSlotItem(CONST_SLOT_BACKPACK))
	assert(bag:getSize() < bag:getCapacity(), "fixture requires one removable top-level filler")
	fill(bag)
	local full = test.signature(player)
	local oldCount = player:getItemCount(3284)
	assert(player:setLevel(38))
	player = reactivate(player)
	assert(test.signature(player) == full, "full backpack should postpone the upgrade intact")
	bag = player:getSlotItem(CONST_SLOT_BACKPACK)
	for i = 0, bag:getSize() - 1 do
		local item = bag:getItem(i)
		if item:getId() == fillerId then assert(item:remove()); break end
	end
	assert(bag:getSize() + 1 == bag:getCapacity())
	player = reactivate(player)
	assert(player:getSlotItem(CONST_SLOT_LEFT):getId() == 13987, "upgrade did not retry")
	assert(player:getItemCount(3284) == oldCount and player:getItemCount(13987) == 1)
	local upgraded = test.signature(player)
	assert(test.signature(reactivate(player)) == upgraded, "upgrade duplicated on retry")
end

return test
