local internalNpcName = "Ambassador Manop"
local npcType = Game.createNpcType(internalNpcName)
local npcConfig = {}

npcConfig.name = internalNpcName
npcConfig.description = internalNpcName

npcConfig.health = 100
npcConfig.maxHealth = npcConfig.health
npcConfig.walkInterval = 2000
npcConfig.walkRadius = 2

npcConfig.outfit = {
	lookType = 1816,
	lookHead = 40,
	lookBody = 9,
	lookLegs = 63,
	lookFeet = 63,
	lookAddons = 1,
}

npcConfig.flags = {
	floorchange = false,
	profession = "sailor",
}
npcConfig.speechBubble = SPEECHBUBBLE_SAILOR

npcConfig.voices = {
	interval = 15000,
	chance = 50,
	{
		text = "Harmony. Enlightenment. Power.",
	},
}

local function addMainItems(player)
	local firstItems = {
		slots = {
			[CONST_SLOT_NECKLACE] = Game.createItem(50195),
			[CONST_SLOT_LEFT] = Game.createItem(50171),
			[CONST_SLOT_ARMOR] = Game.createItem(50257),
			[CONST_SLOT_LEGS] = Game.createItem(3559),
			[CONST_SLOT_FEET] = Game.createItem(3552),
		},
	}
	for slot, item in pairs(firstItems.slots) do
		local ret = player:addItemEx(item, false, slot)
		if ret ~= RETURNVALUE_NOERROR then
			player:addItemEx(item, false, INDEX_WHEREEVER, 0)
		end
	end
end

local keywordHandler = KeywordHandler:new()
local npcHandler = NpcHandler:new(keywordHandler)

npcType.onThink = function(npc, interval)
	npcHandler:onThink(npc, interval)
end

npcType.onAppear = function(npc, creature)
	npcHandler:onAppear(npc, creature)
end

npcType.onDisappear = function(npc, creature)
	npcHandler:onDisappear(npc, creature)
end

npcType.onMove = function(npc, creature, fromPosition, toPosition)
	npcHandler:onMove(npc, creature, fromPosition, toPosition)
end

npcType.onSay = function(npc, creature, type, message)
	npcHandler:onSay(npc, creature, type, message)
end

npcType.onCloseChannel = function(npc, creature)
	npcHandler:onCloseChannel(npc, creature)
end

-- Basic keywords
keywordHandler:addKeyword({ "three-fold path" }, StdModule.say, {
	npcHandler = npcHandler,
	text = "Let me know if you are still looking for answers, {seeker}.",
})

keywordHandler:addKeyword({ "pilgrimage" }, StdModule.say, {
	npcHandler = npcHandler,
	text = "The pilgrimage is the sacred {Three-Fold Path} every monk must go. Are you familiar with the {Merudri} ways of the {monks}?",
})

keywordHandler:addKeyword({ "blue valley" }, StdModule.say, {
	npcHandler = npcHandler,
	text = "The Blue Valley is our ancestral home and heart of the {Merudri} culture, or what is left of it. Our ancestors from the Valley have long been separated from the true home of the Merudri.",
})

keywordHandler:addKeyword({ "serenity" }, StdModule.say, {
	npcHandler = npcHandler,
	text = "Harmony, enlightenment and power are the keys and control is the door to true serenity.",
})

keywordHandler:addKeyword({ "monks" }, StdModule.say, {
	npcHandler = npcHandler,
	text = {
		"The warrior monk combines harmony of the soul, enlightenment of the mind and the power of the body. Honing all these skills with focus and following the Merudri ways with dedication will allow a monk to reach true {serenity} of their spirit. ...",
		"A warrior monk is a weapon in itself, trained, dynamic and deadly. Make no mistake, we are using our skills to preserve, defend and protect our legacy. Violence is a means to a terrible end and we'll refrain from using it unless the utmost necessity. ...",
		"Given a monk has to utilise such measures, however, direct opposition will be eradicated.",
	},
})

keywordHandler:addKeyword({ "merudri" }, StdModule.say, {
	npcHandler = npcHandler,
	text = "We are Merudri, warrior monks. Honing {serenity}, preserving our legacy, defending the {Blue Valley} and beyond.",
})

local function creatureSayCallback(npc, creature, type, message)
	local player = Player(creature)
	local playerId = player:getId()

	if not npcHandler:checkInteraction(npc, creature) then
		return false
	end

	local quest = Storage.Quest.U14_15.TheWayOfTheMonk
	local isMonk = player:getVocation():getBaseId() == VOCATION.BASE_ID.MONK
	local hasQuestLine = player:getStorageValue(quest.QuestLine) > 0
	local hasAtLeastOneShrine = player:getStorageValue(quest.DawnportFirstShrine) > 0 or player:getStorageValue(quest.DawnportSecondShrine) > 0 or player:getStorageValue(quest.DawnportThirdShrine) > 0 or player:getStorageValue(quest.DawnportFourthShrine) > 0
	local hasLeftDawnport = player:getStorageValue(Storage.Dawnport.Mainland) > 0
	local topic = npcHandler:getTopic(playerId)

	if MsgContains(message, "invitation") and topic == 0 then
		if not isMonk then
			npcHandler:say("Try the monk vocation at the monk pedestal in the outpost and then return to me.", npc, creature)
		elseif hasQuestLine then
			npcHandler:say("We have already spoken about the Three-Fold Path, {seeker}.", npc, creature)
		else
			npcHandler:say("Your path has led you to an ambassador of the {Merudri}. I am Manop and will do my best to explain to you our {purpose}, legacy and your role in it. Shall I continue?", npc, creature)
			npcHandler:setTopic(playerId, 1)
		end
	elseif MsgContains(message, "yes") and isMonk then
		if topic == 1 and not hasQuestLine then
			npcHandler:say("Use any one of the four Merudri shrines on Dawnport. Once you are at least level 8, return and say {seeker} to continue the Three-Fold Path.", npc, creature)
			npcHandler:setTopic(playerId, 0)
			player:setStorageValue(quest.QuestLine, 1)
			player:setStorageValue(quest.Missions.TreeFoldPath, 1)
			for _, shrine in ipairs({ quest.DawnportFirstShrine, quest.DawnportSecondShrine, quest.DawnportThirdShrine, quest.DawnportFourthShrine }) do
				if player:getStorageValue(shrine) < 0 then
					player:setStorageValue(shrine, 0)
				end
			end
		elseif topic == 2 then
			npcHandler:setTopic(playerId, 0)
			if not hasQuestLine or not hasAtLeastOneShrine or hasLeftDawnport or player:getLevel() < 8 then
				npcHandler:say("Tell me what you seek again and we can see if you are ready.", npc, creature)
				return true
			end

			local town = Town(TOWNS_LIST.THAIS)
			if not town or not player:teleportTo(Position(33614, 31494, 7)) then
				npcHandler:say("I cannot send you to the Blue Valley right now, {seeker}. Please try again.", npc, creature)
				return true
			end

			removeMainlandSmugglingItems(player)
			player:setTown(town)
			addMainItems(player)
			player:getPosition():sendMagicEffect(CONST_ME_TELEPORT)
			player:setStorageValue(Storage.Dawnport.Mainland, 1)
			player:setStorageValue(quest.Missions.TreeFoldPath, 2)
			if player:getStorageValue(quest.ShrinesCount) < 1 then
				player:setStorageValue(quest.ShrinesCount, 1)
			end
			npcHandler:say("You are now a pilgrim on the Three-Fold Path. Welcome to the Blue Valley, seeker. ...", npc, creature)
		end
	elseif MsgContains(message, "seeker") and topic == 0 and isMonk then
		if hasLeftDawnport then
			npcHandler:say("You have already left Dawnport, {seeker}.", npc, creature)
		elseif not hasQuestLine then
			npcHandler:say("Let us begin with my {invitation}, seeker.", npc, creature)
		elseif player:getLevel() < 8 then
			npcHandler:say("Congratulations, you are one step closer to becoming a true warrior monk. Once you have reached level 8, talk to me again and we will see if you are ready to join us on our pilgrimage.", npc, creature)
		elseif not hasAtLeastOneShrine then
			npcHandler:say("If you want to join our pilgrimage and take on the Three-Fold Path, you should visit at least one of our shrines here in the area. When you are experienced enough, return to me.", npc, creature)
		else
			npcHandler:say("You have taken your first step on the Three-Fold Path. I can send you to our temple in the Blue Valley as a monk. This will end your stay on Dawnport. Are you ready to leave? Say {yes} to accept.", npc, creature)
			npcHandler:setTopic(playerId, 2)
		end
	end
	return true
end

local function greetCallback(npc, creature)
	local player = Player(creature)
	local playerId = player:getId()
	npcHandler:setMessage(MESSAGE_GREET, "I welcome you, traveller of fate's unsearchable roads. On behalf of the Merudri, let this be an {invitation} from a humble guide along the way of enlightenment.")
	return true
end

npcHandler:setCallback(CALLBACK_GREET, greetCallback)

npcHandler:setMessage(MESSAGE_FAREWELL, "Safe passage, traveller.")
npcHandler:setMessage(MESSAGE_WALKAWAY, "Harmony. Enlightenment. Power.")

npcHandler:setCallback(CALLBACK_MESSAGE_DEFAULT, creatureSayCallback)

npcHandler:addModule(FocusModule:new(), npcConfig.name, true, true, true)

-- npcType registering the npcConfig table
npcType:register(npcConfig)
