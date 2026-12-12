# mailbox

## Overview
The `Mailbox` item and cylinder accept letters (`ITEM_LETTER`) and parcels (`ITEM_PARCEL`). The first line of the letter or parcel label names the recipient. Online recipients receive mail in the game. Offline delivery records the inventory change and inbox addition together.

## Interface
- `Mailbox` (`[mailbox.hpp:Mailbox]`): Final class inheriting from `Item` and `Cylinder`.
  - `Mailbox(uint16_t itemId)` (`[mailbox.hpp:Mailbox::Mailbox]`)
  - `deliverBeforeMove(...)` runs in `Game::internalMoveItem` after movement validation and before removal. An empty result leaves the move to the normal tile path.
  - `getMailbox()` / `getCylinder()` (`[mailbox.hpp:Mailbox::getMailbox]`, `[mailbox.hpp:Mailbox::getCylinder]`)
  - `queryAdd(...)`, `queryMaxCount(...)`, `queryRemove(...)`, `queryDestination(...)` (`[mailbox.hpp:Mailbox::queryAdd]`, `[mailbox.hpp:Mailbox::queryMaxCount]`, `[mailbox.hpp:Mailbox::queryRemove]`, `[mailbox.hpp:Mailbox::queryDestination]`)
  - `addThing(const std::shared_ptr<Thing> &thing)` / `addThing(int32_t index, const std::shared_ptr<Thing> &thing)` (`[mailbox.hpp:Mailbox::addThing]`, `[mailbox.cpp:Mailbox::addThing]`)
  - `updateThing(...)`, `replaceThing(...)`, `removeThing(...)` (`[mailbox.hpp:Mailbox::updateThing]`, `[mailbox.hpp:Mailbox::replaceThing]`, `[mailbox.hpp:Mailbox::removeThing]`)
  - `postAddNotification(...)` / `postRemoveNotification(...)` (`[mailbox.hpp:Mailbox::postAddNotification]`, `[mailbox.hpp:Mailbox::postRemoveNotification]`)

## Invariants
- Offline delivery requires the item to be in a live sender's inventory, including nested containers. Pick up loose mail before sending it. The server needs a durable source it can restore if the database connection drops.
- A pending financial operation or queued player snapshot prevents delivery to an offline recipient. The sender retains the original unstamped item on refusal.
- `Mailbox::canSend` only permits items that have no owner (`!item->hasOwner()`) and whose ID is `ITEM_PARCEL` or `ITEM_LETTER` (`[mailbox.cpp:Mailbox::canSend]`).
- `Mailbox::queryAdd` returns `RETURNVALUE_NOERROR` only when `thing->getItem()` satisfies `Mailbox::canSend`, and `RETURNVALUE_NOTPOSSIBLE` otherwise (`[mailbox.cpp:Mailbox::queryAdd]`).
- `Mailbox::queryRemove` always returns `RETURNVALUE_NOTPOSSIBLE`, and `updateThing`, `replaceThing`, and `removeThing` are no-ops (`[mailbox.cpp:Mailbox::queryRemove]`, `[mailbox.cpp:Mailbox::updateThing]`, `[mailbox.cpp:Mailbox::replaceThing]`, `[mailbox.cpp:Mailbox::removeThing]`).

## Side Effects
- `Mailbox::sendItem` (invoked by `Mailbox::addThing`) auto-closes open containers on nearby `Spectators` if the mailed item is a container on a tile (`[mailbox.cpp:Mailbox::sendItem]`).
- `Mailbox::sendItem` moves mail into a live recipient's inbox, stamps it, preserves letter attributes and calls `player->onReceiveMail()`.
- `Mailbox::deliverOffline` checkpoints the sender under the player lock. A transaction writes the inventory excluding the outgoing subtree and appends one stamped copy to the recipient's existing inbox. The server removes the original from the live inventory only after commit. If the commit reply is lost, it blocks both characters until a locking read confirms the writer has finished. A fresh load recovers the database outcome without sending the parcel again.
- `Mailbox::postAddNotification` and `Mailbox::postRemoveNotification` forward notifications to `getParent()` with `LINK_PARENT` (`[mailbox.cpp:Mailbox::postAddNotification]`, `[mailbox.cpp:Mailbox::postRemoveNotification]`).

## Verification
- Run `canary_it --gtest_filter=MailboxDelivery.*` using the [C++ build and test guide](../../../../tests/README.md#running-tests). The tests use the mailbox tile and reload inventories from temporary tables.
