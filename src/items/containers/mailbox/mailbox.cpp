/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "items/containers/mailbox/mailbox.hpp"

#include "creatures/players/player.hpp"
#include "database/database.hpp"
#include "game/bank/pending_settlements.hpp"
#include "game/game.hpp"
#include "game/scheduling/save_manager.hpp"
#include "io/functions/iologindata_save_player.hpp"
#include "items/containers/inbox/inbox.hpp"
#include "items/tile.hpp"
#include "map/spectators.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <fmt/format.h>
#endif

namespace {
bool mailBlocked(uint32_t guid) {
	return guid == 0 || PendingSettlements::has(guid) || g_saveManager().hasPendingPlayerSave(guid);
}

void closeMailContainer(const std::shared_ptr<Item> &item) {
	if (const auto tile = item->getTile(); tile && item->getContainer()) {
		for (const auto &spectator : Spectators().find<Player>(tile->getPosition())) {
			spectator->getPlayer()->autoCloseContainers(item->getContainer());
		}
	}
}
}

std::optional<ReturnValue> Mailbox::deliverBeforeMove(const std::shared_ptr<Cylinder> &from, const std::shared_ptr<Cylinder> &to, const std::shared_ptr<Item> &item, std::shared_ptr<Item>* movedItem) {
	std::shared_ptr<Mailbox> mailbox;
	if (const auto tile = to->getTile(); tile && tile.get() == to.get()) {
		// Preserve the tile's priority and ignore containers resting on a mailbox.
		if (tile->hasFlag(TILESTATE_TELEPORT) || tile->hasFlag(TILESTATE_TRASHHOLDER)) return std::nullopt;
		mailbox = tile->getMailbox();
	} else if (const auto target = to->getItem()) {
		mailbox = target->getMailbox();
	}
	if (!mailbox || !canSend(item)) return std::nullopt;

	std::string name;
	if (!mailbox->getReceiver(item, name) || name.empty()) return RETURNVALUE_NOTPOSSIBLE;
	if (const auto player = g_game().getPlayerByName(name)) {
		if (!player->isOnline() || mailBlocked(player->getGUID())) return RETURNVALUE_NOTPOSSIBLE;
		return std::nullopt;
	}
	return deliverOffline(from, item, name, movedItem);
}

ReturnValue Mailbox::deliverOffline(const std::shared_ptr<Cylinder> &from, std::shared_ptr<Item> item, const std::string &name, std::shared_ptr<Item>* movedItem) {
	const auto sender = item->getHoldingPlayer();
	if (!sender) return RETURNVALUE_PUTTHISOBJECTINYOURHAND;
	const auto index = from->getThingIndex(item);
	if (index < 0 || item->getParent() != from || g_saveManager().hasPendingLogout(name)) return RETURNVALUE_NOTPOSSIBLE;

	auto &db = g_database();
	const auto lookup = fmt::format("SELECT `id` FROM `players` WHERE `name` = {} AND `deletion` = 0 AND `save` <> 0", db.escapeString(name));
	const auto row = db.storeQuery(lookup);
	if (!row) return RETURNVALUE_NOTPOSSIBLE;
	const auto guid = row->getNumber<uint32_t>("id");
	const auto senderId = sender->getGUID();
	if (guid == senderId || mailBlocked(guid) || mailBlocked(senderId) || g_game().getPlayerByGUID(guid)) return RETURNVALUE_NOTPOSSIBLE;

	// Stage only this delivery. Never write a partially loaded offline character.
	const auto receiver = std::make_shared<Player>(nullptr);
	receiver->setGUID(guid);
	receiver->setOnline(false);
	const auto inbox = receiver->getInbox();
	const auto allowed = inbox->queryAdd(INDEX_WHEREEVER, item, 1, FLAG_NOLIMIT);
	if (allowed != RETURNVALUE_NOERROR) return allowed;
	const auto staged = item->clone();
	if (!staged) return RETURNVALUE_NOTPOSSIBLE;
	staged->setID(item->getID() + 1);
	inbox->internalAddThing(staged);

	const auto operation = PendingSettlements::newOperation();
	DBTransaction::Outcome outcome;
	{
		const Player::PlayerLock lock(sender);
		// Checkpoint the whole sender, including the bank, depot and inbox that
		// may have supplied this parcel. Only the inventory changes from here.
		if (!sender->isOnline() || sender->isPersistenceDiscarded() || mailBlocked(senderId) || !IOLoginData::savePlayer(sender)) return RETURNVALUE_NOTPOSSIBLE;
		outcome = DBTransaction::executeWithOutcome([&] {
			const auto current = db.storeQuery(lookup + " FOR UPDATE");
			if (!current || current->getNumber<uint32_t>("id") != guid || mailBlocked(guid) || mailBlocked(senderId)) return false;
			if (!db.storeQuery(fmt::format("SELECT `id` FROM `players` WHERE `id` = {} AND `save` <> 0 FOR UPDATE", senderId))) return false;
			return IOLoginDataSave::savePlayerItemExcept(sender, item.get()) && IOLoginDataSave::appendPlayerInbox(receiver);
		});
		// A waiting autosave must see either the post-delivery inventory or
		// a fence that stops it from overwriting a potentially successful COMMIT.
		if (outcome == DBTransaction::Outcome::Committed) {
			closeMailContainer(item);
			from->removeThing(item, item->getItemCount());
		} else if (outcome == DBTransaction::Outcome::Uncertain) {
			PendingSettlements::hold(senderId, operation);
			PendingSettlements::hold(guid, operation);
		}
	}
	if (outcome == DBTransaction::Outcome::Uncertain) {
		// Waiting for the original row lock makes either outcome safe to reload.
		// Never retry the append, even if the first COMMIT reply was lost.
		g_game().reloadSettlementPlayers(operation, { sender, receiver }, 0, [guid]() -> std::optional<bool> {
			const bool settled = DBTransaction::executeWithinTransaction([guid] {
				return g_database().storeQuery(fmt::format("SELECT `id` FROM `players` WHERE `id` = {} FOR UPDATE", guid)) != nullptr;
			});
			return settled ? std::optional { true } : std::nullopt;
		});
	}
	if (outcome != DBTransaction::Outcome::Committed) return RETURNVALUE_NOTPOSSIBLE;

	from->postRemoveNotification(item, inbox, index);
	item->setID(staged->getID());
	if (movedItem) *movedItem = item;
	return RETURNVALUE_NOERROR;
}

ReturnValue Mailbox::queryAdd(int32_t, const std::shared_ptr<Thing> &thing, uint32_t, uint32_t, const std::shared_ptr<Creature> &) {
	const auto &item = thing->getItem();
	if (item && Mailbox::canSend(item)) {
		return RETURNVALUE_NOERROR;
	}
	return RETURNVALUE_NOTPOSSIBLE;
}

ReturnValue Mailbox::queryMaxCount(int32_t, const std::shared_ptr<Thing> &, uint32_t count, uint32_t &maxQueryCount, uint32_t) {
	maxQueryCount = std::max<uint32_t>(1, count);
	return RETURNVALUE_NOERROR;
}

ReturnValue Mailbox::queryRemove(const std::shared_ptr<Thing> &, uint32_t, uint32_t, const std::shared_ptr<Creature> & /*= nullptr */) {
	return RETURNVALUE_NOTPOSSIBLE;
}

std::shared_ptr<Cylinder> Mailbox::queryDestination(int32_t &, const std::shared_ptr<Thing> &, std::shared_ptr<Item> &, uint32_t &) {
	return getMailbox();
}

void Mailbox::addThing(const std::shared_ptr<Thing> &thing) {
	return addThing(0, thing);
}

void Mailbox::addThing(int32_t, const std::shared_ptr<Thing> &thing) {
	if (!thing) {
		return;
	}

	const auto &item = thing->getItem();
	if (item && Mailbox::canSend(item)) {
		sendItem(item);
	}
}

void Mailbox::updateThing(const std::shared_ptr<Thing> &, uint16_t, uint32_t) {
	//
}

void Mailbox::replaceThing(uint32_t, const std::shared_ptr<Thing> &) {
	//
}

void Mailbox::removeThing(const std::shared_ptr<Thing> &, uint32_t) {
	//
}

void Mailbox::postAddNotification(const std::shared_ptr<Thing> &thing, const std::shared_ptr<Cylinder> &oldParent, int32_t index, CylinderLink_t) {
	getParent()->postAddNotification(thing, oldParent, index, LINK_PARENT);
}

void Mailbox::postRemoveNotification(const std::shared_ptr<Thing> &thing, const std::shared_ptr<Cylinder> &newParent, int32_t index, CylinderLink_t) {
	getParent()->postRemoveNotification(thing, newParent, index, LINK_PARENT);
}

bool Mailbox::sendItem(const std::shared_ptr<Item> &item) const {
	std::string receiver;
	if (!getReceiver(item, receiver)) {
		return false;
	}

	/**No need to continue if its still empty**/
	if (receiver.empty()) {
		return false;
	}

	// Only live recipients use the post-move notification path.
	const auto &player = g_game().getPlayerByName(receiver);
	if (!player || !player->isOnline() || mailBlocked(player->getGUID())) return false;
	closeMailContainer(item);
	std::string writer;
	time_t date = getTimeNow();
	std::string text;
	if (item && item->getID() == ITEM_LETTER && !item->getAttribute<std::string>(ItemAttribute_t::WRITER).empty()) {
		writer = item->getAttribute<std::string>(ItemAttribute_t::WRITER);
		date = item->getAttribute<time_t>(ItemAttribute_t::DATE);
		text = item->getAttribute<std::string>(ItemAttribute_t::TEXT);
	}
	if (player && item) {
		const auto &playerInbox = player->getInbox();
		const auto &itemParent = item->getParent();
		if (g_game().internalMoveItem(itemParent, playerInbox, INDEX_WHEREEVER, item, item->getItemCount(), nullptr, FLAG_NOLIMIT) == RETURNVALUE_NOERROR) {
			const auto &newItem = g_game().transformItem(item, item->getID() + 1);
			if (newItem && newItem->getID() == ITEM_LETTER_STAMPED && !writer.empty()) {
				newItem->setAttribute(ItemAttribute_t::WRITER, writer);
				newItem->setAttribute(ItemAttribute_t::DATE, date);
				newItem->setAttribute(ItemAttribute_t::TEXT, text);
			}
			player->onReceiveMail();
			return true;
		}
	}
	return false;
}

bool Mailbox::getReceiver(const std::shared_ptr<Item> &item, std::string &name) const {
	const std::shared_ptr<Container> &container = item->getContainer();
	if (container) {
		for (const std::shared_ptr<Item> &containerItem : container->getItemList()) {
			if (containerItem->getID() == ITEM_LABEL && getReceiver(containerItem, name)) {
				return true;
			}
		}
		return false;
	}

	const std::string &text = item->getAttribute<std::string>(ItemAttribute_t::TEXT);
	if (text.empty()) {
		return false;
	}

	name = getFirstLine(text);
	trimString(name);
	return true;
}

bool Mailbox::canSend(const std::shared_ptr<Item> &item) {
	return !item->hasOwner() && (item->getID() == ITEM_PARCEL || item->getID() == ITEM_LETTER);
}
