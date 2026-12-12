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
