target_sources(
    canary_ut
    PRIVATE player_item_batch_test.cpp reward_iteration_test.cpp
)

add_subdirectory(components)
add_subdirectory(condition)
add_subdirectory(imbuements)
target_sources(canary_ut PRIVATE bot_brain_travel_catalog_test.cpp)
target_sources(canary_ut PRIVATE bot_brain_admission_test.cpp bot_brain_protocol_test.cpp bot_save_queue_test.cpp bot_database_scope_test.cpp cast_publisher_test.cpp)

# The wire fixture (tests/contracts/brain-wire.jsonl) pins protocol.py by
# digest; BotBrainWire.FixtureMatchesTheBuilders fails with instructions when
# the Python contract drifts without regenerating the samples.
set(brain_protocol "${CMAKE_SOURCE_DIR}/deployment/brain/src/canary_brain/protocol.py")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${brain_protocol}")
file(SHA256 "${brain_protocol}" CANARY_BRAIN_PROTOCOL_SHA256)
target_compile_definitions(canary_ut PRIVATE BRAIN_WIRE_PROTOCOL_SHA256="${CANARY_BRAIN_PROTOCOL_SHA256}")

target_sources(
    canary_ut
    PRIVATE forge_test.cpp
            party_test.cpp
            ip_throttle_prune_test.cpp
)
