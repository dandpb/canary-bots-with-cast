# Wheel of Destiny 15.25

[wheel-1525.hex](wheel-1525.hex) is the plaintext game message starting at
opcode `5f`. Its 245 bytes exclude transport headers and the following message.
The SHA-256 of the decoded bytes is
`67c615889c73e3d8ff5807e663ec5ae8e3e32655c3ca58ce631e598ad99f771e`.

The initial contract was prepared against Canary `293d1aed7` and OTClient
`196b98de2`. The [server test](../unit/server/network/protocol/multiprotocol_test.cpp)
supplies a monk with 200 base points, three scroll points, ten quest points
and one active greater gem. It uses the 15.25 profile, the production
[WheelWindowPayload writer](../../src/creatures/players/components/wheel/player_wheel.cpp)
and a real `NetworkMessage`. At offset 89 the bytes `01 0a 00` encode the
quest flag and a little-endian 16-bit bonus. Reducing the bonus to one
byte displaces the gem and grade lists.

Run `canary_ut --gtest_filter=WheelPayloadTest.CurrentMonkMatchesOTClient1525`
after [building the test suite](../README.md#running-tests). The test reports
the actual hex on mismatch. The OTClient suite reads its own checked-in copy
at the same path and appends world time 17:43 to check message boundaries.

For an intentional format change, review the field differences in the server
test output, copy the approved lowercase hex line to both repositories and
update the expected values in the client. Record both base revisions and
the new digest here. Rebuild and run the native suites on both sides. A
change limited to 15.25 should preserve the separate 15.13 example.

# Brain wire contract

[brain-wire.jsonl](brain-wire.jsonl) holds one canonical packet per line:
observation, intent, telemetry, telemetry_status and outcome. Its 2457 bytes
have SHA-256
`1fa60c6ce77a38be7295041a91549af7fa34399391a65e45638a07c66e9be733`. The
first line records the SHA-256 of
[protocol.py](../../deployment/brain/src/canary_brain/protocol.py), the
Python half of the contract. The game-to-worker lines are written by the
[builders in bot_brain_protocol.hpp](../../src/creatures/players/bot/bot_brain_protocol.hpp)
through the probe in
[test_wire_contract.py](../../deployment/brain/tests/test_wire_contract.py);
the intent line is what `intent_for` derives from the observation line.

The [server test](../unit/players/bot_brain_protocol_test.cpp) rebuilds every
game-to-worker sample with the same builders, feeds the intent sample to
`botbrain::validate` beside its observation, and compares the recorded
protocol.py digest against this checkout. The brain suite recompiles the
probe, compares its output with the samples, validates each line with the
pydantic models, asserts that the candidate verbs the samples show equal the
verbs protocol.py accepts, and re-checks the recorded digest. Renaming a key
that one of these builders writes, or a key of protocol.py, fails the server
test and the brain suite. The fixture compares only the keys the builders
write and the digest of protocol.py. It does not cover keys the engine
adds afterwards (`run_nonce` on telemetry, `fence_nonce` and `fault` on
telemetry_status, in `bot_brain_channel.hpp`), nor the keys of nested objects
the engine assembles itself and passes in (the observation's candidates,
party state, nearby creatures and messages, the outcome's metrics), which the
probe writes out by hand. Two game-to-worker packets stay outside the fixture
because the engine writes them inline: `hello` and the `telemetry_admitted`
reply.

For an intentional contract change, update both sides, then regenerate the
sample lines from the repository root with the brain sources importable:

    PYTHONPATH=deployment/brain/src python deployment/brain/tests/gen_wire_fixture.py

It prints the fixture's byte count and digest, to record here, and the
protocol.py digest, which it writes into the fixture's first line. Any
change to protocol.py, even a comment, needs that regeneration. The samples
cover every candidate verb the game produces; a new verb without a producer
fails the verb parity assertion.
