-- Run from the repository root: lua tests/lua/bot_command_claim_test.lua
-- Exercise the real bot_commands consumer with an in-memory bot_commands table.
-- The db mock delivers callbacks like the real bindings (execute -> success
-- flag, store -> result handle or false) and replays queued jobs FIFO like the
-- single BotDatabaseTasks worker; clearing the queue models a server stop,
-- where applied writes persist but pending work and callbacks vanish.
local scriptPath = arg[1] or "data/scripts/globalevents/bot_manager.lua"
local passed = 0
GAME_STATE_SHUTDOWN = 1
BOT_CONFIG = { MANAGER_INTERVAL = 10000, BOT_ACCOUNT_ID = 65000 }

local function check(condition, message)
	assert(condition, message)
end

local consumers = {}

-- Loads the consumer script again, modelling another server process.
local function loadConsumer()
	GlobalEvent = function(name)
		local event = { register = function() end, interval = function() end }
		if name == "BotManager" then consumers[#consumers + 1] = event end
		return event
	end
	dofile(scriptPath)
end

local function fixture(commands)
	local f = { rows = {}, queue = {}, effects = {}, resultsApplied = 0, jobsRun = 0 }
	for _, row in ipairs(commands) do
		f.rows[row.id] = { id = row.id, bot_name = row.bot_name, command = row.command,
			processed = 0, result = nil, executed_at = nil }
	end

	local function applyUpdate(query)
		local id = tonumber(query:match("`id` = (%d+)"))
		local row = f.rows[id]
		assert(row, "update targeted unknown row " .. tostring(id))
		if query:find("SET `executed_at` =", 1, true) then
			-- Claim: only lands while the row is unprocessed (WHERE processed = 0).
			assert(query:find("AND `processed` = 0 AND `result` IS NULL", 1, true))
			if row.processed ~= 0 or row.result ~= nil then return true end
			row.executed_at = tonumber(query:match("`executed_at` = (%d+)"))
			row.result = query:match("`result` = '(.-)'")
			return true
		end
		-- Result record: only lands while the claim token is still in place.
		local reply = query:match("SET `processed` = 1, `result` = '(.-)' WHERE")
		local claim = query:match("AND `result` = '(.-)'$")
		if row.processed == 0 and row.result == claim then
			row.processed = 1
			row.result = reply
			f.resultsApplied = f.resultsApplied + 1
		end
		return true
	end

	local function runStore(query, callback)
		if query:find("WHERE `processed` = 0 AND `result` IS NULL ORDER BY", 1, true) then
			local pending = {}
			for _, row in pairs(f.rows) do
				assert(query:find("UUID() AS claim_id", 1, true))
				if row.processed == 0 and row.result == nil then
					pending[#pending + 1] = { id = row.id, command = row.command, bot_name = row.bot_name,
						claim_id = tostring(f.jobsRun) .. "-" .. row.id }
				end
			end
			table.sort(pending, function(a, b) return a.id < b.id end)
			return callback(#pending > 0 and { rows = pending, cursor = 1 } or false)
		end
		-- Claim confirm: read-back of the claimed row.
		local row = f.rows[tonumber(query:match("`id` = (%d+)"))]
		callback(row and { rows = { row }, cursor = 1 } or false)
	end

	function f.runJob(job)
		f.jobsRun = f.jobsRun + 1
		assert(f.jobsRun < 10000, "db queue did not settle")
		if job.store then
			runStore(job.query, job.callback)
		elseif job.callback then
			job.callback(applyUpdate(job.query))
		else
			applyUpdate(job.query)
		end
	end

	function f.flush()
		while #f.queue > 0 do f.runJob(table.remove(f.queue, 1)) end
	end

	-- Runs jobs until the given number of effects has fired, leaving whatever
	-- write follows the last effect pending in the queue.
	function f.flushUntilEffects(count)
		while #f.queue > 0 and #f.effects < count do f.runJob(table.remove(f.queue, 1)) end
	end

	function f.step(count)
		for _ = 1, count do
			if #f.queue == 0 then return end
			f.runJob(table.remove(f.queue, 1))
		end
	end

	db = {
		escapeString = function(text) return "'" .. text .. "'" end,
		botAsyncQuery = function(query, callback)
			f.queue[#f.queue + 1] = { query = query, callback = callback, store = false }
		end,
		botAsyncStoreQuery = function(query, callback)
			f.queue[#f.queue + 1] = { query = query, callback = callback, store = true }
		end,
	}
	Result = {
		getNumber = function(result, field) return result.rows[result.cursor][field] end,
		getString = function(result, field) return result.rows[result.cursor][field] end,
		next = function(result)
			result.cursor = result.cursor + 1
			return result.cursor <= #result.rows
		end,
		free = function() end,
	}
	Game = {
		getGameState = function() return 0 end,
		monotonicMs = function() return f.jobsRun end,
		botCommand = function(botName, cmd, source)
			f.effects[#f.effects + 1] = botName .. "/" .. cmd
			return "reply to " .. cmd
		end,
	}
	BotSystem = {
		parseDebugSpec = function() return nil end,
		executeReload = function()
			f.effects[#f.effects + 1] = "reload"
			return { message = "reloaded" }
		end,
	}
	BotStorages = { dump = function() return "storages dump" end }
	logger = { info = function() end, warn = function() end, error = function() end }
	return f
end

local failures = {}
local function test(name, run)
	local ok, err = pcall(run)
	if ok then
		passed = passed + 1
		print("ok " .. passed .. " - " .. name)
	else
		failures[#failures + 1] = name .. ": " .. tostring(err)
		print("not ok - " .. name)
	end
end

test("an uncontested poll claims, executes and records every command", function()
	local f = fixture({
		{ id = 4, bot_name = "Bot 4", command = "info" },
		{ id = 5, bot_name = "_global", command = "reload" },
	})
	loadConsumer()
	consumers[#consumers].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.flush()
	check(#f.effects == 2, "queue did not execute every command")
	local row = f.rows[4]
	check(row.processed == 1, "command was left unprocessed")
	check(row.executed_at ~= nil, "command lost its claim instant")
	check(row.result == "reply to info", "reply was not recorded")
	check(f.rows[5].result == "reloaded", "reload reply was not recorded")
	check(f.resultsApplied == 2, "a result was recorded more than once")
end)

test("two overlapping consumers execute and record each queued command exactly once", function()
	local f = fixture({
		{ id = 1, bot_name = "Bot 1", command = "info" },
		{ id = 2, bot_name = "Bot 2", command = "online" },
		{ id = 3, bot_name = "_global", command = "reload" },
	})
	loadConsumer()
	loadConsumer()
	-- Both consumers submit their poll to the shared FIFO worker before any job
	-- runs, so both SELECTs read the unprocessed rows (overlapping polls).
	consumers[1].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	consumers[2].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.step(2)
	check(#f.queue == 6, "fixture did not stage two overlapping claims per row")
	f.flush()
	table.sort(f.effects)
	check(table.concat(f.effects, ",") == "Bot 1/info,Bot 2/online,reload",
		"overlapping consumers did not execute each command exactly once")
	local replies = { [1] = "reply to info", [2] = "reply to online", [3] = "reloaded" }
	for id = 1, 3 do
		local row = f.rows[id]
		check(row.processed == 1, "row " .. id .. " was left unprocessed")
		check(row.executed_at ~= nil, "row " .. id .. " lost its claim instant")
		check(row.result == replies[id], "row " .. id .. " kept the wrong result: " .. tostring(row.result))
	end
	check(f.resultsApplied == 3, "a result was recorded more than once")
end)

test("a stop between the effect and the result record keeps the command executed", function()
	local f = fixture({ { id = 7, bot_name = "Bot 7", command = "info" } })
	loadConsumer()
	consumers[#consumers].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.flushUntilEffects(1)
	check(#f.effects == 1, "fixture did not execute the effect")
	check(f.rows[7].processed == 0, "readers saw the claim before the reply")
	check(#f.queue == 1 and f.queue[1].query:find("UPDATE", 1, true),
		"the result write was not the next pending job at the crash point")
	f.queue = {} -- server stops before the result is recorded
	loadConsumer()
	consumers[#consumers].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.flush()
	check(#f.effects == 1, "resume re-executed a command whose effect already ran")
	local row = f.rows[7]
	check(row.processed == 0, "crash exposed an incomplete result to readers")
	check(row.executed_at ~= nil, "executed command lost its claim instant")
end)

test("a stop between the claim and the effect is reported and never re-executed", function()
	local f = fixture({ { id = 9, bot_name = "Bot 9", command = "info" } })
	loadConsumer()
	consumers[#consumers].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.step(2) -- poll + claim landed, effect has not run
	check(#f.effects == 0, "effect ran before its claim was confirmed")
	check(f.rows[9].processed == 0, "claim was visible as a completed reply")
	check(#f.queue == 1 and f.queue[1].query:find("SELECT `result` FROM", 1, true),
		"the claim confirm was not the pending job at the crash point")
	f.queue = {} -- server stops before the effect
	loadConsumer()
	consumers[#consumers].onThink(BOT_CONFIG.MANAGER_INTERVAL)
	f.flush()
	check(#f.effects == 0, "a claimed-but-unfinished command was re-executed")
	local row = f.rows[9]
	check(row.processed == 0, "unfinished command appeared complete")
	check(row.executed_at ~= nil, "claimed row lost its claim instant")
	check(row.result ~= nil and row.result:find("^claim .+ %(no result%)$") ~= nil,
		"claimed row did not report its missing result: " .. tostring(row.result))
end)

check(#failures == 0, #failures .. " bot command claim test(s) failed: "
	.. table.concat(failures, " | "))
print(passed .. " bot command claim tests passed")
