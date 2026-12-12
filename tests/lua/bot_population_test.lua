local event, line
function GlobalEvent(name)
	assert(name == "BotPopulationCensus")
	event = {
		interval = function(_, delay) assert(delay == 18000) end,
		register = function() end,
	}
	return event
end
logger = { info = function(message) line = message end }
Game = {}
dofile("data/scripts/globalevents/bot_population.lua")

-- Both a legacy executable and a temporarily unavailable engine must be visible.
assert(event.onThink() and line == "[BotPopulation] v2 unavailable")
Game.getBotPopulationCensus = function() return nil end
line = nil
assert(event.onThink() and line == "[BotPopulation] v2 unavailable")

Game.getBotPopulationCensus = function()
	return { registered = 500, active = 495, awake = 4, hibernated = 491,
		materialized = 3, humans = 1, watched_bots = 1, viewers = 2, anchors = 3 }
end
assert(event.onThink())
assert(line == "[BotPopulation] v2 registered=500 active=495 awake=4 hibernated=491 materialized=3 humans=1 watched_bots=1 viewers=2 anchors=3")
print("PASS: population census handles missing and active engines")
