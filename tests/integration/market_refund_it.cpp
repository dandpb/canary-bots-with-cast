#include "creatures/players/player.hpp"
#include "database/database.hpp"
#include "game/bank/pending_settlements.hpp"
#include "game/game.hpp"
#include "io/iomarket.hpp"

#include <gtest/gtest.h>

namespace {
class MarketRefund : public testing::Test {
protected:
	Database &database = g_database();
	MarketOfferEx offer;

	void SetUp() override {
		ASSERT_TRUE(database.executeQuery("CREATE TEMPORARY TABLE players (id INT PRIMARY KEY, balance BIGINT UNSIGNED) ENGINE=InnoDB"));
		ASSERT_TRUE(database.executeQuery(
			"CREATE TEMPORARY TABLE market_offers (id INT PRIMARY KEY, player_id INT, amount INT, "
			"price BIGINT UNSIGNED, sale INT, itemtype INT) ENGINE=InnoDB"));
		ASSERT_TRUE(database.executeQuery(
			"CREATE TEMPORARY TABLE market_history (id INT AUTO_INCREMENT PRIMARY KEY, player_id INT UNIQUE, "
			"sale INT, itemtype INT, amount INT, price BIGINT UNSIGNED, expires_at BIGINT, inserted BIGINT, state INT, tier INT) ENGINE=InnoDB"));
		ASSERT_TRUE(database.executeQuery("INSERT INTO players VALUES (7,100)"));
		ASSERT_TRUE(database.executeQuery("INSERT INTO market_offers VALUES (1,7,4,3,0,9)"));
		offer.id = 1;
		offer.playerId = 7;
		offer.amount = 4;
		offer.price = 3;
		offer.type = MARKETACTION_BUY;
		offer.itemId = 9;
	}

	void TearDown() override {
		EXPECT_TRUE(database.executeQuery("DROP TEMPORARY TABLE IF EXISTS market_history, market_offers, players"));
	}

	void expectUnchangedOffer() {
		const auto balance = database.storeQuery("SELECT balance FROM players WHERE id=7");
		const auto active = database.storeQuery("SELECT amount FROM market_offers WHERE id=1");
		ASSERT_TRUE(balance && active);
		EXPECT_EQ(balance->getNumber<uint64_t>("balance"), 100);
		EXPECT_EQ(active->getNumber<uint16_t>("amount"), 4);
	}
};
}

TEST_F(MarketRefund, ExpiryRejectsAStaleAmountAndRefundsOnlyWhatRemains) {
	offer.amount = 10;
	EXPECT_FALSE(g_game().refundMarketOffer(offer, nullptr, OFFERSTATE_EXPIRED));
	expectUnchangedOffer();

	offer.amount = 4;
	ASSERT_TRUE(g_game().refundMarketOffer(offer, nullptr, OFFERSTATE_EXPIRED));
	EXPECT_FALSE(database.storeQuery("SELECT id FROM market_offers WHERE id=1"));
	const auto balance = database.storeQuery("SELECT balance FROM players WHERE id=7");
	const auto history = database.storeQuery("SELECT id, amount, state FROM market_history WHERE player_id=7");
	ASSERT_TRUE(balance && history);
	EXPECT_EQ(balance->getNumber<uint64_t>("balance"), 112);
	EXPECT_EQ(history->getNumber<uint16_t>("amount"), 4);
	EXPECT_EQ(history->getNumber<MarketOfferState_t>("state"), OFFERSTATE_EXPIRED);
	EXPECT_EQ(IOMarket::fillCommitted(history->getNumber<uint64_t>("id")), true);
}

TEST_F(MarketRefund, FailedHistoryWriteLeavesTheOfferAndRefundUntouched) {
	ASSERT_TRUE(database.executeQuery("INSERT INTO market_history (player_id) VALUES (7)"));
	const auto owner = std::make_shared<Player>();
	owner->setGUID(7);
	owner->setBankBalance(100);

	EXPECT_FALSE(g_game().refundMarketOffer(offer, owner, OFFERSTATE_CANCELLED));
	expectUnchangedOffer();
	EXPECT_EQ(owner->getBankBalance(), 100);
}

TEST_F(MarketRefund, AnotherPendingOperationBlocksExpiryWithoutConsumingTheOffer) {
	const auto operation = PendingSettlements::newOperation();
	PendingSettlements::hold(offer.playerId, operation);
	EXPECT_FALSE(g_game().refundMarketOffer(offer, nullptr, OFFERSTATE_EXPIRED));
	PendingSettlements::release(offer.playerId, operation);
	expectUnchangedOffer();

	ASSERT_TRUE(g_game().refundMarketOffer(offer, nullptr, OFFERSTATE_EXPIRED));
	EXPECT_FALSE(g_game().refundMarketOffer(offer, nullptr, OFFERSTATE_EXPIRED));
	const auto row = database.storeQuery("SELECT balance FROM players WHERE id=7");
	ASSERT_TRUE(row);
	EXPECT_EQ(row->getNumber<uint64_t>("balance"), 112);
}

TEST_F(MarketRefund, CreationAndFillReceiptsSurviveRechecksWithoutReplayingTheSale) {
	ASSERT_TRUE(database.executeQuery(
		"ALTER TABLE market_offers MODIFY COLUMN id INT AUTO_INCREMENT, ADD COLUMN created BIGINT, "
		"ADD COLUMN anonymous INT, ADD COLUMN tier INT"));
	offer.id = IOMarket::createOffer(7, MARKETACTION_BUY, 9, 4, 3, 0, false);
	ASSERT_NE(offer.id, 0);
	EXPECT_EQ(IOMarket::offerCreated(offer.id), true);
	uint64_t history = 0;
	ASSERT_TRUE(DBTransaction::executeWithinTransaction([&] {
		if (!IOMarket::lockFillOffer(offer)) return false;
		history = IOMarket::writeFill(offer, 8, 2);
		return history != 0;
	}));
	for (int retry = 0; retry < 2; ++retry) {
		EXPECT_EQ(IOMarket::fillCommitted(history), true);
		EXPECT_FALSE(IOMarket::lockFillOffer(offer));
		const auto remaining = database.storeQuery(fmt::format("SELECT amount FROM market_offers WHERE id={}", offer.id));
		ASSERT_TRUE(remaining);
		EXPECT_EQ(remaining->getNumber<uint16_t>("amount"), 2);
		const auto entries = database.storeQuery("SELECT COUNT(*) AS n FROM market_history WHERE amount=2 AND price=3 AND player_id IN (7,8)");
		ASSERT_TRUE(entries);
		EXPECT_EQ(entries->getNumber<uint32_t>("n"), 2);
	}
}

TEST_F(MarketRefund, RolledBackFillHasNoReceiptAndLeavesEscrowIntact) {
	uint64_t history = 0;
	ASSERT_FALSE(DBTransaction::executeWithinTransaction([&] {
		if (IOMarket::lockFillOffer(offer)) history = IOMarket::writeFill(offer, 8, 4);
		return false;
	}));
	ASSERT_NE(history, 0);
	EXPECT_EQ(IOMarket::fillCommitted(history), false);
	expectUnchangedOffer();
}
