#include "settlement_player_fixture.hpp"

#include "game/game.hpp"
#include "game/scheduling/save_manager.hpp"
#include "items/containers/inbox/inbox.hpp"
#include "items/containers/mailbox/mailbox.hpp"
#include "items/tile.hpp"

#include <chrono>
#include <thread>

namespace {
class MailboxDelivery : public test::SettlementPlayerFixture {
protected:
	static constexpr uint32_t recipientId = 82;
	static constexpr uint16_t mailboxId = 3501;
	std::shared_ptr<Container> parcel;
	std::shared_ptr<DynamicTile> tile;
	std::shared_ptr<Item> moved;

	void SetUp() override {
		ASSERT_NO_FATAL_FAILURE(SettlementPlayerFixture::SetUp());
		ASSERT_TRUE(db.executeQuery("INSERT INTO players (id, name, conditions) VALUES (82,'Postal Receiver','')"));

		tile = std::make_shared<DynamicTile>(100, 100, 7);
		const auto ground = Item::CreateItem(106);
		ASSERT_TRUE(ground);
		tile->setGround(ground);
		tile->internalAddThing(0, Item::CreateItem(mailboxId));
		ASSERT_TRUE(tile->getMailbox());

		parcel = Container::create(ITEM_PARCEL);
		ASSERT_TRUE(parcel);
		const auto label = Item::CreateItem(ITEM_LABEL);
		ASSERT_TRUE(label);
		label->setAttribute(ItemAttribute_t::TEXT, std::string(" Postal Receiver \nThais"));
		parcel->internalAddThing(label);
		parcel->internalAddThing(Item::CreateItem(ITEM_GOLD_COIN, 7));
		backpack->internalAddThing(parcel);
		ASSERT_TRUE(IOLoginDataSave::savePlayerItem(sender));
	}

	void TearDown() override {
		PendingSettlements::release(recipientId, operation);
		SettlementPlayerFixture::TearDown();
	}

	ReturnValue send() {
		return g_game().internalMoveItem(backpack, tile, INDEX_WHEREEVER, parcel, 1, &moved, 0, sender);
	}

	void expectRefusal() {
		EXPECT_NE(send(), RETURNVALUE_NOERROR);
		EXPECT_FALSE(moved);
		EXPECT_EQ(parcel->getID(), ITEM_PARCEL);
		EXPECT_EQ(parcel->getParent(), backpack);
		EXPECT_EQ(backpack->getThingIndex(parcel), 0);
		EXPECT_EQ(tile->getThingIndex(parcel), -1);
		EXPECT_EQ(parcel->getItemTypeCount(ITEM_GOLD_COIN), 7u);
		EXPECT_TRUE(db.storeQuery(fmt::format("SELECT sid FROM player_items WHERE player_id=81 AND itemtype={}", ITEM_PARCEL)));
		EXPECT_FALSE(db.storeQuery("SELECT sid FROM player_inboxitems WHERE player_id=82"));
	}
};
}

TEST_F(MailboxDelivery, PendingRecipientKeepsParcelUntilRetryAndReloadOfBothInventories) {
	PendingSettlements::hold(recipientId, operation);
	expectRefusal();
	const auto blocked = std::make_shared<Player>(nullptr);
	EXPECT_FALSE(IOLoginData::loadPlayerByName(blocked, "Postal Receiver"));
	EXPECT_FALSE(IOLoginData::loadPlayerById(blocked, recipientId));
	EXPECT_EQ(blocked->getGUID(), 0u);
	PendingSettlements::release(recipientId, operation);

	// Preserve existing inbox entries and append the stamped parcel once.
	ASSERT_TRUE(db.executeQuery(fmt::format("INSERT INTO player_inboxitems (player_id, sid, pid, itemtype, count, attributes) VALUES (82,201,0,{},1,'')", ITEM_LETTER_STAMPED)));
	// The seven coins have just left the sender's bank and inbox. The preceding
	// checkpoint must not let those older copies reappear after a restart.
	ASSERT_TRUE(db.executeQuery("UPDATE players SET balance=100 WHERE id=81"));
	ASSERT_TRUE(db.executeQuery(fmt::format("INSERT INTO player_inboxitems (player_id, sid, pid, itemtype, count, attributes) VALUES (81,101,0,{},3,'')", ITEM_GOLD_COIN)));
	sender->setBankBalance(96);
	ASSERT_EQ(send(), RETURNVALUE_NOERROR);
	ASSERT_TRUE(moved);
	EXPECT_EQ(moved->getID(), ITEM_PARCEL_STAMPED);
	EXPECT_TRUE(backpack->empty());
	EXPECT_NE(send(), RETURNVALUE_NOERROR);

	const auto reloadedSender = std::make_shared<Player>(nullptr);
	reloadedSender->setGUID(senderId);
	const auto senderRow = db.storeQuery("SELECT id,balance FROM players WHERE id=81");
	ASSERT_TRUE(senderRow);
	EXPECT_EQ(senderRow->getNumber<uint64_t>("balance"), 96u);
	IOLoginDataLoad::loadPlayerInventoryItems(reloadedSender, senderRow);
	IOLoginDataLoad::loadPlayerInboxItems(reloadedSender, senderRow);
	EXPECT_TRUE(reloadedSender->getInbox()->empty());
	const auto bag = reloadedSender->getInventoryItem(CONST_SLOT_BACKPACK);
	ASSERT_TRUE(bag && bag->getContainer());
	EXPECT_TRUE(bag->getContainer()->empty());

	const auto recipient = std::make_shared<Player>(nullptr);
	recipient->setGUID(recipientId);
	IOLoginDataLoad::loadPlayerInboxItems(recipient, db.storeQuery("SELECT id FROM players WHERE id=82"));
	const auto inbox = recipient->getInbox();
	ASSERT_EQ(inbox->size(), 2u);
	EXPECT_EQ(inbox->getItemTypeCount(ITEM_LETTER_STAMPED), 1u);
	EXPECT_EQ(inbox->getItemTypeCount(ITEM_PARCEL_STAMPED), 1u);
	for (const auto &entry : inbox->getItemList()) {
		if (entry->getID() != ITEM_PARCEL_STAMPED) continue;
		const auto delivered = entry->getContainer();
		ASSERT_TRUE(delivered);
		EXPECT_EQ(delivered->getItemTypeCount(ITEM_LABEL), 1u);
		EXPECT_EQ(delivered->getItemTypeCount(ITEM_GOLD_COIN), 7u);
	}
}

TEST_F(MailboxDelivery, FailedInboxInsertRollsBackSenderInventoryBeforeRemovingOrStamping) {
	ASSERT_TRUE(db.executeQuery("ALTER TABLE player_inboxitems ADD CHECK (player_id <> 82)"));
	expectRefusal();
}

TEST_F(MailboxDelivery, OfflineLetterRetainsTextDateAndAuthorWithoutSendingAnotherParcel) {
	const auto letter = Item::CreateItem(ITEM_LETTER);
	ASSERT_TRUE(letter);
	const std::string text = "Postal Receiver\nSee you in Thais.";
	letter->setAttribute(ItemAttribute_t::TEXT, text);
	letter->setAttribute(ItemAttribute_t::WRITER, sender->getName());
	letter->setAttribute(ItemAttribute_t::DATE, uint32_t { 1234567 });
	backpack->internalAddThing(letter);
	ASSERT_EQ(g_game().internalMoveItem(backpack, tile, INDEX_WHEREEVER, letter, 1, &moved, 0, sender), RETURNVALUE_NOERROR);
	EXPECT_EQ(backpack->getItemTypeCount(ITEM_PARCEL), 1u);
	const auto recipient = std::make_shared<Player>(nullptr);
	recipient->setGUID(recipientId);
	IOLoginDataLoad::loadPlayerInboxItems(recipient, db.storeQuery("SELECT id FROM players WHERE id=82"));
	ASSERT_EQ(recipient->getInbox()->size(), 1u);
	const auto received = recipient->getInbox()->getItemList().front();
	ASSERT_TRUE(received);
	EXPECT_EQ(received->getID(), ITEM_LETTER_STAMPED);
	EXPECT_EQ(received->getAttribute<std::string>(ItemAttribute_t::TEXT), text);
	EXPECT_EQ(received->getAttribute<std::string>(ItemAttribute_t::WRITER), sender->getName());
	EXPECT_EQ(received->getAttribute<uint32_t>(ItemAttribute_t::DATE), 1234567u);
}

TEST_F(MailboxDelivery, LooseParcelStaysInItsOriginalContainerUntilPickedUp) {
	std::static_pointer_cast<Cylinder>(sender)->removeThing(backpack, 1);
	EXPECT_EQ(send(), RETURNVALUE_PUTTHISOBJECTINYOURHAND);
	EXPECT_EQ(parcel->getParent(), backpack);
	EXPECT_EQ(parcel->getID(), ITEM_PARCEL);
	EXPECT_FALSE(db.storeQuery("SELECT sid FROM player_inboxitems WHERE player_id=82"));
}

TEST_F(MailboxDelivery, RetainedSavePreventsAppendingToAnOlderInbox) {
	auto &saves = g_saveManager();
	const auto previous = std::make_shared<Player>(nullptr);
	previous->setGUID(recipientId);
	previous->setBotPlayer(true);
	// Retain a checkpoint without letting a worker use another database connection.
	PendingSettlements::hold(recipientId, operation);
	const bool queued = saves.savePlayer(previous);
	PendingSettlements::release(recipientId, operation);
	EXPECT_TRUE(queued);
	EXPECT_TRUE(saves.hasPendingPlayerSave(recipientId));
	expectRefusal();

	PendingSettlements::hold(recipientId, operation);
	previous->discardPersistence();
	saves.saveBotPosition(recipientId, Position {});
	PendingSettlements::release(recipientId, operation);
	const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
	while (saves.hasPendingPlayerSave(recipientId) && std::chrono::steady_clock::now() < deadline) {
		std::this_thread::sleep_for(std::chrono::milliseconds(1));
	}
	ASSERT_FALSE(saves.hasPendingPlayerSave(recipientId));
	EXPECT_EQ(send(), RETURNVALUE_NOERROR);
}
