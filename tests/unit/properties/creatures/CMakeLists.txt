# Property tests for creatures, monsters, spawns, NPCs, players, parties, the
# map, the game tasks and the bot brain wire protocol. Each file is registered
# with target_sources(canary_props PRIVATE <file>).
target_sources(canary_props PRIVATE
	properties_map_cache.cpp
	properties_map_coordinates.cpp
	properties_monster_targeting.cpp
	properties_spawn_lifetime.cpp
	properties_dispatcher_backlog.cpp
	properties_player_storage.cpp
	properties_player_blessing.cpp
	properties_bot_brain_protocol.cpp
)
