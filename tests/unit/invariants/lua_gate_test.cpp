/**
 * Lua-gate invariants for the invariants spike: the Lua::getNumber helper and
 * the production money gate in data/libs/functions/functions.lua (C9, C13).
 * The money test loads the real production file instead of a stub, closing
 * the I-lua-test-stub-weaker-than-prod coverage gap.
 */

#include <gtest/gtest.h>

#include "lua/functions/core/network/network_message_functions.hpp"
#include "lua/functions/lua_functions_loader.hpp"
#include "server/network/message/networkmessage.hpp"

#include <algorithm>
#include <limits>
#include <string>

namespace {
	struct SimpleLuaState {
		std::unique_ptr<lua_State, decltype(&lua_close)> L { luaL_newstate(), &lua_close };

		SimpleLuaState() {
			// luaL_newstate opens no standard libraries; the production gate
			// functions use tonumber/string.find/math, so open them like the
			// server's Lua environment does.
			luaL_openlibs(L.get());
		}

		lua_State *state() const {
			return L.get();
		}
	};

	// Calls a global Lua function by name with one double argument and
	// returns its boolean/number result. Returns false on runtime errors.
	bool callGlobalWithNumber(lua_State *L, const char *name, double argument, double &result) {
		lua_getglobal(L, name);
		if (!lua_isfunction(L, -1)) {
			lua_pop(L, 1);
			return false;
		}
		lua_pushnumber(L, argument);
		if (lua_pcall(L, 1, 1, 0) != LUA_OK) {
			result = 0;
			lua_pop(L, 1);
			return false;
		}
		// The production gates return booleans (isValidMoney) or numbers
		// (getMoneyCount). lua_isnumber is false for a boolean, so the result
		// must be read by Lua type: map any truthy return to 1.0 and
		// everything else to 0.0, and pass numbers through unchanged.
		if (lua_isboolean(L, -1) != 0) {
			result = lua_toboolean(L, -1) != 0 ? 1.0 : 0.0;
		} else if (lua_isnumber(L, -1) != 0) {
			result = lua_tonumber(L, -1);
		} else {
			result = 0.0;
		}
		lua_pop(L, 1);
		return true;
	}

	bool callGlobalWithString(lua_State *L, const char *name, const std::string &argument, double &result) {
		lua_getglobal(L, name);
		if (!lua_isfunction(L, -1)) {
			lua_pop(L, 1);
			return false;
		}
		lua_pushlstring(L, argument.data(), argument.size());
		if (lua_pcall(L, 1, 1, 0) != LUA_OK) {
			result = 0;
			lua_pop(L, 1);
			return false;
		}
		result = lua_isnumber(L, -1) != 0 ? lua_tonumber(L, -1) : 0.0;
		lua_pop(L, 1);
		return true;
	}
} // namespace

// ---------------------------------------------------------------------------
// C13: production money gate (I-lua-money-lua-gate,
//      I-lua-test-stub-weaker-than-prod)
// ---------------------------------------------------------------------------

// The lua test suite stubs isValidMoney down to amount > 0, so the production
// upper bound (< 2^32) and the non-numeric branch of getMoneyCount were never
// tested. This test exercises the REAL data/libs/functions/functions.lua.
TEST(InvariantLuaMoneyGateTest, Holds_I_lua_money_gate_production) {
	SimpleLuaState state;
	// Scaffolding for the file's only top-level statement (the debug-hook
	// block at functions.lua:78): the production gate functions under test
	// below do not read configuration.
	static constexpr const char *kScaffold =
		// functions.lua's top-level statements reach into server globals that
		// do not exist in a bare state (the debug-hook block reads
		// configManager and configKeys; later definitions extend the Player
		// class). Stub them so the file loads; the money functions under test
		// are self-contained production code.
		"configKeys = setmetatable({}, { __index = function() return 'inv-test' end })\n"
		"configManager = { getBoolean = function() return false end, getNumber = function() return 0 end, getString = function() return '' end }\n"
		"local stubClasses = { Player = true, Creature = true, Game = true, Tile = true }\n"
		"setmetatable(_G, { __index = function(_, k)\n"
		"	if stubClasses[k] then\n"
		"		local stub = {}\n"
		"		rawset(_G, k, stub)\n"
		"		return stub\n"
		"	end\n"
		"	return nil\n"
		"end })\n";
	ASSERT_EQ(luaL_loadstring(state.state(), kScaffold), LUA_OK) << "scaffold load failed";
	ASSERT_EQ(lua_pcall(state.state(), 0, 0, 0), LUA_OK)
		<< "scaffold run failed: " << lua_tostring(state.state(), -1);
	ASSERT_EQ(lua_gettop(state.state()), 0) << "scaffold chunk left values on the stack";
	const std::string functionsFile = std::string(TESTS_SOURCE_DIR) + "/data/libs/functions/functions.lua";
	ASSERT_EQ(luaL_dofile(state.state(), functionsFile.c_str()), LUA_OK)
		<< "loading the production functions.lua failed: " << lua_tostring(state.state(), -1);

	double result = 0;
	ASSERT_TRUE(callGlobalWithNumber(state.state(), "isValidMoney", 100.0, result));
	EXPECT_NE(result, 0.0) << "production gate must accept a normal amount";

	ASSERT_TRUE(callGlobalWithNumber(state.state(), "isValidMoney", 4294967296.0, result));
	EXPECT_EQ(result, 0.0) << "production gate must reject money >= 2^32 (isValidMoney(4294967296) returned truthy)";

	ASSERT_TRUE(callGlobalWithString(state.state(), "getMoneyCount", "not a number", result));
	EXPECT_EQ(result, -1.0) << "getMoneyCount must return -1 for a non-numeric string, got " << result;

	ASSERT_TRUE(callGlobalWithString(state.state(), "getMoneyCount", "deposit 250 gold", result));
	EXPECT_EQ(result, 250.0) << "getMoneyCount must extract the first digit run, got " << result;
}

// ---------------------------------------------------------------------------
// C9: Lua::getNumber range handling
// ---------------------------------------------------------------------------

// Values beyond T's max used to be silently static_cast-truncated
// (70000 -> 4464 for uint16_t), with no clamp, no error and no log; the
// helper now clamps to T's max. The negative-to-zero side of the same helper
// is covered by Holds_I_lua_getnumber_negative_unsigned_zero below.
	TEST(InvariantGetNumberTest, Holds_I_arith_lua_getnumber_truncate) {
		SimpleLuaState state;
		lua_pushnumber(state.state(), 70000.0);
		const auto truncated = Lua::getNumber<uint16_t>(state.state(), 1);
		EXPECT_EQ(truncated, 65535)
			<< "getNumber<uint16_t>(70000) must clamp (or reject), but silently truncated to " << truncated
			<< " (= 70000 mod 65536), accepted by the binding as a valid value";
		EXPECT_EQ(Lua::getNumber<int16_t>(state.state(), 1), std::numeric_limits<int16_t>::max()) << "the signed upper boundary clamps as well";

		lua_pop(state.state(), 1);
		lua_pushnumber(state.state(), -70000.0);
		EXPECT_EQ(Lua::getNumber<int16_t>(state.state(), 1), std::numeric_limits<int16_t>::min()) << "the signed lower boundary must clamp, not wrap";

		// NaN has no integer value: converting it is undefined, so it reads as 0.
		lua_pop(state.state(), 1);
		lua_pushnumber(state.state(), std::numeric_limits<double>::quiet_NaN());
		EXPECT_EQ(Lua::getNumber<uint16_t>(state.state(), 1), 0) << "NaN on an unsigned binding";
		EXPECT_EQ(Lua::getNumber<int32_t>(state.state(), 1), 0) << "NaN on a signed binding";
	}

// Holds: negative numbers coerced to unsigned bindings yield 0, not the
// two's-complement truncation (guard exists in the helper).
TEST(InvariantGetNumberTest, Holds_I_lua_getnumber_negative_unsigned_zero) {
	SimpleLuaState state;
	lua_pushnumber(state.state(), -5.0);
	const auto value = Lua::getNumber<uint16_t>(state.state(), 1);
	EXPECT_EQ(value, 0) << "negative input to an unsigned binding must yield 0, got " << value;

	lua_pushnumber(state.state(), -1e30);
	const auto huge = Lua::getNumber<uint32_t>(state.state(), 1);
	EXPECT_EQ(huge, 0u) << "a hugely negative input to an unsigned binding must yield 0, got " << huge;
}

// Holds: the defaulted overload returns the default (not garbage/zero) when
// the Lua stack is short.
TEST(InvariantGetNumberTest, Holds_I_lua_getnumber_default_missing) {
	SimpleLuaState state;
	ASSERT_EQ(lua_gettop(state.state()), 0) << "precondition: empty stack";
	const auto value = Lua::getNumber<uint16_t>(state.state(), 1, uint16_t { 42 });
	EXPECT_EQ(value, 42) << "missing optional argument must return the default, got " << value;
}

// ---------------------------------------------------------------------------
// I-bounds-nm-skipbytes / I-lua-skipbytes-binding: skipBytes must leave the
// read position inside the buffer
// ---------------------------------------------------------------------------

// NetworkMessage::skipBytes used to add any int16 to the uint16 position with
// no clamp, so a caller-provided count wrapped the position past the physical
// buffer end (two wraps landed back before the payload). The production fix
// clamps to the physical buffer: header rewinds (checksum/length patching)
// legitimately cross the payload start, so the guaranteed bounds are the
// physical buffer, not the payload.
TEST(InvariantSkipBytesTest, Holds_I_bounds_nm_skipbytes) {
	NetworkMessage message;
	message.addByte(0xD0);
	message.add<uint16_t>(0x1234);
	message.addByte(0x01);
	message.setBufferPosition(NetworkMessage::INITIAL_BUFFER_POSITION);

	message.skipBytes(32767);
	const auto afterBig = message.getBufferPosition();
	EXPECT_LE(afterBig, static_cast<NetworkMessage::MsgSize_t>(NETWORKMESSAGE_MAXSIZE))
		<< "skipBytes(32767) moved the read position to " << afterBig
		<< ", outside the physical buffer; every subsequent read is misaligned or out of bounds";

	message.skipBytes(32767);
	EXPECT_LE(message.getBufferPosition(), static_cast<NetworkMessage::MsgSize_t>(NETWORKMESSAGE_MAXSIZE))
		<< "two skipBytes(32767) wrapped the uint16 read position to " << message.getBufferPosition()
		<< ", outside the physical buffer";

	message.skipBytes(-30000);
	EXPECT_LE(message.getBufferPosition(), static_cast<NetworkMessage::MsgSize_t>(NETWORKMESSAGE_MAXSIZE))
		<< "skipBytes(-30000) wrapped the uint16 position to " << message.getBufferPosition()
		<< ", outside the physical buffer";
}

// ---------------------------------------------------------------------------
// C13b: the same position invariant at the Lua binding layer
// ---------------------------------------------------------------------------

// The Lua binding used to forward any int16 straight into skipBytes; it now
// keeps a script's read cursor inside the message it holds: a forward skip
// stops at the end of the payload and a rewind at its start (misalignment
// only, reads stay bounds-checked).
TEST(InvariantSkipBytesTest, Holds_I_lua_skipbytes_binding) {
	SimpleLuaState state;
	NetworkMessageFunctions::init(state.state());

	// The message is pushed the way the server pushes it: a real shared_ptr
	// in the userdata with the typed metatable, which is what the binding
	// reads back.
	auto message = std::make_shared<NetworkMessage>();
	message->addByte(0xD0);
	message->add<uint16_t>(0x1234);
	message->setBufferPosition(NetworkMessage::INITIAL_BUFFER_POSITION);
	const auto initial = message->getBufferPosition();

	auto pushCall = [&](const char *method) {
		lua_getglobal(state.state(), "NetworkMessage");
		lua_getfield(state.state(), -1, method);
		lua_remove(state.state(), -2); // stack: [skipBytes]
	};

	// From Lua a huge declared count moved the position outside the buffer.
	pushCall("skipBytes");
	Lua::pushSharedUserdata<NetworkMessage>(state.state(), message);
	lua_pushnumber(state.state(), 20000);
	ASSERT_EQ(lua_pcall(state.state(), 2, 1, 0), LUA_OK)
		<< "skipBytes binding failed: " << lua_tostring(state.state(), -1);
	EXPECT_EQ(message->getBufferPosition(), initial + message->getLength())
		<< "networkMessage:skipBytes(20000) must stop at the end of the " << message->getLength()
		<< "-byte payload, but left the position " << (message->getBufferPosition() - initial) << " bytes into it";

	// A negative count walks the position before the payload start (and a
	// second skip can wrap it back around); it must stay inside regardless.
	pushCall("skipBytes");
	Lua::pushSharedUserdata<NetworkMessage>(state.state(), message);
	lua_pushnumber(state.state(), -30000);
	ASSERT_EQ(lua_pcall(state.state(), 2, 1, 0), LUA_OK)
		<< "skipBytes binding failed: " << lua_tostring(state.state(), -1);
	EXPECT_EQ(message->getBufferPosition(), initial)
		<< "networkMessage:skipBytes(-30000) must stop at the payload start, but left the position "
		<< static_cast<int32_t>(message->getBufferPosition()) - initial << " bytes relative to it";

	// A skip inside the payload is still a skip.
	pushCall("skipBytes");
	Lua::pushSharedUserdata<NetworkMessage>(state.state(), message);
	lua_pushnumber(state.state(), 2);
	ASSERT_EQ(lua_pcall(state.state(), 2, 1, 0), LUA_OK)
		<< "skipBytes binding failed: " << lua_tostring(state.state(), -1);
	EXPECT_EQ(message->getBufferPosition(), initial + 2) << "an in-range skip must move the cursor as asked";
}
