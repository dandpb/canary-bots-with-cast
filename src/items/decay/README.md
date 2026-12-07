# decay

## Overview
Package implementation for `src/items/decay`, providing component logic and data interfaces for decay.

## Interface
- `Item` (`[decay.hpp:Item]`)
- `Decay` (`[decay.hpp:Decay]`)
- `startDecay` (`[decay.hpp:startDecay]`)
- `stopDecay` (`[decay.hpp:stopDecay]`)
- `drainForShutdown` (`[decay.hpp:drainForShutdown]`)
- `checkDecay` (`[decay.hpp:checkDecay]`)
- `internalDecayItem` (`[decay.hpp:internalDecayItem]`)

## Invariants
- Every delay handed to the scheduler goes through one helper that clamps an int64 millisecond duration to `[SCHEDULER_MINTICKS, INT32_MAX]` instead of narrowing it, so a remaining time past about 24.8 days schedules a far-away check rather than the minimum tick (`[decay.cpp:Decay::startDecay]`, `[decay.cpp:Decay::checkDecay]`).
- `Decay::drainForShutdown` is idempotent: it cancels the pending check and clears the registry of enrolled items. `Game::shutdown` calls it once the dispatcher has stopped, so those items are released while the map, the items and the logger still live (`[decay.cpp:Decay::drainForShutdown]`).

## Side Effects
- Emits system diagnostic logs (`[decay.cpp]`)
- Schedules timed tasks or dispatcher callbacks (`[decay.cpp]`)

## Verification
- See the [C++ build and test guide](../../../tests/README.md#running-tests).
