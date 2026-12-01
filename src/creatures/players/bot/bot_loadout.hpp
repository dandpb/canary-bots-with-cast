/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (C) 2019-present OpenTibiaBR <opentibiabr@outlook.com>
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 */
#pragma once

namespace botloadout {
	// On the store inbox: absent = existing legacy inventory, zero = unprovisioned seed,
	// positive = last catalog level/vocation applied to this character.
	constexpr char revision[] = "canary-bot-loadout";
	// On catalog equipment: identifies the issuing bot, slot and original model.
	constexpr char issuedItem[] = "canary-bot-issued-item";
}
