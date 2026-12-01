local population = GlobalEvent("BotPopulationCensus")

function population.onThink()
	local census = Game.getBotPopulationCensus and Game.getBotPopulationCensus()
	if not census then
		logger.info("[BotPopulation] v2 unavailable")
		return true
	end
	logger.info(string.format(
		"[BotPopulation] v2 registered=%d active=%d awake=%d hibernated=%d materialized=%d humans=%d watched_bots=%d viewers=%d anchors=%d",
		census.registered, census.active, census.awake, census.hibernated, census.materialized,
		census.humans, census.watched_bots, census.viewers, census.anchors))
	return true
end

population:interval(18000)
population:register()
