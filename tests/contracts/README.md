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
