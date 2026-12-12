/**
 * Invariant tests from the spike "find all implicit invariants, prove them or
 * find counterexamples" (see docs/spikes/delusional-prompts/invariants.md).
 * Holds_I_ cases keep fixed invariants in the CI gate. Additional regression
 * cases exercise the production paths behind those invariants.
 *
 * Tests are ordered: everything that schedules dispatcher work must run before
 * the shutdown tests at the bottom, because Game::shutdown() permanently flips
 * the dispatcher's shuttingDown flag for this process.
 */

#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <latch>
#include <memory>
#include <mutex>
#include <optional>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

// White-box observation only: these classes keep their task registries and
// maps private or protected, and no public accessor exposes the state the
// invariants talk about. Access-independent layout on the Itanium ABI keeps
// this safe; the same pattern is used by tests/unit/players/party_test.cpp.
#define private public
#define protected public
#include "config/configmanager.hpp"
#include "creatures/combat/combat.hpp"
#include "creatures/players/imbuements/imbuements.hpp"
#include "creatures/players/player.hpp"
#include "game/game.hpp"
#include "game/scheduling/dispatcher.hpp"
#include "game/scheduling/task.hpp"
#include "game/zones/zone.hpp"
#include "items/decay/decay.hpp"
#undef protected
#undef private

#include "creatures/combat/condition.hpp"
#include "creatures/creatures_definitions.hpp"
#include "creatures/players/grouping/groups.hpp"
#include "game/bank/pending_settlements.hpp"
#include "io/iobestiary.hpp"
#include "items/containers/container.hpp"
#include "items/cylinder.hpp"
#include "items/item.hpp"
#include "items/items.hpp"
#include "lib/di/container.hpp"
#include "lib/thread/thread_pool.hpp"

namespace {
	// ids kept clear of tests/unit/items/item_creation_test.cpp (64998-65004)
	constexpr uint16_t INV_STACKABLE_ID = 65100;
	constexpr uint16_t INV_STACKABLE_TARGET_ID = 65101;
	constexpr uint16_t INV_CHARGED_ID = 65102;
	constexpr uint16_t INV_CHARGED_TARGET_ID = 65103;
	constexpr uint16_t INV_CONTAINER_ID = 65110;
	constexpr uint16_t INV_IMBUEMENT_ITEM_ID = 65120;
	constexpr uint16_t INV_DECAY_ITEM_ID = 65130;
	constexpr uint16_t INV_DECAY_TARGET_ID = 65131;
	constexpr uint16_t INV_DECAY_ITEM_2_ID = 65132;
	constexpr uint32_t INV_TEST_IMBUEMENT_ID = 98;

	void registerItemType(uint16_t id) {
		auto &items = Item::items.getItems();
		if (items.size() <= id) {
			items.resize(static_cast<size_t>(id) + 1);
		}
		items[id] = ItemType {};
		items[id].id = id;
	}

	// Constructing a Player builds its Inbox item, and Item::items[id] falls
	// back to items.front() for an id the list does not hold. The list starts
	// empty, so that fallback is undefined unless some earlier test happened
	// to grow it. Grow it to cover what the constructor reads and put it back
	// afterwards, so a test that builds a Player can also run on its own.
	class ItemListScope {
	public:
		ItemListScope() {
			auto &items = Item::items.getItems();
			originalSize = items.size();
			if (items.size() <= ITEM_INBOX) {
				items.resize(static_cast<size_t>(ITEM_INBOX) + 1);
			}
		}
		~ItemListScope() {
			auto &items = Item::items.getItems();
			if (items.size() > originalSize) {
				items.resize(originalSize);
			}
		}
		ItemListScope(const ItemListScope &) = delete;
		ItemListScope &operator=(const ItemListScope &) = delete;

	private:
		size_t originalSize = 0;
	};
} // namespace

// ---------------------------------------------------------------------------
// C1: Game::transformItem sentinel (I-arith-transform-sentinel-65535)
// ---------------------------------------------------------------------------

class TransformSentinelTest : public testing::Test {
protected:
	void SetUp() override {
		auto &items = Item::items.getItems();
		originalItemsSize = items.size();

		for (const uint16_t id : { INV_STACKABLE_ID, INV_STACKABLE_TARGET_ID, INV_CHARGED_ID, INV_CHARGED_TARGET_ID, INV_CONTAINER_ID }) {
			if (id < originalItemsSize) {
				originalItems[id].emplace(std::move(items[id]));
			}
		}

		registerItemType(INV_STACKABLE_ID);
		items[INV_STACKABLE_ID].stackable = true;
		items[INV_STACKABLE_ID].type = ITEM_TYPE_NONE;

		registerItemType(INV_STACKABLE_TARGET_ID);
		items[INV_STACKABLE_TARGET_ID].stackable = true;
		// A different market category forces Game::transformItem into the final
		// branch, which substitutes a brand-new item object.
		items[INV_STACKABLE_TARGET_ID].type = ITEM_TYPE_ARMOR;

		registerItemType(INV_CHARGED_ID);
		items[INV_CHARGED_ID].charges = 20;
		items[INV_CHARGED_ID].type = ITEM_TYPE_NONE;

		registerItemType(INV_CHARGED_TARGET_ID);
		items[INV_CHARGED_TARGET_ID].charges = 20;
		items[INV_CHARGED_TARGET_ID].type = ITEM_TYPE_ARMOR;

		registerItemType(INV_CONTAINER_ID);
		items[INV_CONTAINER_ID].maxItems = 20;
	}

	void TearDown() override {
		auto &items = Item::items.getItems();
		for (const uint16_t id : { INV_STACKABLE_ID, INV_STACKABLE_TARGET_ID, INV_CHARGED_ID, INV_CHARGED_TARGET_ID, INV_CONTAINER_ID }) {
			if (originalItems[id]) {
				items[id] = std::move(*originalItems[id]);
			}
		}
		if (items.size() > originalItemsSize) {
			items.resize(originalItemsSize);
		}
	}

	size_t originalItemsSize = 0;
	std::unordered_map<uint16_t, std::optional<ItemType>> originalItems;
};

// Invariant: every path that substitutes a new item must preserve the old
// subtype/count/charges when Game::transformItem is called with the default
// newCount = -1. The sentinel used to reach Item::transform(uint16_t) as
// 65535, truncated to 255 (stackable) / 65535 (charges); Game::transformItem
// now resolves the sentinel to the old subtype before substituting.
TEST_F(TransformSentinelTest, Holds_I_arith_transform_sentinel_65535) {
	auto container = std::make_shared<Container>(INV_CONTAINER_ID, 20);

	auto stackable = Item::CreateItem(INV_STACKABLE_ID, 100);
	ASSERT_NE(stackable, nullptr);
	container->addThing(stackable);
	auto transformed = g_game().transformItem(stackable, INV_STACKABLE_TARGET_ID);
	ASSERT_NE(transformed, nullptr) << "transformItem returned nullptr";
	EXPECT_EQ(transformed->getSubType(), 100)
		<< "stackable count 100 was not preserved by transformItem with default newCount: got subType "
		<< transformed->getSubType() << " (the 65535 sentinel truncated to uint8)";

	auto charged = Item::CreateItem(INV_CHARGED_ID);
	ASSERT_NE(charged, nullptr);
	container->addThing(charged);
	auto chargedTransformed = g_game().transformItem(charged, INV_CHARGED_TARGET_ID);
	ASSERT_NE(chargedTransformed, nullptr) << "transformItem returned nullptr";
	EXPECT_EQ(chargedTransformed->getSubType(), 20)
		<< "charges 20 were not preserved by transformItem with default newCount: got subType "
		<< chargedTransformed->getSubType() << " (the 65535 sentinel stored as charges)";
}

// ---------------------------------------------------------------------------
// C4: getCharmTier off-by-one (I-arith-getcharmtier-offbyone)
// ---------------------------------------------------------------------------

// Invariant: getCharmTier (and setCharmTier) reject any id that does not
// index charmsArray, in particular charmId == charmsArray.size(). The guards
// used `>`, so id == size read/wrote one element past the std::array; both
// accessors now reject it.
TEST(InvariantCharmTierTest, Holds_I_arith_getcharmtier_offbyone) {
	const ItemListScope itemListScope;
	auto player = std::make_shared<Player>(std::shared_ptr<ProtocolGame> {});
	constexpr auto sentinelId = static_cast<charmRune_t>(magic_enum::enum_count<charmRune_t>() + 1);

	EXPECT_EQ(player->getCharmTier(CHARM_NONE), 0) << "CHARM_NONE must read as tier 0";
	EXPECT_EQ(player->getCharmTier(CHARM_FATAL), 0) << "a fresh player has no charm tiers";

	player->setCharmTier(sentinelId, 7);
	EXPECT_EQ(player->getCharmTier(sentinelId), 0)
		<< "charmId == charmsArray.size() (= enum_count+1 = "
		<< static_cast<int>(sentinelId) << ") must be rejected; today the write went out of bounds and read back "
		<< static_cast<int>(player->getCharmTier(sentinelId));
}

// ---------------------------------------------------------------------------
// C5: muteCountMap never erased (I-life-mutecount-map-unbounded) and the
//     mute duration uint32 overflow (I-arith-mute-time-overflow)
// ---------------------------------------------------------------------------

class MuteMapTest : public testing::Test {
protected:
	static void SetUpTestSuite() {
		// No public setter exists for config values; seed the cache directly.
		g_configManager().m_configInteger[ConfigKey_t::MAX_MESSAGEBUFFER] = 4;
	}

	void SetUp() override {
		// Every test here builds a Player (see ItemListScope).
		itemListScope.emplace();
	}

	void TearDown() override {
		for (const uint32_t guid : muteGuids) {
			Player::muteCountMap.erase(guid);
		}
		itemListScope.reset();
	}

	// Drives one real mute: from MessageBufferCount == max+2, a single
	// addMessageBuffer + removeMessageBuffer pair escalates the mute count.
	void muteNTimes(const std::shared_ptr<Player> &player, uint32_t n) {
		const uint32_t guid = player->getGUID();
		muteGuids.insert(guid);
		// First mute: consecutive removeMessageBuffer calls mute twice
		// (calls max and max+1), the rest of the loop escalates one per pair.
		for (uint32_t i = 0; i < MAX_MESSAGE_BUFFER_WARMUP && Player::muteCountMap[guid] < n; ++i) {
			player->removeMessageBuffer();
		}
		while (Player::muteCountMap[guid] < n) {
			player->addMessageBuffer();
			player->removeMessageBuffer();
		}
	}

	std::shared_ptr<Player> newTestPlayer(uint32_t guid) {
		auto player = std::make_shared<Player>(std::shared_ptr<ProtocolGame> {});
		// removeMessageBuffer consults hasFlag(CannotBeMuted), which reads
		// group->flags; production players always carry a group from login.
		player->group = std::make_shared<Group>();
		player->setGUID(guid);
		return player;
	}

	static constexpr uint32_t MAX_MESSAGE_BUFFER_WARMUP = 8;
	std::unordered_set<uint32_t> muteGuids;
	std::optional<ItemListScope> itemListScope;
};

// Invariant: entries of the static mute-escalation map are eventually removed
// (bounded memory). Today nothing in the codebase ever erases from it: every
// player who has ever been muted left one entry behind for the life of the
// process and the count escalated forever; the destructor now releases the
// entry when the player object dies.
TEST_F(MuteMapTest, Holds_I_life_mutecount_map_unbounded) {
	constexpr uint32_t kRetiredPlayers = 3;
	std::vector<std::shared_ptr<Player>> players;
	for (uint32_t i = 0; i < kRetiredPlayers; ++i) {
		auto player = newTestPlayer(700100 + i);
		muteNTimes(player, 1);
		players.push_back(player);
	}
	ASSERT_EQ(Player::muteCountMap.size(), kRetiredPlayers) << "precondition: each muted player has one entry";

	// The players log out and never return.
	players.clear();

	EXPECT_TRUE(Player::muteCountMap.empty())
		<< "muteCountMap still holds " << Player::muteCountMap.size()
		<< " entries for players who logged out forever; no code path ever erases from it";
}

// Invariant: the mute escalation duration must stay a sane non-negative tick
// count for every reachable muteCount. muteTime = 5*muteCount^2 overflows
// int32 at muteCount >= 656; the condition duration is now clamped to the
// largest non-negative int32 tick count.
TEST_F(MuteMapTest, Holds_I_arith_mute_time_overflow) {
	auto player = newTestPlayer(700200);
	const uint32_t guid = player->getGUID();
	muteGuids.insert(guid);

	muteNTimes(player, 700); // reachable in principle: each mute is one offense
	ASSERT_EQ(Player::muteCountMap[guid], 700u) << "precondition: escalation reached 700";

	const auto condition = player->getCondition(CONDITION_MUTED);
	ASSERT_NE(condition, nullptr) << "player should be muted";
	EXPECT_GE(condition->getTicks(), 0)
		<< "mute condition duration must be non-negative; muteCount=700 gives ticks=" << condition->getTicks()
		<< " (5*700^2*1000 = 2450000000 overflows int32)";
}

// ---------------------------------------------------------------------------
// C9: Lua::getNumber silently truncates (I-arith-lua-getnumber-truncate,
//     I-lua-getnumber-upper) — see lua_gate_test.cpp for the remaining rows.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// C3: charm chance bounds helper (I-arith-charm-chance-direct-index)
// ---------------------------------------------------------------------------

// Holds: the bounds-checked helper Charm::getChance returns 0.0 beyond the
// vector for every shape the Lua setter can produce, including the 2-entry
// chance table that leaves tier 3 out of bounds for the eight raw
// chance[tier] reads in game.cpp/monster.cpp (those sites cannot be exercised
// without a booted combat fixture; documented, not proven).
TEST(InvariantCharmChanceTest, Holds_I_arith_charm_chance_helper_bounds) {
	Charm charm;

	charm.chance = {0.0, 5.0, 10.0, 11.0}; // shipped shape: setter prepends 0 to a 3-entry Lua table
	EXPECT_DOUBLE_EQ(charm.getChance(0), 0.0);
	EXPECT_DOUBLE_EQ(charm.getChance(1), 5.0);
	EXPECT_DOUBLE_EQ(charm.getChance(3), 11.0) << "tier 3 of the shipped 3-entry table is the last valid element";

	charm.chance = {0.0, 5.0}; // 2-entry table: size 3, tier 3 is out of bounds
	EXPECT_DOUBLE_EQ(charm.getChance(1), 5.0);
	EXPECT_DOUBLE_EQ(charm.getChance(3), 0.0)
		<< "getChance must return 0.0 beyond the vector; a 2-entry chance table leaves tier 3 OOB for raw indexing";
	EXPECT_DOUBLE_EQ(charm.getChance(200), 0.0) << "absurd tiers must also be rejected";
}

// ---------------------------------------------------------------------------
// C11: imbuement split clobbers a computed secondary
//      (I-arith-imbuement-secondary-pairing)
// ---------------------------------------------------------------------------

class ImbuementPairingTest : public testing::Test {
protected:
	void SetUp() override {
		auto &items = Item::items.getItems();
		originalItemsSize = items.size();
		if (INV_IMBUEMENT_ITEM_ID < originalItemsSize) {
			originalItem.emplace(std::move(items[INV_IMBUEMENT_ITEM_ID]));
		}
		registerItemType(INV_IMBUEMENT_ITEM_ID);
		items[INV_IMBUEMENT_ITEM_ID].weaponType = WEAPON_SWORD; // not AMMO: the item stays the imbuement carrier
		items[INV_IMBUEMENT_ITEM_ID].imbuementSlot = 1;
		items[INV_IMBUEMENT_ITEM_ID].type = ITEM_TYPE_NONE;

		auto &imbuements = g_imbuements();
		imbuements.imbuementMap.emplace(INV_TEST_IMBUEMENT_ID, Imbuement(static_cast<uint16_t>(INV_TEST_IMBUEMENT_ID), 1));
		auto &imbuement = imbuements.imbuementMap.at(INV_TEST_IMBUEMENT_ID);
		imbuement.combatType = COMBAT_ENERGYDAMAGE;
		imbuement.elementDamage = 25; // 25% split
	}

	void TearDown() override {
		g_imbuements().imbuementMap.erase(INV_TEST_IMBUEMENT_ID);
		auto &items = Item::items.getItems();
		if (originalItem) {
			items[INV_IMBUEMENT_ITEM_ID] = std::move(*originalItem);
		}
		if (items.size() > originalItemsSize) {
			items.resize(originalItemsSize);
		}
	}

	size_t originalItemsSize = 0;
	std::optional<ItemType> originalItem;
};

// AGENTS combat-pairing gate: a combat transformation must never overwrite an
// already computed component. applyImbuementElementalDamage used to replace a
// pre-existing secondary component wholesale; it now leaves one in place.
TEST_F(ImbuementPairingTest, Holds_I_arith_imbuement_secondary_pairing) {
	auto item = Item::CreateItem(INV_IMBUEMENT_ITEM_ID);
	ASSERT_NE(item, nullptr);
	item->setImbuement(0, static_cast<uint16_t>(INV_TEST_IMBUEMENT_ID), 1000);

	CombatDamage damage;
	damage.primary.type = COMBAT_PHYSICALDAMAGE;
	damage.primary.value = 100;
	damage.secondary.type = COMBAT_EARTHDAMAGE; // pre-computed secondary component
	damage.secondary.value = 40;

	const auto result = Combat::applyImbuementElementalDamage(nullptr, item, damage);
	EXPECT_EQ(result.secondary.type, COMBAT_EARTHDAMAGE)
		<< "pre-existing secondary component was clobbered: type is now "
		<< magic_enum::enum_name(result.secondary.type) << " (imbuement element)";
	EXPECT_EQ(result.secondary.value, 40)
		<< "pre-existing secondary component was clobbered: value is now " << result.secondary.value
		<< " (imbuement split of the primary)";

	// Positive control: the split itself is order-correct when no secondary
	// was computed before (primary read before overwrite).
	CombatDamage cleanDamage;
	cleanDamage.primary.type = COMBAT_PHYSICALDAMAGE;
	cleanDamage.primary.value = 100;
	const auto cleanResult = Combat::applyImbuementElementalDamage(nullptr, item, cleanDamage);
	EXPECT_EQ(cleanResult.primary.value, 75) << "primary must keep (1 - pct) of the damage";
	EXPECT_EQ(cleanResult.secondary.type, COMBAT_ENERGYDAMAGE);
	EXPECT_EQ(cleanResult.secondary.value, 25) << "secondary must receive pct of the original primary";
}

// ---------------------------------------------------------------------------
// C2: decay delay narrowed to int32 (I-arith-decay-narrow-int32)
// ---------------------------------------------------------------------------

class DecayDelayTest : public testing::Test {
protected:
	void SetUp() override {
		auto &items = Item::items.getItems();
		originalItemsSize = items.size();
		for (const uint16_t id : { INV_DECAY_ITEM_ID, INV_DECAY_TARGET_ID, INV_CONTAINER_ID }) {
			if (id < originalItemsSize) {
				originalItems[id].emplace(std::move(items[id]));
			}
		}
		registerItemType(INV_DECAY_ITEM_ID);
		items[INV_DECAY_ITEM_ID].decayTo = INV_DECAY_TARGET_ID;
		items[INV_DECAY_ITEM_ID].decayTime = 1000;

		registerItemType(INV_DECAY_TARGET_ID);

		registerItemType(INV_CONTAINER_ID);
		items[INV_CONTAINER_ID].maxItems = 20;

		container = std::make_shared<Container>(INV_CONTAINER_ID, 20);
		// canDecay() walks the parent chain via isRemoved(): an unparented
		// container counts as "removed", so anchor it like the game does.
		container->setParent(VirtualCylinder::virtualCylinder);
	}

	void TearDown() override {
		auto &items = Item::items.getItems();
		for (const uint16_t id : { INV_DECAY_ITEM_ID, INV_DECAY_TARGET_ID, INV_CONTAINER_ID }) {
			if (originalItems[id]) {
				items[id] = std::move(*originalItems[id]);
			}
		}
		if (items.size() > originalItemsSize) {
			items.resize(originalItemsSize);
		}
	}

	std::shared_ptr<Container> container;
	size_t originalItemsSize = 0;
	std::unordered_map<uint16_t, std::optional<ItemType>> originalItems;
};

// Invariant: the decay re-check is scheduled with a delay equal to the time
// remaining until the next decay. decay.cpp used to compute
// max<int32_t>(SCHEDULER_MINTICKS, static_cast<int32_t>(remaining)) on an
// int64 remaining: at 2.6e9 ms (30 days) the cast turned negative and the
// event was scheduled at the 50 ms mintick, re-arming itself in checkDecay;
// delays are now clamped instead of narrowed.
TEST_F(DecayDelayTest, Holds_I_arith_decay_narrow_int32) {
	auto item = Item::CreateItem(INV_DECAY_ITEM_ID);
	ASSERT_NE(item, nullptr);
	container->addThing(item); // parented, so canDecay() sees a live item
	constexpr int64_t kThirtyDaysMs = 2592000000;
	item->setAttribute(ItemAttribute_t::DURATION, kThirtyDaysMs);

	g_decay().startDecay(item);

	std::shared_ptr<Task> decayEvent;
	for (const auto &[eventId, task] : g_dispatcher().scheduledTasksRef) {
		if (task && task->getContext() == "Decay::checkDecay") {
			decayEvent = task;
			break;
		}
	}
	ASSERT_NE(decayEvent, nullptr) << "startDecay must schedule a decay check";

	g_decay().stopDecay(item); // leave the shared decay map clean

	EXPECT_GT(decayEvent->getDelay(), 1000000u)
		<< "remaining " << kThirtyDaysMs << " ms was scheduled with delay " << decayEvent->getDelay()
		<< " ms: static_cast<int32_t> wrapped the int64 remaining negative and max() picked SCHEDULER_MINTICKS";
}

// ---------------------------------------------------------------------------
// C7: market reconciliation retries until the database answers
//     (I-life-reconcile-retry-until-answered, I-own-unresolved-offers)
// ---------------------------------------------------------------------------

// Invariant: an uncertain market fill is reconciled as soon as the database
// can answer it, and not before. While it cannot (resolve() reports false)
// the offer stays in the unresolved set, which is what keeps the fill pending
// for the players involved, and one reconcile task is scheduled; the first
// answer releases the offer and schedules nothing more. The loop has no retry
// cap on purpose: the pending-fill flag is cleared only by a successful
// resolve, and while it is set the save manager refuses to save those
// players, so a loop that gave up would strand them until a restart. The
// dispatcher is not running in this process, so the deferred tasks are
// executed by hand — the same closures the loop would run.
TEST(InvariantMarketReconcileTest, Holds_I_life_reconcile_retry_until_answered) {
	constexpr uint32_t kOfferId = 987654;
	constexpr int kUnansweredRounds = 12; // well past any plausible retry cap

	auto &game = g_game();
	game.unresolvedMarketOffers_.insert(kOfferId);
	int rounds = 0;
	game.reconcileMarketOffer(kOfferId, [&rounds] { return rounds >= kUnansweredRounds; });

	// The dispatcher loop is not running, so an executed task is never erased
	// from scheduledTasksRef; track executed event ids to not re-run them.
	auto &dispatcher = g_dispatcher();
	std::unordered_set<uint64_t> executed;
	for (;;) {
		std::shared_ptr<Task> pending;
		for (const auto &[eventId, task] : dispatcher.scheduledTasksRef) {
			if (!task || task->isCanceled() || task->getContext() != "Game::reconcileMarketOffer" || executed.contains(eventId)) {
				continue;
			}
			EXPECT_EQ(pending, nullptr) << "more than one reconcile task is pending for the offer";
			pending = task;
			executed.insert(eventId);
		}
		if (!pending) {
			break;
		}
		pending->execute();
		++rounds;
		if (rounds <= kUnansweredRounds) {
			EXPECT_TRUE(game.unresolvedMarketOffers_.contains(kOfferId))
				<< "round " << rounds << ": the offer was released while the database still could not answer";
		}
	}
	game.unresolvedMarketOffers_.erase(kOfferId);

	EXPECT_EQ(rounds, kUnansweredRounds + 1)
		<< "reconciliation must end on the first answer, after " << kUnansweredRounds << " unanswered rounds";
	EXPECT_FALSE(game.unresolvedMarketOffers_.contains(kOfferId)) << "an answered offer must be released";
}

TEST(InvariantMarketReconcileTest, LostReplyReleasesOnlyItsOwnFenceOnEitherDecision) {
	const ItemListScope itemListScope;
	constexpr uint32_t guid = 41007;
	constexpr uint32_t offer = 987655;
	const auto player = std::make_shared<Player>(std::shared_ptr<ProtocolGame> {});
	player->setGUID(guid);
	player->setOnline(false);
	auto &tasks = g_dispatcher().scheduledTasksRef;
	std::unordered_set<uint64_t> previous;
	for (const auto &[id, task] : tasks) previous.insert(id);

	for (const bool committed : { false, true }) {
		const auto transfer = PendingSettlements::newOperation();
		const auto fill = PendingSettlements::newOperation();
		PendingSettlements::hold(guid, transfer);
		PendingSettlements::hold(guid, fill);
		const auto calls = std::make_shared<int>(0);
		g_game().reloadSettlementPlayers(fill, { player }, offer, [calls, committed]() -> std::optional<bool> {
			if (++*calls == 1) return std::nullopt;
			return committed;
		});

		for (int round = 1; round <= 2; ++round) {
			const auto next = std::ranges::find_if(tasks, [&previous](const auto &entry) {
				return !previous.contains(entry.first) && entry.second && entry.second->getContext() == "Game::reconcileMarketOffer";
			});
			ASSERT_NE(next, tasks.end());
			const auto pending = next->second;
			tasks.erase(next);
			pending->execute();
			EXPECT_EQ(*calls, round);
			EXPECT_EQ(g_game().unresolvedMarketOffers_.contains(offer), round == 1);
			EXPECT_TRUE(PendingSettlements::has(guid));
		}
		EXPECT_EQ(tasks.size(), previous.size());
		PendingSettlements::release(guid, transfer);
		EXPECT_FALSE(PendingSettlements::has(guid));
	}
}

// ---------------------------------------------------------------------------
// C6: dispatcher ThreadTask slots (I-life-dispatcher-threadslots)
// ---------------------------------------------------------------------------

TEST(InvariantDispatcherSlotsTest, Holds_I_life_dispatcher_threadslots) {
	// More simultaneous producers than the old pool size + 4. Keep them alive
	// across registration and a real dispatcher sweep so no slot can be reused.
	ThreadPool pool(g_logger(), 2);
	const auto dispatcher = std::make_shared<Dispatcher>(pool);
	auto* initial = dispatcher->getThreadTask();
	ASSERT_TRUE(dispatcher->addEvent([] {}, "slots:initial"));
	dispatcher->mergeEvents();

	constexpr size_t count = 10;
	const auto slots = std::make_shared<std::array<Dispatcher::ThreadTask*, count>>();
	const auto start = std::make_shared<std::latch>(1);
	const auto ready = std::make_shared<std::latch>(count);
	const auto finish = std::make_shared<std::latch>(1);
	std::vector<std::jthread> producers;
	for (size_t i = 0; i < count; ++i) {
		producers.emplace_back([dispatcher, slots, start, ready, finish, i] {
			start->wait();
			(*slots)[i] = dispatcher->getThreadTask();
			EXPECT_TRUE(dispatcher->addEvent([] {}, "slots:event", 0, DispatcherLane::WorldCommit, i + 1));
			EXPECT_TRUE(dispatcher->addWalkEvent([] {}, 0, i + 1));
			EXPECT_NE(dispatcher->scheduleEvent(50, [] {}, "slots:timer"), 0);
			ready->count_down();
			finish->wait();
			EXPECT_EQ(dispatcher->getThreadTask(), (*slots)[i]);
		});
	}
	start->count_down();
	while (!ready->try_wait()) {
		dispatcher->mergeEvents();
		std::this_thread::yield();
	}
	dispatcher->mergeEvents();
	finish->count_down();
	producers.clear();

	std::unordered_set<Dispatcher::ThreadTask*> unique(slots->begin(), slots->end());
	EXPECT_EQ(unique.size(), count);
	EXPECT_FALSE(unique.contains(initial));
	EXPECT_EQ(dispatcher->getThreadTask(), initial);
	EXPECT_EQ(dispatcher->threads.size(), count + 1);
	EXPECT_EQ(dispatcher->m_tasks[static_cast<size_t>(DispatcherLane::WorldCommit)].size(), count + 1);
	EXPECT_EQ(dispatcher->m_tasks[static_cast<size_t>(DispatcherLane::PlayerWalk)].size(), count);
	EXPECT_EQ(dispatcher->scheduledTasks.size(), count);
	EXPECT_EQ(dispatcher->scheduledTasksRef.size(), count);
}

TEST(InvariantDispatcherSlotsTest, ReusesSlotsAfterProducerExit) {
	const auto dispatcher = std::make_shared<Dispatcher>(g_threadPool());
	// Recycle before the first sweep. Retired producers' work must still be
	// pending and each callback must survive exactly once, in insertion order.
	const auto executed = std::make_shared<std::vector<size_t>>();
	constexpr size_t rounds = 32;
	for (size_t i = 0; i < rounds; ++i) {
		std::jthread producer([dispatcher, executed, i] {
			EXPECT_TRUE(dispatcher->addEvent([executed, i] { executed->push_back(i); }, "slots:retired"));
		});
	}
	EXPECT_EQ(dispatcher->threads.size(), 1);
	dispatcher->checkPendingTasks();
	EXPECT_TRUE(dispatcher->hasPendingTasks.load());
	dispatcher->mergeEvents();
	auto &tasks = dispatcher->m_tasks[static_cast<size_t>(DispatcherLane::WorldCommit)];
	for (auto &task : tasks) {
		dispatcher->releaseDispatcherSlot(task);
		EXPECT_TRUE(task.execute());
	}
	tasks.clear();
	dispatcher->mergeEvents();
	EXPECT_TRUE(tasks.empty());
	ASSERT_EQ(executed->size(), rounds);
	for (size_t i = 0; i < rounds; ++i) {
		EXPECT_EQ((*executed)[i], i);
	}
}

TEST(InvariantDispatcherSlotsTest, SameAddressReplacementBindsFreshQueue) {
	// The TLS cache outlives these dispatchers. Alternate between two live
	// instances and reconstruct one of them in exactly the same storage.
	auto storage = std::make_unique<std::optional<Dispatcher>>();
	auto &first = storage->emplace(g_threadPool());
	auto* slot = first.getThreadTask();
	auto peer = std::make_unique<Dispatcher>(g_threadPool());
	EXPECT_NE(peer->getThreadTask(), slot);
	EXPECT_EQ(first.getThreadTask(), slot);
	EXPECT_EQ(first.threads.size(), 1);
	auto &replacement = storage->emplace(g_threadPool());
	ASSERT_TRUE(replacement.addEvent([] {}, "slots:replacement"));
	replacement.mergeEvents();
	ASSERT_EQ(replacement.threads.size(), 1);
	EXPECT_EQ(replacement.getThreadTask(), replacement.threads.front().get());
	EXPECT_EQ(replacement.m_tasks[static_cast<size_t>(DispatcherLane::WorldCommit)].size(), 1);
}

TEST(InvariantDispatcherSlotsTest, ConcurrentEventIdsRemainUnique) {
	constexpr size_t count = 8;
	constexpr size_t rounds = 1024;
	constexpr size_t cancelPerRow = rounds / 4;
	const auto dispatcher = std::make_shared<Dispatcher>(g_threadPool());
	const auto ids = std::make_shared<std::array<std::array<uint64_t, rounds>, count>>();
	const auto ready = std::make_shared<std::latch>(count);
	const auto published = std::make_shared<std::latch>(count);
	std::vector<std::jthread> producers;
	for (size_t i = 0; i < count; ++i) {
		producers.emplace_back([dispatcher, ids, ready, published, i] {
			ready->arrive_and_wait();
			for (size_t j = 0; j < rounds; ++j) {
				if (j == cancelPerRow) {
					published->arrive_and_wait();
				}
				auto task = std::make_shared<Task>([] {}, "slots:id", 50);
				const auto id = dispatcher->scheduleEvent(task);
				(*ids)[i][j] = id;
				EXPECT_EQ(task->getId(), id);
				// The first quarter is fully published. Two producers cancel each
				// timer in it while others keep growing the index past reserve(2000).
				if (j >= cancelPerRow && j < 2 * cancelPerRow) {
					dispatcher->stopEvent((*ids)[i][j - cancelPerRow]);
					dispatcher->stopEvent((*ids)[(i + 1) % count][j - cancelPerRow]);
				}
			}
		});
	}
	producers.clear();
	std::unordered_set<uint64_t> unique;
	for (const auto &row : *ids) {
		unique.insert(row.begin(), row.end());
		for (size_t j = 0; j < rounds; ++j) {
			EXPECT_EQ(dispatcher->scheduledTasksRef.contains(row[j]), j >= cancelPerRow);
		}
	}
	EXPECT_FALSE(unique.contains(0));
	EXPECT_EQ(unique.size(), count * rounds);
	constexpr size_t remaining = count * (rounds - cancelPerRow);
	EXPECT_EQ(dispatcher->scheduledTasksRef.size(), remaining);
	EXPECT_EQ(dispatcher->reservedLaneSlots[static_cast<size_t>(DispatcherLane::WorldCommit)].size(), remaining);
	dispatcher->mergeEvents();
	EXPECT_EQ(dispatcher->scheduledTasks.size(), count * rounds);
	const auto canceled = std::count_if(dispatcher->scheduledTasks.begin(), dispatcher->scheduledTasks.end(), [](const auto &task) { return task->isCanceled(); });
	EXPECT_EQ(static_cast<size_t>(canceled), count * cancelPerRow);

	// Cancellation during a running cycle must not destroy its captures on the
	// other thread. It must still prevent rearming and release admission once.
	const auto timer = std::make_shared<Dispatcher>(g_threadPool());
	const auto cycleId = std::make_shared<uint64_t>();
	auto token = std::make_shared<int>(0);
	const std::weak_ptr<int> witness = token;
	*cycleId = timer->cycleEvent(0, [owner = std::weak_ptr<Dispatcher>(timer), cycleId, keep = std::move(token)] {
		const auto active = owner.lock();
		ASSERT_TRUE(active);
		const std::weak_ptr<int> inFlight = keep;
		std::jthread cancel([active, id = *cycleId] { active->stopEvent(id); });
		cancel.join();
		EXPECT_FALSE(inFlight.expired());
	}, "slots:running");
	ASSERT_NE(*cycleId, 0);
	timer->mergeEvents();
	timer->promoteScheduledEvents();
	constexpr auto lane = static_cast<size_t>(DispatcherLane::WorldCommit);
	auto &readyTasks = timer->m_tasks[lane];
	ASSERT_EQ(readyTasks.size(), 1);
	ASSERT_FALSE(witness.expired());
	const auto previous = Dispatcher::dispacherContext;
	EXPECT_TRUE(readyTasks.front().execute());
	Dispatcher::dispacherContext = previous;
	EXPECT_TRUE(witness.expired());
	EXPECT_TRUE(timer->scheduledTasksRef.empty());
	EXPECT_TRUE(timer->scheduledTasks.empty());
	EXPECT_EQ(timer->reservedLaneSlots[lane].size(), 0);
}

// ---------------------------------------------------------------------------
// C12: static registries not drained at shutdown
//      (I-life-zones-static-registry, I-life-decay-static-retention)
// ---------------------------------------------------------------------------

// These two tests run LAST: Game::shutdown() flips the dispatcher's
// shuttingDown flag for the rest of the process.

// AGENTS static-ownership gate: global owners of gameplay objects provide an
// explicit idempotent drain during controlled shutdown. Zone::clearZones()
// existed but Game::shutdown() never called it; it is now part of shutdown.
TEST(InvariantShutdownDrainTest, Holds_I_life_zones_static_registry) {
	auto zone = Zone::addZone("inv-shutdown-drain-zone");
	ASSERT_NE(zone, nullptr) << "test zone must register";
	zone->addPosition(Position(30001, 30002, 7));
	ASSERT_FALSE(Zone::zonesByPosition.empty()) << "precondition: the registry holds the zone position";

	g_game().shutdown();

	EXPECT_TRUE(Zone::zonesByPosition.empty())
		<< "Game::shutdown left " << Zone::zonesByPosition.size()
		<< " position buckets in Zone::zonesByPosition: the registry and its retained zones are destroyed after main";
	Zone::zones.clear();
	Zone::zonesByID.clear();
	Zone::zonesByPosition.clear();
}

// Same gate for Decay: decayMap retained shared_ptr<Item> entries through
// shutdown; Game::shutdown now drains the registry via Decay::drainForShutdown.
TEST(InvariantShutdownDrainTest, Holds_I_life_decay_static_retention) {
	auto &items = Item::items.getItems();
	registerItemType(INV_DECAY_ITEM_ID);
	items[INV_DECAY_ITEM_ID].decayTo = INV_DECAY_TARGET_ID;
	items[INV_DECAY_ITEM_ID].decayTime = 1000;
	registerItemType(INV_DECAY_TARGET_ID);

	auto container = std::make_shared<Container>(INV_CONTAINER_ID, 20);
	items[INV_CONTAINER_ID].maxItems = 20;
	container->setParent(VirtualCylinder::virtualCylinder);

	auto item = Item::CreateItem(INV_DECAY_ITEM_ID);
	ASSERT_NE(item, nullptr);
	container->addThing(item);
	item->setAttribute(ItemAttribute_t::DURATION, int64_t { 3600000 });
	g_decay().startDecay(item);
	ASSERT_FALSE(g_decay().decayMap.empty()) << "precondition: an item is enrolled in the decay map";

	g_game().shutdown();

	EXPECT_TRUE(g_decay().decayMap.empty())
		<< "Decay::decayMap still holds " << g_decay().decayMap.size()
		<< " timestamps after Game::shutdown: enrolled items are freed during static destruction";
}
