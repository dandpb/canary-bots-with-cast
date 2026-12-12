# Market arithmetic

Run from the Canary root with Python 3.12 in a separate virtual environment.
The solver reads the C++ files from this checkout. It uses no database or game service.

```sh
python -m pip install --only-binary=:all: -r tests/formal/requirements.txt
python tests/formal/market_contract.py
```

## What the check establishes

The test reads the rejection comparisons in
[playerAcceptMarketOffer](../../src/game/game.cpp) and
[botAcceptMarketOffer](../../src/game/game_bot_market.cpp) from their C++ syntax trees.
It checks the shape of the quantity tests and total assignments. The comparison
operators in the source select the predicates sent to Z3. A missing guard,
unrecognized expression or solver timeout fails the test.

The model compares the division and subtraction guards with exact arithmetic.
Price and initial seller balance span the unsigned 64-bit range. Requested
quantity is 1 through 65,535. A player may receive 1 through the requested
quantity. The bot path requires full delivery. Only the arithmetic decision
is modeled. Independent rules such as item eligibility and minimum price can
still reject a trade.

Z3 searches for a disagreement about whether both the requested product and
the seller's final balance fit, or an accepted credit that differs from the
exact sum. A witness lists `(price, requested, delivered, balance)`. Two
negative controls require a witness when the credit guard is removed or
the price guard rejects equality.

## Limits

The proof assumes the supplied delivery count and an unchanged balance
between checking and crediting. Source matching does not establish control
flow, type resolution, database atomicity, or the behavior of callbacks.
Use the native `canary_it` suite with a [disposable database](../integration/README.md)
to check actual transactions. If a refactor changes the guard expressions,
review the model alongside the new source before updating the matcher.
