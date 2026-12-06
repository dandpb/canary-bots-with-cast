-- Property: a bank command performs its monetary operation exactly once iff
-- the amount parses to an integer in the engine's money band (0, 2^32), and
-- the amount forwarded equals the parsed input. Invalid amounts never reach
-- the Bank. "all" is an explicitly supported amount for !deposit only (the
-- script's own special case; !withdraw and !transfer reject it like any
-- nonnumeric text, the same behavior test_bank_command_amounts.lua pins).
--
-- Family: F-money-input-validation (datapack slice; the talkaction gate is
-- isValidMoney + integer check; fixes 4a253721e, 6fde2592d, ce7e97738 kept
-- re-breaking the count/charge side of this contract).
--
-- Seeded generator: fixed boundary corpus (zero, one, max, one past max,
-- negatives, fractions, exponentials, whitespace, hex) plus random integer
-- and mutated-integer amounts; every failure message carries the seed.
--
-- Run from the repository root: lua tests/lua/property_bank_amounts.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local SEED = 20261206

dofile(root .. "/" .. "data/libs/functions/string.lua")
Player = {}
configKeys = {}
configManager = {
	getNumber = function()
		return 0
	end,
	getBoolean = function()
		return false
	end,
}
dofile(root .. "/" .. "data/libs/functions/functions.lua")

MESSAGE_LOOK = 1
local actions = {}
function TalkAction(words)
	local action = {}
	function action:separator() end
	function action:groupType() end
	function action:register()
		actions[words] = self
	end
	return action
end

local calls = {}
local bankAccepts = true
local player = { money = 1234, messages = {} }
function player:sendTextMessage(_, message)
	table.insert(self.messages, message)
end
function player:getMoney()
	return self.money
end
function player:transferMoneyTo(name, amount)
	table.insert(calls, { operation = "transfer", name = name, amount = amount })
	return bankAccepts, false
end

Bank = {}
for _, operation in ipairs({ "deposit", "withdraw" }) do
	Bank[operation] = function(p, amount)
		table.insert(calls, { operation = operation, amount = amount })
		return bankAccepts
	end
end
function Bank.balance()
	return 500
end
Game = {}
function Game.getNormalizedPlayerName(name)
	return name == "Receiver" and "Receiver" or nil
end

dofile(root .. "/" .. "data/scripts/talkactions/player/bank.lua")

for _, command in ipairs({ "!balance", "!deposit", "!withdraw", "!transfer" }) do
	if not actions[command] then
		error("seed=" .. SEED .. " bank.lua did not register " .. command, 0)
	end
end

-- the engine money predicate, restated from functions.lua isValidMoney plus
-- the talkaction's own integer check
local function oracle(param)
	local amount = tonumber(param)
	if not amount or amount ~= math.floor(amount) then
		return false, nil
	end
	if not (amount > 0 and amount < 4294967296) then
		return false, nil
	end
	return true, amount
end

local function invoke(command, param)
	player.messages = {}
	calls = {}
	bankAccepts = true
	local action = actions[command]
	return action.onSay(player, command, param)
end

-- check one amount (the part after the recipient for !transfer)
local function check(command, amountParam, case)
	local scriptParam, valid, amount
	if command == "!transfer" then
		scriptParam = "Receiver, " .. amountParam
		-- the script parses the second comma field
		local secondField = scriptParam:match("^.-,%s*([^,]*)")
		valid, amount = oracle(secondField)
	else
		scriptParam = amountParam
		if command == "!deposit" and amountParam == "all" then
			valid, amount = true, player.money
		else
			valid, amount = oracle(amountParam)
		end
	end
	calls = {}
	player.messages = {}
	bankAccepts = true
	local ok, runtimeError = pcall(invoke, command, scriptParam)
	if not ok then
		error(string.format("seed=%d case=%s: %s(%q) raised %s", SEED, case, command, scriptParam,
			tostring(runtimeError)), 0)
	end
	if valid then
		if #calls ~= 1 then
			error(string.format("seed=%d case=%s: valid amount %q performed %d bank operations, expected 1",
				SEED, case, amountParam, #calls), 0)
		end
		if calls[1].amount ~= amount then
			error(string.format("seed=%d case=%s: %s(%q) forwarded amount %s, expected %s",
				SEED, case, command, scriptParam, tostring(calls[1].amount), tostring(amount)), 0)
		end
		local text = player.messages[1] or ""
		if text:find("Invalid amount", 1, true) then
			error(string.format("seed=%d case=%s: valid amount %q rejected: %s",
				SEED, case, amountParam, text), 0)
		end
	else
		if #calls ~= 0 then
			error(string.format("seed=%d case=%s: invalid amount %q reached the bank %d time(s)",
				SEED, case, amountParam, #calls), 0)
		end
		local text = player.messages[1] or ""
		if not text:find("Invalid amount", 1, true) then
			error(string.format("seed=%d case=%s: invalid amount %q answered %q, expected 'Invalid amount.'",
				SEED, case, amountParam, text), 0)
		end
	end
end

local boundaries = {
	"", "all", "invalid", "0", "-0", "1", "-1", "1.5", "-1.5", " 7 ", "7 ", " 7",
	"4294967295", "4294967296", "4294967297", "2147483648", "1e309", "-1e309", "nan",
	"0x10", "007", "1/2", "1,5", "true", "all all", "9223372036854775807",
}
local boundaryCases = 0
for _, command in ipairs({ "!deposit", "!withdraw", "!transfer" }) do
	for index, param in ipairs(boundaries) do
		check(command, param, "boundary[" .. index .. "] " .. param)
		boundaryCases = boundaryCases + 1
	end
end

-- transfer with an unknown recipient must not move money for a valid amount
do
	local ok = invoke("!transfer", "Unknown, 10")
	if not ok or #calls ~= 0 then
		error("seed=" .. SEED .. " transfer to an unknown player reached the bank " ..
			#calls .. " time(s)", 0)
	end
end

-- random sweep: integers inside and outside the band, and digit mutations
local state = SEED % 2147483647
local function random(m, n)
	if not n then
		n = m
		m = 1
	end
	state = (state * 48271) % 2147483647
	return m + (state % (n - m + 1))
end
local randomCases = 0
for case = 1, 600 do
	local param
	local pick = random(4)
	if pick == 1 then
		param = tostring(random(1, 999999))
	elseif pick == 2 then
		param = tostring(random(4294967290, 4294967400))
	elseif pick == 3 then
		param = "-" .. tostring(random(0, 500))
	else
		local base = tostring(random(1, 999999))
		local at = random(#base)
		param = base:sub(1, at) .. (".5x-"):sub(random(4), random(4)) .. base:sub(at + 1)
	end
	for _, command in ipairs({ "!deposit", "!withdraw", "!transfer" }) do
		check(command, param, "random[" .. case .. "] " .. param)
		randomCases = randomCases + 1
	end
end

print(string.format(
	"property_bank_amounts: OK (seed=%d, %d boundary + %d generated cases; amounts gated by (0, 2^32) integers, values forwarded verbatim)",
	SEED, boundaryCases, randomCases))
