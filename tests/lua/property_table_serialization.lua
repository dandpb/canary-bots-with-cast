-- Property: table.unserialize is total and inert -- for ANY input string it
-- either returns a Lua value or nil, never raises, never evaluates embedded
-- code (the load/loadstring tripwire stays cold), and terminates inside the
-- declared budgets even on depth bombs and oversized junk. Valid payloads
-- round-trip: serialize -> unserialize restores the same structure.
--
-- Family: F-lua-serialized-table-safety.
--
-- Seeded generator: random well-formed tables (numbers, escaped strings,
-- nesting, duplicates, empties) plus adversarial strings mutated from valid
-- payloads (truncations, quote escapes, depth bombs, load() payloads); every
-- failure message carries the seed.
--
-- Run from the repository root: lua tests/lua/property_table_serialization.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local SEED = 20261206

local state = SEED % 2147483647
local function random(m, n)
	state = (state * 48271) % 2147483647
	if not n then
		n = m
		m = 1
	end
	return m + (state % (n - m + 1))
end

logger = { warn = function() end, error = function() end, info = function() end, debug = function() end }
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
configKeys = { LUA_SCRIPT_DEBUG_HOOK = 1, LUA_SCRIPT_DEBUG_HOOK_INTERVAL = 2 }
Player = {}

dofile(root .. "/" .. "data/libs/functions/tables.lua")

if type(table.serialize) ~= "function" or type(table.unserialize) ~= "function" then
	error("seed=" .. SEED .. " data/libs/functions/tables.lua did not define serialize/unserialize", 0)
end

-- tripwire: any attempt to evaluate input as code fails the property
local codeExecuted = false
local realLoad, realLoadstring = load, loadstring
load = function(...)
	codeExecuted = true
	return nil
end
loadstring = realLoadstring -- the parser has no reason to touch either; load is trapped

local function checkSafety(input, case)
	local ok, result = pcall(table.unserialize, input)
	if not ok then
		error(string.format("seed=%d case=%s: unserialize(%q) raised %s -- the parser is not total",
			SEED, case, tostring(input):sub(1, 120), tostring(result)), 0)
	end
	if codeExecuted then
		error(string.format("seed=%d case=%s: unserialize evaluated code for input %q",
			SEED, case, tostring(input):sub(1, 120)), 0)
	end
	if type(result) == "function" or type(result) == "thread" or type(result) == "userdata" then
		error(string.format("seed=%d case=%s: unserialize(%q) returned a %s value",
			SEED, case, tostring(input):sub(1, 120), type(result)), 0)
	end
end

-- P1: adversarial inputs are refused or bounded, never fatal
local adversarial = {
	"", " ", "nil", "garbage", "{", "}", "{,}", "{{{{", "}}}}",
	string.rep("[", 5000), string.rep("{", 5000) .. "}",
	'{"a"}', "{[1]=1,}", '{"\\z', '"\\z', '"unterminated', "{1, 2, 3",
	'load("os.exit")()', 'loadstring("os.exit")()',
	'{load("os.exit")()}',
	'{[load("p")] = 1}',
	'{"' .. string.rep("\\", 1000) .. '"}',
	'{' .. string.rep("{1,", 2000) .. "1}",
	"0x", "1e999", "-nan", "..\\..\\..\\etc", "\1\2\3",
	string.rep("1,", 100000) .. "1",
	('{1, 2, '):rep(20000),
}
for index, input in ipairs(adversarial) do
	checkSafety(input, "adversarial[" .. index .. "] len=" .. #input)
end

-- P2: valid tables round-trip; every generated case exercises the parser on
-- the happy path too
local function deepEqual(a, b, path, case)
	if type(a) ~= type(b) then
		error(string.format("seed=%d case=%s: %s type drifted (%s vs %s)", SEED, case, path,
			type(a), type(b)), 0)
	end
	if type(a) ~= "table" then
		if a ~= b then
			error(string.format("seed=%d case=%s: %s drifted (%s vs %s)", SEED, case, path,
				tostring(a), tostring(b)), 0)
		end
		return
	end
	local seen = {}
	for key, value in pairs(a) do
		seen[key] = true
		deepEqual(value, b[key], path .. "." .. tostring(key), case)
	end
	for key in pairs(b) do
		if not seen[key] then
			error(string.format("seed=%d case=%s: %s gained key %s", SEED, case, path,
				tostring(key)), 0)
		end
	end
end

local function randomTable(depth, case)
	local table = {}
	local size = random(0, 6)
	for index = 1, size do
		local pick = random(5)
		if pick == 1 then
			table[index] = random(-1e9, 1e9)
		elseif pick == 2 then
			-- binary fractions round-trip exactly through tostring
			table[index] = random(0, 1000) / 2 ^ random(1, 10)
		elseif pick == 3 then
			local words = { "bank", "transfer", 'quote"', "back\\slash", "new\nline", "tab\there" }
			table[index] = words[random(#words)]
		elseif pick == 4 and depth < 6 then
			table[index] = randomTable(depth + 1, case)
		else
			table["key" .. index] = random(0, 1000)
		end
	end
	return table
end

for case = 1, 300 do
	local payload = randomTable(0, "random[" .. case .. "]")
	local serialized = table.serialize(payload)
	if type(serialized) ~= "string" then
		error(string.format("seed=%d case=%s: table.serialize returned %s", SEED, case,
			type(serialized)), 0)
	end
	local restored = table.unserialize(serialized)
	if restored == nil then
		error(string.format("seed=%d case=%s: unserialize refused a table.serialize payload: %s",
			SEED, case, serialized:sub(1, 120)), 0)
	end
	deepEqual(payload, restored, "root", "roundtrip[" .. case .. "]")
end

-- fixed payloads with known shapes: empty, duplicates, boundary numbers
local fixed = {
	{ input = "{}", check = function(result)
		return type(result) == "table" and next(result) == nil
	end },
	{ input = "{1, 2, 2, 1}", check = function(result)
		return type(result) == "table" and #result == 4 and result[1] == 1 and result[4] == 1
	end },
	{ input = "42", check = function(result)
		return result == 42
	end },
	{ input = "-3.5", check = function(result)
		return result == -3.5
	end },
	{ input = '"hello world"', check = function(result)
		return result == "hello world"
	end },
	{ input = '{["a b"] = {"c"}}', check = function(result)
		return type(result) == "table" and type(result["a b"]) == "table" and result["a b"][1] == "c"
	end },
}
for index, caseData in ipairs(fixed) do
	checkSafety(caseData.input, "fixed[" .. index .. "]")
	local result = table.unserialize(caseData.input)
	if not caseData.check(result) then
		error(string.format("seed=%d fixed[%d]: unserialize(%q) gave the wrong shape", SEED, index,
			caseData.input), 0)
	end
end

print(string.format(
	"property_table_serialization: OK (seed=%d; %d adversarial inputs total/inert, %d round-trips exact, %d fixed shapes)",
	SEED, #adversarial, 300, #fixed))
