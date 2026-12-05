-- Run from the repository root: lua tests/lua/bot_startup_test.lua
-- Exercise the real startup handler with a deterministic dispatcher and fake DB.
local scriptPath = arg[1] or "data/scripts/globalevents/bot_manager.lua"
local passed = 0
GAME_STATE_SHUTDOWN = 1
dofile("data-otservbr-global/lib/core/storages.lua")

local function check(condition, message)
	assert(condition, message)
end

local function startup(options)
	options = options or {}
	local state = { now = 0, events = {}, calls = {}, attempts = {}, queries = {}, syncQueries = {}, logs = {}, finalizers = {}, maxPending = 0 }
	local names = {}
	for i = 1, options.rows and #options.rows or options.pool or options.target or 1 do
		names[i] = options.rows and options.rows[i].name or "Bot " .. i
	end
	local current, playerLevelIndex = 1, 1
	local playerLevels = options.playerLevels or {}
	local startupEvent
	BOT_CONFIG = { TARGET_ONLINE = options.target or #names, BOT_ACCOUNT_ID = 65000, MASTER_DISABLE = options.masterDisable }
	BotPlayers = {}
	configKeys = { BOT_PERSONALITY_REROLL_ON_RESTART = "reroll", BOT_PLAYERS_SHOW_AS_ONLINE = "online", BOT_POPULATION_REFERENCE_BOTS = "references" }
	configManager = { getString = function() return options.references or "" end, getBoolean = function(key)
		return key == "online" and options.showOnline ~= false
	end }
	GlobalEvent = function(name)
		local event = { register = function() end, interval = function() end }
		if name == "BotStartup" then
			startupEvent = event
		end
		return event
	end
	Position = function(...) return { ... } end
	db = {
		query = function(query)
			state.syncQueries[#state.syncQueries + 1] = query
			return true
		end,
		storeQuery = function(query)
			if query:find("INNER JOIN `accounts`", 1, true) then
				state.playerLevelQuery = query
				local guidList = query:match("p%.`id` IN %(([%d,]+)%)$")
				if guidList then
					playerLevels = {}
					for guid in guidList:gmatch("%d+") do
						local level = (options.playerLevelsByGuid or {})[tonumber(guid)]
						if level then
							playerLevels[#playerLevels + 1] = level
						end
					end
				end
				return #playerLevels > 0 and 2 or nil
			end
			return #names > 0 and 1 or nil
		end,
		botAsyncQuery = function(query) state.queries[#state.queries + 1] = query end,
	}
	Result = {
		getNumber = function(result, field)
			if result == 2 then
				check(field == "level", "player reference query must provide a level")
				return playerLevels[playerLevelIndex]
			end
			return options.rows and options.rows[current][field] or current
		end,
		getString = function() return names[current] end,
		next = function(result)
			if result == 2 then
				playerLevelIndex = playerLevelIndex + 1
				return playerLevelIndex <= #playerLevels
			end
			current = current + 1
			return current <= #names
		end,
		free = function() end,
	}
	logger = {}
	for _, level in ipairs({ "info", "warn", "error" }) do
		logger[level] = function(message, ...)
			state.logs[#state.logs + 1] = { level = level, message = message, args = { ... } }
		end
	end
	addEvent = function(callback, delay)
		check(delay >= 100, "startup must respect the server's Lua timer minimum")
		state.events[#state.events + 1] = { callback = callback, delay = delay, due = state.now + delay }
		state.maxPending = math.max(state.maxPending, #state.events)
	end
	Game = {
		createTile = function() end,
		getGameState = function()
			return options.shutdownAfter and #state.calls >= options.shutdownAfter and GAME_STATE_SHUTDOWN or 0
		end,
		monotonicMs = function() return state.now end,
		loadBotPlayer = function(name)
			state.attempts[name] = (state.attempts[name] or 0) + 1
			local call = { name = name, start = state.now }
			state.calls[#state.calls + 1] = call
			state.now = state.now + (options.loadMs or 0)
			call.finish = state.now
			local failure = options.failures and options.failures[name]
			if failure == "throw" then
				error("load failed {with braces}")
			elseif failure and state.attempts[name] <= failure then
				return nil
			end
			local guid = tonumber(name:match("%d+"))
			for _, row in ipairs(options.rows or {}) do
				if row.name == name then guid = row.id; break end
			end
			return {
				getGuid = function() return guid end,
				setStorageValue = function(_, key, value)
					check(type(key) == "number" and type(value) == "number", "quest access must use real storage constants")
				end,
				registerEvent = function(_, event)
					check(event == "BotDeath", "loaded players must retain their death handler")
				end,
			}
		end,
	}
	dofile(scriptPath)
	check(startupEvent.onStartup() == true, "startup hook must succeed")
	state.initialPending = #state.events
	local executed = 0
	while #state.events > 0 do
		table.sort(state.events, function(a, b) return a.due < b.due end)
		local event = table.remove(state.events, 1)
		if event.delay == 2000 then
			-- Quest/access setup and persisted-state restoration are unchanged. Verify
			-- their entry point is scheduled once, only after every load is attempted.
			state.finalizers[#state.finalizers + 1] = { after = #state.calls, due = event.due }
		else
			local lag = options.dispatcherLag and options.dispatcherLag[executed + 1] or 0
			state.now = math.max(state.now, event.due) + lag
			event.callback()
		end
		executed = executed + 1
		check(executed < 10000, "startup retry loop did not terminate")
	end
	state.loaded = 0
	for _ in pairs(BotPlayers) do state.loaded = state.loaded + 1 end
	return state
end

local function test(name, run)
	run()
	passed = passed + 1
	print("ok " .. passed .. " - " .. name)
end

test("slow loads have one pending load and yield after completion", function()
	local s = startup({ target = 49, loadMs = 750 })
	check(s.initialPending == 1, "all loads were queued before the first one completed")
	check(s.maxPending <= 1, "startup accumulated a load backlog")
	for i = 2, #s.calls do
		local gap = s.calls[i].start - s.calls[i - 1].finish
		check(gap > 100 and gap <= 1000, "slow loads must get a bounded backoff")
	end
	check(s.loaded == 49, "not all bots loaded")
end)

test("997 fast loads finish in about 100 seconds of scheduler time", function()
	local s = startup({ target = 997 })
	check(s.loaded == 997 and #s.calls == 997, "population was lost or loaded twice")
	local batches = 0
	for _, log in ipairs(s.logs) do
		if log.message:find("[BOT_BATCH]", 1, true) then batches = batches + 1 end
	end
	check(batches == 20, "last partial batch was not reported")
	local elapsed = s.calls[#s.calls].finish
	check(elapsed <= 100000, string.format("healthy registration took %.1fs", elapsed / 1000))
	check(#s.finalizers == 1 and s.finalizers[1].after == 997, "finalization ran early or twice")
end)

test("dispatcher lag increases the delay and healthy callbacks lower it", function()
	local s = startup({ target = 8, dispatcherLag = { [2] = 200 } })
	local function gap(i)
		return s.calls[i].start - s.calls[i - 1].finish
	end
	check(gap(2) == 300, "test did not simulate a late callback")
	check(gap(3) > 100 and gap(3) <= 1000, "late callback did not slow the next load")
	check(gap(4) < gap(3) and gap(8) == 100, "healthy callbacks did not recover the normal pace")
	check(s.loaded == 8 and s.maxPending == 1, "startup lost bots or queued parallel loads under lag")
end)

test("transient nil load retries before advancing", function()
	local s = startup({ target = 2, failures = { ["Bot 1"] = 2 } })
	check(s.loaded == 2 and s.attempts["Bot 1"] == 3, "transient failure was not retried")
	check(s.calls[3].name == "Bot 1" and s.calls[4].name == "Bot 2", "loads overlapped retries")
	check(s.calls[2].start - s.calls[1].finish == 1000, "retry did not back off")
end)

test("permanent nil failure does not block the next bot", function()
	local s = startup({ target = 2, failures = { ["Bot 1"] = 100 } })
	check(s.attempts["Bot 1"] == 3 and s.attempts["Bot 2"] == 1, "retry bound was not respected")
	check(s.loaded == 1 and #s.finalizers == 1, "failed bot prevented completion")
end)

test("thrown load error is bounded and final failure still finalizes", function()
	local s = startup({ target = 2, failures = { ["Bot 2"] = "throw" } })
	check(s.loaded == 1 and s.attempts["Bot 2"] == 3, "thrown error escaped startup")
	check(#s.finalizers == 1 and s.finalizers[1].after == 4, "last failure lost finalization")
end)

test("hidden bots do not appear in players_online during batches", function()
	local s = startup({ target = 51, showOnline = false })
	for _, query in ipairs(s.queries) do
		check(not query:find("players_online", 1, true), "online visibility flag was ignored")
	end
end)

test("visible bots are published after the first batch", function()
	local s = startup({ target = 51 })
	local batchSyncs = 0
	for _, query in ipairs(s.queries) do
		if query:find("SELECT `player_id` FROM `bot_active_players`", 1, true) then batchSyncs = batchSyncs + 1 end
	end
	check(batchSyncs == 2, "batch population did not become visible")
end)

test("zero target and empty pool schedule no loads", function()
	for _, options in ipairs({ { target = 0, pool = 10 }, { pool = 0 } }) do
		local s = startup(options)
		check(#s.calls == 0 and #s.finalizers == 0, "empty startup scheduled work")
	end
end)

test("stratified selection remains unchanged", function()
	local s = startup({ target = 3, pool = 100 })
	check(s.calls[1].name == "Bot 1" and s.calls[2].name == "Bot 34" and s.calls[3].name == "Bot 67", "selection changed")
end)

test("nearest levels include every pilot and rank by live level then GUID", function()
	local rows = {
		{ id = 500, name = "Outlier", level = 5000 }, { id = 90, name = "Pilot 90", level = 90 },
		{ id = 13, name = "Pilot 13", level = 13 }, { id = 11, name = "Pilot 11", level = 11 },
		{ id = 91, name = "Near 91", level = 91 }, { id = 14, name = "Near 14", level = 14 },
		{ id = 89, name = "Near 89", level = 89 }, { id = 9, name = "Near 9", level = 9 },
	}
	local s = startup({ target = 5, rows = rows, references = " 90,13,11 " })
	local expected = { "Pilot 11", "Pilot 13", "Pilot 90", "Near 14", "Near 89" }
	check(#s.calls == 5, "target population changed")
	for i, name in ipairs(expected) do check(s.calls[i].name == name, "incorrect nearest population at " .. i) end
end)

test("100 nearest bots exclude the remaining high-level population", function()
	local rows = {}
	for i = 1, 997 do rows[i] = { id = i, name = "Bot " .. i, level = i <= 100 and (80 + i) or (5000 + i) } end
	rows[3].level, rows[4].level, rows[45].level = 11, 13, 90
	local s = startup({ target = 100, rows = rows, references = "45,4,3" })
	check(#s.calls == 100, "did not load exactly 100")
	local seen = {}
	for _, call in ipairs(s.calls) do
		local id = tonumber(call.name:match("%d+"))
		check(id <= 100 and not seen[id], "loaded a distant or duplicate bot")
		seen[id] = true
	end
	check(seen[3] and seen[4] and seen[45], "pilot was excluded")
end)

test("recent players set the level gap instead of filling every population slot", function()
	local rows = {
		{ id = 1, name = "Bot 11", level = 11 }, { id = 2, name = "Bot 42", level = 42 },
		{ id = 3, name = "Bot 43", level = 43 }, { id = 4, name = "Bot 27", level = 27 },
		{ id = 5, name = "Bot 500", level = 500 },
	}
	local s = startup({ target = 5, rows = rows, references = "players:15", playerLevels = { 8, 27 } })
	check(#s.calls == 3, "startup filled empty slots with out-of-range bots")
	local expected = { "Bot 27", "Bot 11", "Bot 42" }
	for i, name in ipairs(expected) do
		check(s.calls[i].name == name, "incorrect player-relative selection at " .. i)
	end
	local query = s.playerLevelQuery
	for _, filter in ipairs({ "p.`account_id` <> 65000", "p.`deletion` = 0", "p.`group_id` = 1", "a.`type` = 1",
		"p.`lastlogin` >= UNIX_TIMESTAMP() - 2592000" }) do
		check(query:find(filter, 1, true), "missing eligibility filter: " .. filter)
	end
end)

test("player matching respects the cap and reserves explicit bot references", function()
	local rows = {
		{ id = 1, name = "Bot 18", level = 18 }, { id = 2, name = "Bot 20", level = 20 },
		{ id = 3, name = "Bot 500", level = 500 },
	}
	local s = startup({ target = 2, rows = rows, references = "players:15,3", playerLevels = { 20 } })
	check(#s.calls == 2 and s.calls[1].name == "Bot 500" and s.calls[2].name == "Bot 20", "cap, priority, or level ordering changed")
end)

test("a selected human reference excludes bots that only match another player", function()
	local rows = {
		{ id = 1, name = "Bot 11", level = 11 }, { id = 2, name = "Bot 27", level = 27 },
		{ id = 3, name = "Bot 149", level = 149 },
	}
	local options = { target = 3, rows = rows, references = "players:15@70001,3",
		playerLevels = { 8, 27 }, playerLevelsByGuid = { [70001] = 27, [70002] = 8 } }
	local selected = startup(options)
	check(#selected.calls == 2 and selected.calls[1].name == "Bot 149" and selected.calls[2].name == "Bot 27",
		"selection included a bot that only matches the unselected human")
	options.references = "players:15@70003,3"
	local missing = startup(options)
	check(#missing.calls == 1 and missing.calls[1].name == "Bot 149", "selection substituted a different human reference")
end)

test("nearest player levels fill the 100-bot cap from a larger pool", function()
	local rows = {}
	for i = 1, 997 do rows[i] = { id = i, name = "Bot " .. i, level = i + 9 } end
	local s = startup({ target = 100, rows = rows, references = "players@70001",
		playerLevelsByGuid = { [70001] = 27 } })
	check(#s.calls == 100, "startup failed to fill the cap")
	local selected = {}
	for _, call in ipairs(s.calls) do
		local guid = tonumber(call.name:match("%d+"))
		check(not selected[guid] and guid <= 100, "startup loaded a duplicate or a more distant bot")
		selected[guid] = true
	end
	check(s.calls[1].name == "Bot 18" and s.calls[100].name == "Bot 100", "startup changed distance ordering")
end)

test("nearest player levels use the best match across multiple selected humans", function()
	local rows = {
		{ id = 1, name = "Bot 26", level = 26 }, { id = 2, name = "Bot 28", level = 28 },
		{ id = 3, name = "Bot 38", level = 38 }, { id = 4, name = "Bot 90", level = 90 },
		{ id = 5, name = "Bot 93", level = 93 }, { id = 6, name = "Bot 8", level = 8 },
	}
	local s = startup({ target = 4, rows = rows, references = "players@70001+70002",
		playerLevels = { 8, 27, 90 }, playerLevelsByGuid = { [70001] = 27, [70002] = 90, [70003] = 8 } })
	local expected = { "Bot 90", "Bot 26", "Bot 28", "Bot 93" }
	check(#s.calls == #expected, "startup did not fill the requested population")
	for i, name in ipairs(expected) do
		check(s.calls[i].name == name, "wrong bot at rank " .. i)
	end
end)

test("without recent players only explicit reference bots are loaded", function()
	local empty = startup({ target = 5, references = "players:15" })
	check(#empty.calls == 0, "an empty player cohort selected unrelated bots")
	for _, mode in ipairs({ "players:15", "players@70003" }) do
		local pinned = startup({ target = 5, references = mode .. ",4" })
		check(#pinned.calls == 1 and pinned.calls[1].name == "Bot 4", "an explicit reference was lost or unrelated bots loaded")
	end
end)

test("bad or missing references do not fall back to distant bots", function()
	for _, refs in ipairs({ "1,invalid", "9999", "players:0", "players:15,invalid", "players:15@0", "players:15@bad", "players@1++2", "players@1+" }) do
		local s = startup({ target = 5, pool = 10, references = refs })
		check(#s.calls == 0, "invalid reference configuration loaded bots")
	end
end)

test("a population too small for its references is rejected", function()
	local s = startup({ target = 2, pool = 10, references = "1,2,3" })
	check(#s.calls == 0, "population silently dropped a reference bot")
end)

test("duplicate references do not consume extra population slots", function()
	local s = startup({ target = 1, pool = 10, references = "4,4" })
	check(#s.calls == 1 and s.calls[1].name == "Bot 4", "duplicate references changed the selection")
end)

local function clearsCasts(s)
	for _, query in ipairs(s.syncQueries) do
		if query == "DELETE FROM `cast_broadcasters`" then
			return true
		end
	end
	return false
end

test("shutdown stops scheduled bot registration", function()
	local s = startup({ target = 4, shutdownAfter = 1 })
	check(#s.calls == 1, "startup registered bots while shutdown was pending")
	check(#s.finalizers == 0, "startup scheduled persisted-state restore during shutdown")
end)

test("stale casts are cleared at startup", function()
	local s = startup({ target = 1 })
	check(clearsCasts(s), "startup kept stale cast_broadcasters rows")
end)

test("stale casts are cleared at startup even with bots disabled", function()
	local s = startup({ target = 1, masterDisable = true })
	check(#s.calls == 0, "MASTER_DISABLE loaded bots")
	check(clearsCasts(s), "MASTER_DISABLE kept stale cast_broadcasters rows")
end)

print(passed .. " startup tests passed")
