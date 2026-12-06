-- Property: MsgContains matches a keyword exactly when the message contains
-- it as a whole word -- delimited at both ends by non-word characters or the
-- message edges -- and never as a prefix/suffix/embedded fragment of a larger
-- word. This is the word-boundary contract introduced after the bank-transfer
-- regression (fixes 566c6aa9c, a15993050): "deposito" must not trigger the
-- "deposit" topic.
--
-- Families: F-npc-dialogue-state, F-npc-dialog-state (matcher slice).
--
-- Seeded generator: fixed boundary corpus (zero-width, prefix, suffix,
-- embedded, punctuation, multi-space, exact) plus random word pairs built
-- from a word list; every failure message carries the seed.
--
-- Run from the repository root: lua tests/lua/property_npc_word_boundary.lua
-- Optional first argument: repository root (default ".").

local root = arg and arg[1] or "."

local SEED = 20261206

logger = { error = function() end, warn = function() end, info = function() end }
Npc = setmetatable({}, { __call = function()
	return nil
end })
TALKTYPE_PRIVATE_NP = 0
addEvent = function() end
TAG_PLAYERNAME = 1
TAG_TIME = 2
TAG_BLESSCOST = 3
TAG_PVPBLESSCOST = 4
Blessings = {
	getBlessingCost = function()
		return 0
	end,
	getPvpBlessingCost = function()
		return 0
	end,
}
function getFormattedWorldTime()
	return ""
end

MsgContains = nil
dofile(root .. "/" .. "data/npclib/npc.lua")
if type(MsgContains) ~= "function" then
	error("seed=" .. SEED .. " data/npclib/npc.lua did not define MsgContains", 0)
end

-- deterministic Lehmer generator (seeded; every failure reports SEED);
-- pure arithmetic so Lua 5.1 and LuaJIT agree without a bit library
local state = SEED % 2147483647
if state <= 0 then
	state = state + 2147483646
end
local function random(m, n)
	state = (state * 48271) % 2147483647
	if not n then
		n = m
		m = 1
	end
	return m + (state % (n - m + 1))
end

local function oracle(message, keyword)
	-- independent whole-word matcher, the contract the engine claims:
	-- an occurrence of keyword whose left and right neighbours are
	-- non-word characters or the string edges
	local msg = message:lower()
	local kw = keyword:lower()
	local from = 1
	while true do
		local at = msg:find(kw, from, true)
		if not at then
			return false
		end
		local untilPos = at + #kw - 1
		local leftOk = at == 1 or not msg:sub(at - 1, at - 1):match("%w")
		local rightOk = untilPos == #msg or not msg:sub(untilPos + 1, untilPos + 1):match("%w")
		if leftOk and rightOk then
			return true
		end
		from = at + 1
	end
end

local function check(message, keyword, corpus)
	local actual = MsgContains(message, keyword)
	local expected = oracle(message, keyword)
	if actual ~= expected then
		error(string.format(
			"seed=%d corpus=%s: MsgContains(%q, %q) = %s, whole-word contract says %s",
			SEED, corpus, message, keyword, tostring(actual), tostring(expected)), 0)
	end
end

-- fixed boundary corpus: zero, one, max, edges, duplicates, prefixes
local fixed = {
	{ "deposit", "deposit", true },
	{ "deposito", "deposit", false },
	{ "deposito 100", "deposit", false },
	{ "transfer 100 to coitox", "to", true },
	{ "yes", "yes", true },
	{ "", "yes", false },
	{ "yes please", "yes", true },
	{ "say yes", "yes", true },
	{ "eyes open", "yes", false },
	{ "yesterday was fun", "yes", false },
	{ "she says hello", "say", false },
	{ "hi, yes!", "yes", true },
	{ "yes", "yes!", false },
	{ "hi (yes)", "yes", true },
	{ "yes-please", "yes", true },
	{ "yes_please", "yes", true }, -- underscore is non-word in Lua patterns
	{ "  yes  ", "yes", true },
	{ "a yes b yes c", "yes", true },
	{ "helper", "help", false },
	{ "help helper", "help", true },
	{ "transfer", "transfer", true },
	{ "transferencia", "transfer", false },
	{ "withdraw, deposit", "deposit", true },
}
for index, case in ipairs(fixed) do
	local message, keyword, expected = case[1], case[2], case[3]
	local actual = MsgContains(message, keyword)
	if actual ~= expected then
		error(string.format("seed=%d fixed[%d]: MsgContains(%q, %q) = %s, expected %s",
			SEED, index, message, keyword, tostring(actual), tostring(expected)), 0)
	end
end

-- random corpus: build messages from word fragments so keywords land on
-- edges, middles and duplicates of other words
local fragments = { "bank", "banks", "deposit", "deposito", "hi", "yes", "transfer", "to", "withdraw" }
local alphabet = "abcdefghijklmnopqrstuvwxyz"
for case = 1, 500 do
	local keyword = fragments[random(#fragments)]
	if random(3) == 1 then
		-- splice a random letter into a fragment to build a near-word
		local at = random(#keyword)
		local letter = alphabet:sub(random(#alphabet), random(#alphabet))
		keyword = keyword:sub(1, at) .. letter .. keyword:sub(at + 1)
	end
	local parts = {}
	for word = 1, random(1, 6) do
		parts[#parts + 1] = fragments[random(#fragments)]
	end
	local separators = { " ", ", ", "!", " - ", "'", "__" }
	local message = table.concat(parts, separators[random(#separators)])
	if random(2) == 1 then
		message = keyword .. separators[random(#separators)] .. message
	end
	if random(2) == 1 then
		message = message .. separators[random(#separators)] .. keyword
	end
	check(message, keyword, "random case " .. case)
end

print(string.format(
	"property_npc_word_boundary: OK (seed=%d, %d fixed boundary cases + %d generated cases match the whole-word oracle)",
	SEED, #fixed, 500))
