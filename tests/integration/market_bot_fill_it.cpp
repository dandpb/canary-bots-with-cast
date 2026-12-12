#include "game/settlement_player_fixture.hpp"

#include "game/game.hpp"
#include "io/iomarket.hpp"
#include "items/containers/inbox/inbox.hpp"
#include "items/items.hpp"

#include <limits>

namespace {
class BotMarketFill : public test::SettlementPlayerFixture {
protected:
	static constexpr uint64_t maxBalance = std::numeric_limits<uint64_t>::max();
	static constexpr uint32_t botId = 65001;
	static constexpr uint16_t itemId = 3028; // small diamond
	std::shared_ptr<Player> bot;
	uint32_t offerId = 0;

	void SetUp() override {
		ASSERT_NO_FATAL_FAILURE(SettlementPlayerFixture::SetUp());
		for (const auto table : { "market_offers", "market_history" }) {
			ASSERT_TRUE(db.executeQuery(fmt::format("CREATE TEMPORARY TABLE settlement_shape LIKE {}", table)));
			ASSERT_TRUE(db.executeQuery(fmt::format("CREATE TEMPORARY TABLE {} LIKE settlement_shape", table)));
			ASSERT_TRUE(db.executeQuery("DROP TEMPORARY TABLE settlement_shape"));
		}
		ASSERT_TRUE(Item::items[itemId].stackable && Item::items[itemId].wareId);
		ASSERT_TRUE(db.executeQuery("INSERT INTO players (id,name,balance,conditions) VALUES (65001,'Market Bot',100,'')"));
		bot = std::make_shared<Player>(nullptr);
		bot->setGUID(botId);
		bot->setName("Market Bot");
		bot->setGroup(std::make_shared<Group>());
		bot->setBotPlayer(true);
		bot->setBankBalance(100);
		bot->setOnline(true);
		bot->setID();
		sender->setID();
		g_game().addPlayer(bot);
		g_game().addPlayer(sender);
	}

	void TearDown() override {
		if (bot) {
			g_game().removePlayer(bot);
			g_game().removePlayer(sender);
		}
		EXPECT_TRUE(db.executeQuery("DROP TEMPORARY TABLE IF EXISTS market_offers, market_history"));
		SettlementPlayerFixture::TearDown();
	}

	void prepareSale(uint64_t balance, uint16_t held = 1, uint16_t amount = 1, uint64_t price = 40) {
		sender->setBankBalance(balance);
		ASSERT_TRUE(db.executeQuery(fmt::format("UPDATE players SET balance={} WHERE id={}", balance, senderId)));
		offerId = IOMarket::createOffer(senderId, MARKETACTION_SELL, itemId, amount, price, 0, false);
		ASSERT_NE(offerId, 0u);
		const auto inbox = bot->getInbox();
		ASSERT_TRUE(inbox);
		if (held) {
			const auto item = Item::CreateItem(itemId, held);
			ASSERT_TRUE(item);
			inbox->internalAddThing(item);
		}
		ASSERT_EQ(inbox->getItemTypeCount(itemId), held);
	}

	void expectState(uint64_t sellerBalance, uint64_t botBalance, uint32_t diamonds, uint16_t remaining) {
		EXPECT_EQ(sender->getBankBalance(), sellerBalance);
		EXPECT_EQ(bot->getBankBalance(), botBalance);
		EXPECT_EQ(bot->getInbox()->getItemTypeCount(itemId), diamonds);
		const auto seller = db.storeQuery("SELECT balance FROM players WHERE id=81");
		ASSERT_TRUE(seller);
		EXPECT_EQ(seller->getNumber<uint64_t>("balance"), sellerBalance);
		const auto offer = IOMarket::getOfferById(offerId);
		EXPECT_EQ(offer.id, remaining ? offerId : 0u);
		if (remaining) {
			EXPECT_EQ(offer.itemId, itemId);
			EXPECT_EQ(offer.amount, remaining);
			const auto buyer = db.storeQuery("SELECT balance FROM players WHERE id=65001");
			ASSERT_TRUE(buyer);
			EXPECT_EQ(buyer->getNumber<uint64_t>("balance"), botBalance);
		}
		const auto history = db.storeQuery("SELECT COUNT(*) AS entries FROM market_history");
		ASSERT_TRUE(history);
		EXPECT_EQ(history->getNumber<uint32_t>("entries"), remaining ? 0u : 2u);
		EXPECT_FALSE(PendingSettlements::has(senderId));
		EXPECT_FALSE(PendingSettlements::has(botId));
	}
};
}

TEST_F(BotMarketFill, SellerOverflowLeavesEscrowAndExistingStackUntouched) {
	ASSERT_NO_FATAL_FAILURE(prepareSale(maxBalance - 25));
	EXPECT_FALSE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	expectState(maxBalance - 25, 100, 1, 1);
}

TEST_F(BotMarketFill, OverflowingQuantityTimesPriceCannotBuyAtWrappedPrice) {
	ASSERT_NO_FATAL_FAILURE(prepareSale(25, 1, 2, maxBalance / 2 + 2));
	EXPECT_FALSE(g_game().botAcceptMarketOffer(botId, offerId, 2));
	expectState(25, 100, 1, 2);
}

TEST_F(BotMarketFill, ExactMaximumPaysOnceAndMergesTheItem) {
	ASSERT_NO_FATAL_FAILURE(prepareSale(maxBalance - 40));
	bot->getInbox()->setMaxInboxItems(1);
	ASSERT_EQ(bot->getInbox()->getRemainingItemCapacity(), 0u);
	EXPECT_TRUE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	EXPECT_FALSE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	expectState(maxBalance, 60, 2, 0);
	EXPECT_EQ(bot->getInbox()->size(), 1u);
}

TEST_F(BotMarketFill, EmptyInboxReceivesOneNewStack) {
	ASSERT_NO_FATAL_FAILURE(prepareSale(25, 0));
	EXPECT_TRUE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	expectState(65, 60, 1, 0);
}

TEST_F(BotMarketFill, FailedHistoryWriteRevertsExistingStackBeforeRetry) {
	ASSERT_NO_FATAL_FAILURE(prepareSale(25));
	ASSERT_TRUE(db.executeQuery("ALTER TABLE market_history ADD CONSTRAINT fail_fill CHECK (amount=0)"));
	EXPECT_FALSE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	expectState(25, 100, 1, 1);

	ASSERT_TRUE(db.executeQuery("ALTER TABLE market_history DROP CONSTRAINT fail_fill"));
	EXPECT_TRUE(g_game().botAcceptMarketOffer(botId, offerId, 1));
	expectState(65, 60, 2, 0);
}

TEST_F(BotMarketFill, RetryRestoresBothPartiallyMergedAndNewStack) {
	const auto stackSize = Item::items[itemId].stackSize;
	ASSERT_GT(stackSize, 1u);
	ASSERT_NO_FATAL_FAILURE(prepareSale(25, stackSize - 1, 2));
	const auto inbox = bot->getInbox();
	const auto first = inbox->getItemList().front();
	ASSERT_TRUE(db.executeQuery("ALTER TABLE market_history ADD CONSTRAINT fail_fill CHECK (amount=0)"));
	EXPECT_FALSE(g_game().botAcceptMarketOffer(botId, offerId, 2));
	expectState(25, 100, stackSize - 1, 2);
	EXPECT_EQ(inbox->size(), 1u);
	EXPECT_EQ(first->getItemCount(), stackSize - 1u);

	ASSERT_TRUE(db.executeQuery("ALTER TABLE market_history DROP CONSTRAINT fail_fill"));
	EXPECT_TRUE(g_game().botAcceptMarketOffer(botId, offerId, 2));
	expectState(105, 20, stackSize + 1u, 0);
	EXPECT_EQ(inbox->size(), 2u);
	EXPECT_EQ(first->getItemCount(), stackSize);
}
