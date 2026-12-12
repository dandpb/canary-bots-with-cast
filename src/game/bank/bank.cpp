/**
 * Canary - A free and open-source MMORPG server emulator
 * Copyright (©) 2019–present OpenTibiaBR <opentibiabr@outlook.com>
 * Repository: https://github.com/opentibiabr/canary
 * License: https://github.com/opentibiabr/canary/blob/main/LICENSE
 * Contributors: https://github.com/opentibiabr/canary/graphs/contributors
 * Website: https://docs.opentibiabr.com/
 */

#include "game/bank/bank.hpp"

#include "config/configmanager.hpp"
#include "creatures/players/grouping/guild.hpp"
#include "creatures/players/player.hpp"
#include "database/database.hpp"
#include "game/bank/pending_settlements.hpp"
#include "game/game.hpp"
#include "game/scheduling/dispatcher.hpp"
#include "game/scheduling/save_manager.hpp"
#include "io/functions/iologindata_save_player.hpp"
#include "kv/kv.hpp"
#include "lib/metrics/metrics.hpp"

#ifndef USE_PRECOMPILED_HEADERS
	#include <functional>
	#include <limits>
	#include <mutex>
	#include <optional>
	#include <random>
	#include <string_view>
	#include <unordered_map>
#endif

namespace {
	struct PendingGuild {
		// The reconciliation callback owns the participating accounts.
		std::weak_ptr<Guild> guild;
		PendingSettlements::Operation operation;
	};

	std::mutex pendingGuildsMutex;
	std::unordered_map<uint32_t, PendingGuild> pendingGuilds;

	struct BankAccount {
		explicit BankAccount(const std::shared_ptr<Bankable> &handle) :
			handle(handle), player(handle->getPlayer()),
			guild(handle->isGuild() ? std::static_pointer_cast<Guild>(handle) : nullptr) { }

		uint32_t id() const { return player ? player->getGUID() : guild->getId(); }
		std::string_view table() const { return player ? "players" : "guilds"; }
		bool online() const { return player ? player->isOnline() : g_game().getGuild(guild->getId()) == guild; }
		bool savePending() const { return player && g_saveManager().hasPendingPlayerSave(id()); }

		bool persistInventory() const {
			// Never replace an offline character's durable items from a stale handle.
			return !player || !player->isOnline() || IOLoginDataSave::saveSettlementInventory(player);
		}

		std::shared_ptr<Bankable> handle;
		std::shared_ptr<Player> player;
		std::shared_ptr<Guild> guild;
	};

	struct AccountLock {
		explicit AccountLock(const BankAccount &account) {
			if (account.player) player.emplace(account.player);
			else guild = account.guild->tryLockBankBalance();
		}

		bool acquired() const { return player.has_value() || guild.owns_lock(); }

		std::optional<Player::PlayerLock> player;
		std::unique_lock<std::mutex> guild;
	};

	void setTransferPending(const BankAccount &account, PendingSettlements::Operation operation, bool pending) {
		if (account.player) {
			if (pending) PendingSettlements::hold(account.id(), operation);
			else PendingSettlements::release(account.id(), operation);
			return;
		}
		std::lock_guard lock(pendingGuildsMutex);
		if (pending) {
			pendingGuilds.emplace(account.id(), PendingGuild{account.guild, operation});
		} else if (const auto it = pendingGuilds.find(account.id()); it != pendingGuilds.end() && it->second.operation == operation) {
			pendingGuilds.erase(it);
		}
	}

	void publishTransfer(const BankAccount &from, const BankAccount &to, uint64_t sourceBalance, uint64_t destinationBalance, uint64_t amount) {
		from.handle->setBankBalance(sourceBalance);
		to.handle->setBankBalance(destinationBalance);
		if (from.player) {
			g_metrics().addCounter("balance_decrease", amount, { { "player", from.player->getName() }, { "context", "bank_transfer" } });
		}
		if (to.player) {
			g_metrics().addCounter("balance_increase", amount, { { "player", to.player->getName() }, { "context", "bank_transfer" } });
		}
	}

	void resolveTransfer(std::string receiptKey, std::string receiptToken, std::function<bool(bool)> finish) {
		g_dispatcher().scheduleEvent(1000, [key = std::move(receiptKey), token = std::move(receiptToken), finish = std::move(finish)]() mutable {
			bool committed = false;
			const bool inspected = DBTransaction::executeWithinTransaction([&] {
				auto &db = g_database();
				bool readSucceeded = false;
				const auto row = db.storeQuery(fmt::format(
					"SELECT `value` FROM `server_config` WHERE `config` = {} FOR UPDATE", db.escapeString(key)), readSucceeded);
				committed = row && row->getString("value") == token;
				return readSucceeded;
			});
			if (!inspected || !finish(committed)) {
				resolveTransfer(std::move(key), std::move(token), std::move(finish));
			}
		}, "Bank::resolveTransfer");
	}
}

Bank::Bank(const std::shared_ptr<Bankable> &bankable) :
	m_bankable(bankable) {
}

Bank::~Bank() {
	auto bankable = getBankable();
	if (!m_dirty || bankable == nullptr || bankable->isOnline() || hasPendingTransfer()) {
		return;
	}
	const auto &player = bankable->getPlayer();
	if (player && !player->isOnline()) {
		g_saveManager().savePlayer(player);

		return;
	}
	if (bankable->isGuild()) {
		const auto guild = static_self_cast<Guild>(bankable);
		if (guild && !guild->isOnline()) {
			g_saveManager().saveGuild(guild);
		}
	}
}

bool Bank::credit(uint64_t amount) {
	const auto current = balance();
	return current <= std::numeric_limits<uint64_t>::max() - amount && balance(current + amount);
}

bool Bank::debit(uint64_t amount) {
	if (!hasBalance(amount)) {
		return false;
	}
	return balance(balance() - amount);
}

bool Bank::balance(uint64_t amount) const {
	auto bankable = getBankable();
	if (!bankable || hasPendingTransfer()) {
		return false;
	}
	bankable->setBankBalance(amount);
	m_dirty = true;
	return true;
}

uint64_t Bank::balance() {
	auto bankable = getBankable();
	if (!bankable) {
		return 0;
	}
	return bankable->getBankBalance();
}

bool Bank::hasBalance(const uint64_t amount) {
	return balance() >= amount;
}

std::shared_ptr<Guild> Bank::getPendingGuildTransfer(uint32_t guildId) {
	std::lock_guard lock(pendingGuildsMutex);
	const auto it = pendingGuilds.find(guildId);
	return it == pendingGuilds.end() ? nullptr : it->second.guild.lock();
}

bool Bank::hasPendingTransfer() const {
	const auto &bankable = getBankable();
	if (!bankable) return false;
	const BankAccount account(bankable);
	if (account.player) return PendingSettlements::has(account.id());
	return account.guild && getPendingGuildTransfer(account.id());
}

const std::set<std::string> deniedNames = {
	"accountmanager",
	"rooksample",
	"druidsample",
	"sorcerersample",
	"knightsample",
	"paladinsample"
};

bool Bank::transferTo(const std::shared_ptr<Bank> &destination, uint64_t amount, bool *pending) {
	if (pending) *pending = false;
	if (!destination) {
		g_logger().error("Bank::transferTo: destination is nullptr");
		return false;
	}

	const auto bankable = getBankable();
	if (!bankable) {
		g_logger().error("Bank::transferTo: bankable is nullptr");
		return false;
	}

	const auto destinationBankable = destination->getBankable();
	if (!destinationBankable) {
		g_logger().error("Bank::transferTo: destinationBankable is nullptr");
		return false;
	}

	const BankAccount from(bankable);
	const BankAccount to(destinationBankable);
	if ((!from.player && !from.guild) || (!to.player && !to.guild) || !from.id() || !to.id()) {
		return false;
	}
	const auto &destinationPlayer = to.player;
	const auto &bankablePlayer = from.player;

	if (destinationPlayer && bankablePlayer) {
		if (!destinationPlayer->getTown() || !bankablePlayer->getTown()) return false;
		auto name = asLowerCaseString(destinationPlayer->getName());
		replaceString(name, " ", "");

		if (deniedNames.contains(name)) {
			g_logger().warn("Bank::transferTo: denied name: {}", name);
			return false;
		}

		const auto destinationTownId = destinationPlayer->getTown()->getID();
		const auto bankableTownId = bankablePlayer->getTown()->getID();
		const auto minTownIdToTransferFromMain = g_configManager().getNumber(MIN_TOWN_ID_TO_BANK_TRANSFER_FROM_MAIN);

		if (destinationTownId < minTownIdToTransferFromMain && bankableTownId >= minTownIdToTransferFromMain) {
			g_logger().warn("[{}] Player {} is from main town, trying to transfer money to player {} in {} town.", __FUNCTION__, bankablePlayer->getName(), destinationPlayer->getName(), destinationTownId);
			return false;
		}

		if (bankableTownId < minTownIdToTransferFromMain && destinationTownId >= minTownIdToTransferFromMain) {
			g_logger().warn("[{}] Player {} is not from main town, trying to transfer money to player {} in {} town.", __FUNCTION__, bankablePlayer->getName(), destinationPlayer->getName(), destinationTownId);
			return false;
		}
	}

	if (hasPendingTransfer() || destination->hasPendingTransfer()) {
		if (pending) *pending = true;
		return false;
	}

	const auto fromIdentity = std::pair{from.table(), from.id()};
	const auto toIdentity = std::pair{to.table(), to.id()};
	if (fromIdentity == toIdentity || amount == 0) return hasBalance(amount);

	const bool fromFirst = fromIdentity < toIdentity;
	const auto receiptKey = fmt::format("bank:transfer:{}:{}", from.table(), from.id());
	const auto receiptToken = fmt::format("{}-{:08x}", KV::generateUUID(), std::random_device{}());
	const auto operation = PendingSettlements::newOperation();
	bool sourceLive = false;
	bool destinationLive = false;
	uint64_t sourceBalance = 0;
	uint64_t destinationBalance = 0;
	bool written = false;
	{
		const AccountLock first(fromFirst ? from : to);
		if (!first.acquired()) return false;
		const AccountLock second(fromFirst ? to : from);
		if (!second.acquired()) return false;

		// Normal saves take the same player lock. Already captured snapshots
		// run on a separate connection and could overwrite a later transfer.
		if (hasPendingTransfer() || destination->hasPendingTransfer() || from.savePending() || to.savePending()) {
			if (pending) *pending = true;
			return false;
		}
		if ((from.player && from.player->isPersistenceDiscarded()) || (to.player && to.player->isPersistenceDiscarded())) return false;
		sourceLive = from.online() || m_dirty;
		destinationLive = to.online() || destination->m_dirty;

		const DBTransaction::ScopedReceipt receipt(receiptKey, receiptToken);
		const auto outcome = DBTransaction::executeWithOutcome([&] {
			auto &db = g_database();
			const auto lockBalance = [&](const BankAccount &account, bool live) -> std::optional<uint64_t> {
				const auto row = db.storeQuery(fmt::format(
					"SELECT `balance` FROM `{}` WHERE `id` = {} FOR UPDATE", account.table(), account.id()));
				if (!row) return std::nullopt;
				return live ? account.handle->getBankBalance() : row->getNumber<uint64_t>("balance");
			};
			const auto firstBalance = lockBalance(fromFirst ? from : to, fromFirst ? sourceLive : destinationLive);
			const auto secondBalance = lockBalance(fromFirst ? to : from, fromFirst ? destinationLive : sourceLive);
			if (!firstBalance || !secondBalance) return false;
			const auto debitBalance = fromFirst ? *firstBalance : *secondBalance;
			const auto creditBalance = fromFirst ? *secondBalance : *firstBalance;
			if (debitBalance < amount || creditBalance > std::numeric_limits<uint64_t>::max() - amount) return false;

			sourceBalance = debitBalance - amount;
			destinationBalance = creditBalance + amount;
			const auto writeBalance = [&](const BankAccount &account, uint64_t balance) {
				return db.executeQuery(fmt::format("UPDATE `{}` SET `balance` = {} WHERE `id` = {}", account.table(), balance, account.id()));
			};
			// Balance, inventories and the receipt share a single COMMIT. A crash
			// can only recover the previous state or all parts of the new state.
			written = from.persistInventory() && to.persistInventory()
				&& writeBalance(from, sourceBalance) && writeBalance(to, destinationBalance);
			return written;
		});
		if (outcome == DBTransaction::Outcome::Committed) {
			if (!written) return false;
			publishTransfer(from, to, sourceBalance, destinationBalance, amount);
			m_dirty = false;
			destination->m_dirty = false;
			return true;
		}
		if (outcome != DBTransaction::Outcome::Uncertain) return false;

		setTransferPending(from, operation, true);
		setTransferPending(to, operation, true);
	}

	if (pending) *pending = true;
	g_logger().error("BANK_TRANSFER_UNCERTAIN");
	const auto disconnectPending = [](const std::shared_ptr<Player> &player) {
		if (!player || !player->isOnline()) return;
		player->sendTextMessage(MESSAGE_EVENT_ADVANCE, "The bank is reconciling a transfer. Check your balance before retrying.");
		player->removePlayer(true);
	};
	disconnectPending(from.player);
	disconnectPending(to.player);
	resolveTransfer(receiptKey, receiptToken, [from, to, amount, sourceBalance, destinationBalance, sourceLive, destinationLive, fromFirst, operation](bool committed) {
		const AccountLock first(fromFirst ? from : to);
		if (!first.acquired()) return false;
		const AccountLock second(fromFirst ? to : from);
		if (!second.acquired()) return false;
		if (committed) {
			// Preserve credits staged by logout after an unknown COMMIT.
			const auto debitBalance = sourceLive && from.player ? from.handle->getBankBalance() : sourceBalance + amount;
			const auto creditBalance = destinationLive && to.player ? to.handle->getBankBalance() : destinationBalance - amount;
			if (debitBalance < amount || creditBalance > std::numeric_limits<uint64_t>::max() - amount) return false;
			publishTransfer(from, to, debitBalance - amount, creditBalance + amount, amount);
		}
		setTransferPending(from, operation, false);
		setTransferPending(to, operation, false);
		return true;
	});
	return false;
}

bool Bank::withdraw(const std::shared_ptr<Player> &player, uint64_t amount) {
	if (!player || PendingSettlements::has(player->getGUID())) {
		return false;
	}
	if (!debit(amount)) {
		return false;
	}
	constexpr uint32_t addMoneyFlags = 0; // Standard withdraw: no special addMoney flags.
	auto [addedMoney, returnValue] = g_game().addMoney(player, amount, addMoneyFlags);

	if (addedMoney > amount) {
		g_logger().error(
			"Bank::withdraw: INCONSISTENT STATE — delivered MORE than requested! Delivered {} of {} gold to player {}",
			addedMoney, amount, player->getName()
		);
		const uint64_t excess = addedMoney - amount;
		const bool removedExcess = g_game().removeMoney(player, excess);
		if (!removedExcess) {
			g_logger().error(
				"Bank::withdraw: failed to claw back {} excess gold from player {} after over-delivery (delivered {} of {}).",
				excess, player->getName(), addedMoney, amount
			);
		}
		addedMoney = amount;
	} else if (addedMoney < amount) {
		const uint64_t refund = amount - addedMoney;

		uint64_t oldBalance = balance();
		const bool refundSuccess = credit(refund);
		uint64_t newBalance = balance();

		if (!refundSuccess) {
			g_logger().error(
				"Bank::withdraw: failed to refund {} gold to bank after partial delivery to player {}. "
				"Bank balance was {} gold, now {} gold.",
				refund, player->getName(), oldBalance, newBalance
			);
		} else {
			g_logger().warn(
				"Bank::withdraw: only delivered {} of {} gold to player {}. "
				"Refunded {} gold to bank. Bank balance was {} gold, now {} gold.",
				addedMoney, amount, player->getName(), refund, oldBalance, newBalance
			);
		}
		if (addedMoney > 0) {
			player->sendTextMessage(
				MESSAGE_EVENT_ADVANCE,
				fmt::format("Only {} of {} gold coins were delivered to your inventory. {}", addedMoney, amount, getReturnMessage(returnValue))
			);
		}
	}

	g_metrics().addCounter("balance_decrease", addedMoney, { { "player", player->getName() }, { "context", "bank_withdraw" } });
	return addedMoney != 0;
}

bool Bank::deposit(const std::shared_ptr<Bank> &destination) {
	auto bankable = getBankable();
	if (!bankable) {
		return false;
	}
	auto player = bankable->getPlayer();
	if (!player) {
		return false;
	}
	auto amount = player->getMoney();
	return deposit(destination, amount);
}

bool Bank::deposit(const std::shared_ptr<Bank> &destination, uint64_t amount) {
	if (!destination || !destination->getBankable() || hasPendingTransfer() || destination->hasPendingTransfer()
		|| destination->balance() > std::numeric_limits<uint64_t>::max() - amount) {
		return false;
	}
	auto bankable = getBankable();
	if (!bankable) {
		return false;
	}
	const auto &player = bankable->getPlayer();
	if (!player) {
		return false;
	}
	if (!g_game().removeMoney(player, amount)) {
		return false;
	}
	g_metrics().addCounter("balance_decrease", amount, { { "player", player->getName() }, { "context", "bank_deposit" } });
	return destination->credit(amount);
}
