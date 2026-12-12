target_sources(
    canary_it
    PRIVATE bank_transfer_it.cpp
            events_scheduler_it.cpp
            house_auction_it.cpp
            mailbox_delivery_it.cpp
            settlement_player_fixture.hpp
            store_coin_redemption_it.cpp
            imbuements_it.cpp
            money_it.cpp
            forge_it.cpp
)

# The Linux bot plugin resolves game symbols against its host process. These
# integration tests exercise the real plugin without loading a second copy.
if(CMAKE_SYSTEM_NAME STREQUAL "Linux" AND TARGET bot_engine)
    target_sources(canary_it PRIVATE bot_danger_it.cpp bot_hibernation_it.cpp)
    target_link_libraries(canary_it PRIVATE bot_engine)
    target_link_options(canary_it PRIVATE -rdynamic)
endif()
