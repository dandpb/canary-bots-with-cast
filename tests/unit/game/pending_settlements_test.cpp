#include "game/bank/pending_settlements.hpp"

#include <gtest/gtest.h>

#include <thread>

TEST(PendingSettlements, OneReceiptCannotReleaseAnUnrelatedOperationOrParticipant) {
	using namespace PendingSettlements;
	constexpr uint32_t sender = 41001, receiver = 41002;
	const auto transfer = newOperation();
	const auto auction = newOperation();
	ASSERT_NE(transfer, auction);
	hold(sender, transfer);
	hold(receiver, transfer);
	hold(sender, transfer); // repeated by reload
	hold(sender, auction);

	release(sender, transfer);
	release(sender, transfer);
	EXPECT_TRUE(has(sender));
	EXPECT_TRUE(has(receiver));
	EXPECT_FALSE(has(41003));
	release(sender, auction);
	EXPECT_FALSE(has(sender));
	EXPECT_TRUE(has(receiver));
	release(receiver, transfer);
	EXPECT_FALSE(has(receiver));
}

TEST(PendingSettlements, LateWorkerCallbackCannotReleaseTheNewOwner) {
	using namespace PendingSettlements;
	const auto first = newOperation();
	const auto next = newOperation();
	hold(41004, first);
	release(41004, first);
	hold(41004, next);
	std::thread worker([first] { release(41004, first); });
	worker.join();
	EXPECT_TRUE(has(41004));
	release(41004, next);
	EXPECT_FALSE(has(41004));
}

TEST(PendingSettlements, LoginDoesNotMisidentifyTheSource) {
	EXPECT_STREQ("A financial transaction is being verified. Please try again later.", PendingSettlements::loginMessage);
}
