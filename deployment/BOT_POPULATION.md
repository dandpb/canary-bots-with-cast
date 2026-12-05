# Selecting a smaller bot population

`botPlayersOnline` is the total number of native bots loaded at startup, including
the selected AI companions. Characters outside that population retain their
database records, inventory, XP and saved state.

To keep a population near the levels of existing companions, configure their
character GUIDs in `config.lua`:

```lua
botPlayersOnline = 100
botPopulationReferenceBots = "65045,65004,65003"
```

Use GUIDs that belong to the configured bot account and are not deleted. This
does not enable the AI bridge or select its pilots; retain the matching server
and worker configurations described in [brain/README.md](brain/README.md).

At each startup the server reads current character levels from the database.
Every reference bot is included. Remaining slots go to bots with the smallest
absolute level difference from any reference; equal distances are resolved by
GUID. For example, references at levels 11, 13 and 90 give level 14 a distance
of 1 and level 40 a distance of 27. Repeated GUIDs count once. There are at most
`botPlayersOnline` loaded bots, or the available pool size if smaller.

An invalid/missing reference or a target smaller than the number of distinct
references stops bot loading with a `Population selection stopped` error. The
server does not silently load a different population. An empty or whitespace-only
`botPopulationReferenceBots` preserves the original stratified selection. When
references are configured, they take precedence over the single-bot performance
test override.

## Match recent players

Use `botPopulationReferenceBots = "players"` to rank bots by their smallest
absolute level difference to any player who logged in within the last 30 days.
The search excludes the bot account, deleted characters and staff. Ties are
resolved by bot GUID. The ranking uses saved levels, including those of
eligible players who are offline at startup.

Set `botPlayersOnline = 100` and `botPopulationReferenceBots = "players@70001"`
to load up to 100 bots closest to the eligible player with character GUID
`70001`. Use `players@70001+70002` to include another character. The same
eligibility filters apply to listed GUIDs. In WSL Compose, set
`BOT_PLAYERS_ONLINE=100` and `BOT_POPULATION_REFERENCE_BOTS=players@70001`.
Update the last Lua assignment when a preset overrides it.

Add a number as in `players:15@70001` to impose an optional maximum level gap.
A player at level 27 with a gap of 15 admits bots from level 12 through 42.
Append a bot GUID after a comma as in `players:15@70001,65001` to reserve a slot
for that bot even if it falls outside the gap. Without eligible player levels,
only explicitly listed bots load.

This is a startup selection, not continuous level matching. Build and deploy the
matching game binary and `libbot_engine.so`, then restart the game service after
changing it. Startup yields after each load and reports progress every 50 bots and at
completion. Hibernating bots count toward the population cap. The normal
proximity rules determine which registered bots are awake. A later restart can
select a different set as characters gain levels.

For a ten-bot smoke test, set the existing `botPlayersOnline` assignment to
`10` and restart. The [Compose overlay](README.md#local-docker-stack) defaults
to ten. Expect `[BOT_BATCH]` to report ten successful loads, ten rows in
`bot_active_players`, and the same ten names in the cast list when no humans
are broadcasting. A value of zero disables bot loading.
