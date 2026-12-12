#include "settlement_player_fixture.hpp"

#include "enums/account_coins.hpp"
#include "game/game.hpp"
#include "lib/logging/in_memory_logger.hpp"

namespace {
class StoreCoinRedemption : public test::SettlementPlayerFixture {
protected:
	std::shared_ptr<Item> token;

	void SetUp() override {
		ASSERT_NO_FATAL_FAILURE(SettlementPlayerFixture::SetUp());
		token = Item::CreateItem(ITEM_STORE_COIN, 7);
		ASSERT_TRUE(token);
		ASSERT_EQ(token->getItemCount(), 7u);
		backpack->internalAddThing(token);
		ASSERT_TRUE(IOLoginDataSave::savePlayerItem(sender));
	}

	void expectInventoryRows(uint32_t remaining) {
		bool read = false;
		const auto rows = db.storeQuery(fmt::format(
			"SELECT pid, sid, itemtype, count FROM player_items WHERE player_id={} ORDER BY sid", senderId), read);
		ASSERT_TRUE(read) << "Inventory SELECT failed for player " << senderId;
		ASSERT_TRUE(rows) << "No persisted inventory for player " << senderId;
		EXPECT_EQ(rows->getNumber<uint32_t>("pid"), static_cast<uint32_t>(CONST_SLOT_BACKPACK));
		EXPECT_EQ(rows->getNumber<uint16_t>("itemtype"), ITEM_BACKPACK);
		EXPECT_EQ(rows->getNumber<uint32_t>("count"), 1u);
		const auto bagId = rows->getNumber<uint32_t>("sid");
		if (remaining) {
			ASSERT_TRUE(rows->next()) << "Missing Store Coins in backpack " << bagId;
			EXPECT_EQ(rows->getNumber<uint32_t>("pid"), bagId);
			EXPECT_EQ(rows->getNumber<uint16_t>("itemtype"), ITEM_STORE_COIN);
			EXPECT_EQ(rows->getNumber<uint32_t>("count"), remaining);
		}
		EXPECT_FALSE(rows->next());
	}

	void expectDurableState(uint32_t balance, uint32_t remaining, uint32_t credits) {
		const auto wallet = db.storeQuery("SELECT coins, coins_transferable FROM accounts WHERE id=91");
		ASSERT_TRUE(wallet);
		EXPECT_EQ(wallet->getNumber<uint32_t>("coins"), 0u);
		EXPECT_EQ(wallet->getNumber<uint32_t>("coins_transferable"), balance);
		const auto receipt = db.storeQuery("SELECT COUNT(*) AS entries, COALESCE(SUM(amount),0) AS total FROM coins_transactions WHERE account_id=91");
		ASSERT_TRUE(receipt);
		EXPECT_EQ(receipt->getNumber<uint32_t>("entries"), credits);
		EXPECT_EQ(receipt->getNumber<uint32_t>("total"), credits * 7u);

		expectInventoryRows(remaining);
		const auto playerRow = db.storeQuery("SELECT id FROM players WHERE id=81");
		ASSERT_TRUE(playerRow);
		const auto reloaded = std::make_shared<Player>(nullptr);
		reloaded->setGUID(senderId);
		const auto &logger = dynamic_cast<const InMemoryLogger &>(g_logger());
		const auto firstEntry = logger.logCount();
		IOLoginDataLoad::loadPlayerInventoryItems(reloaded, playerRow);
		const auto bag = reloaded->getInventoryItem(CONST_SLOT_BACKPACK);
		std::string diagnostics;
		for (auto i = firstEntry; i < logger.logCount(); ++i) {
			diagnostics += logger.getLogEntry(i).second + "\n";
		}
		ASSERT_TRUE(bag && bag->getContainer()) << diagnostics;
		EXPECT_EQ(bag->getContainer()->getItemTypeCount(ITEM_STORE_COIN), remaining);
	}
};
}

TEST_F(StoreCoinRedemption, BusyCharacterKeepsTokenThenReceivesOneTransferableCredit) {
	PendingSettlements::hold(senderId, operation);
	EXPECT_FALSE(g_game().redeemStoreCoin(sender, token).has_value());
	EXPECT_EQ(token->getParent(), backpack);
	expectDurableState(25, 7, 0);
	PendingSettlements::release(senderId, operation);

	const auto amount = g_game().redeemStoreCoin(sender, token);
	ASSERT_TRUE(amount.has_value());
	EXPECT_EQ(*amount, 7u);
	EXPECT_TRUE(backpack->empty());
	EXPECT_FALSE(token->getParent());
	EXPECT_FALSE(g_game().redeemStoreCoin(sender, token).has_value());
	EXPECT_FALSE(PendingSettlements::has(senderId));
	expectDurableState(32, 0, 1);
	const auto receipt = db.storeQuery("SELECT type, coin_type FROM coins_transactions WHERE account_id=91");
	ASSERT_TRUE(receipt);
	EXPECT_EQ(receipt->getNumber<CoinTransactionType>("type"), CoinTransactionType::Add);
	EXPECT_EQ(receipt->getNumber<CoinType>("coin_type"), CoinType::Transferable);
}

TEST_F(StoreCoinRedemption, AlreadyCreditedTokenIsConsumedWithoutASecondReceipt) {
	token->setCustomAttribute("storeCoinsCredited", true);
	const auto amount = g_game().redeemStoreCoin(sender, token);
	ASSERT_TRUE(amount.has_value());
	EXPECT_EQ(*amount, 0u);
	EXPECT_TRUE(backpack->empty());
	EXPECT_FALSE(PendingSettlements::has(senderId));
	expectDurableState(25, 0, 0);
}

TEST_F(StoreCoinRedemption, FailedReceiptRollsBackCreditAndRestoresTokenOnReload) {
	ASSERT_TRUE(db.executeQuery("ALTER TABLE coins_transactions ADD CHECK (amount <> 7)"));
	ASSERT_NO_FATAL_FAILURE(expectInventoryRows(7));
	// The SQL fixture is detached from the world. Recovery discards the
	// failed session, with no map entry or network client to remove.
	sender->setRemoved();
	EXPECT_FALSE(g_game().redeemStoreCoin(sender, token).has_value());
	EXPECT_TRUE(sender->isPersistenceDiscarded());
	EXPECT_FALSE(PendingSettlements::has(senderId));
	expectDurableState(25, 7, 0);
}
