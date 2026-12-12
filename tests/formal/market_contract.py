"""Check Market arithmetic against unbounded integers, including partial fills."""

import operator
import unittest
from pathlib import Path

import tree_sitter_cpp
import z3
from tree_sitter import Language, Parser, Query, QueryCursor

GAME = Path(__file__).resolve().parents[2] / "src/game"
CPP = Language(tree_sitter_cpp.language())
MAX = 2**64 - 1
OPS = {">": operator.gt, ">=": operator.ge, "<": operator.lt, "<=": operator.le}


def counterexample(reject_price, reject_credit, *, partial):
    price, amount, delivered, balance = z3.Ints("price amount delivered balance")
    solver = z3.Solver()
    solver.set(timeout=10_000)
    solver.add(0 <= price, price <= MAX, 0 <= balance, balance <= MAX)
    solver.add(1 <= amount, amount < 2**16, 1 <= delivered, delivered <= amount)
    if not partial:
        solver.add(delivered == amount)

    # Match unsigned arithmetic even if a guard is missing in a negative control.
    cost = (price * delivered) % (MAX + 1)
    credited = (balance + cost) % (MAX + 1)
    rejected = z3.Or(
        reject_price(price, MAX / amount), reject_credit(balance, MAX - cost)
    )

    # Independent specification: the original order and actual credit must fit,
    # and every accepted update must equal its mathematical (unwrapped) result.
    exact = balance + price * delivered
    fits = z3.And(price * amount <= MAX, exact <= MAX)
    accepted = z3.Not(rejected)
    solver.add(z3.Or(accepted != fits, z3.And(accepted, credited != exact)))
    result = solver.check()
    if result == z3.unknown:
        raise RuntimeError(solver.reason_unknown())
    if result == z3.sat:
        return tuple(
            solver.model()[v].as_long() for v in (price, amount, delivered, balance)
        )
    return None


def compact(node):
    return "".join(node.text.decode().split())


def disjuncts(node):
    if (
        node.type == "binary_expression"
        and compact(node.child_by_field_name("operator")) == "||"
    ):
        yield from disjuncts(node.child_by_field_name("left"))
        yield from disjuncts(node.child_by_field_name("right"))
    else:
        yield node


def read_guards(source, actor):
    """Read the actual comparisons. Reject unfamiliar code instead of assuming safe guards."""
    name = f"Game::{actor}AcceptMarketOffer"
    root = Parser(CPP).parse(source).root_node
    functions = Query(
        CPP,
        "(function_definition declarator: (function_declarator declarator: (_) @name"
        " parameters: (parameter_list) @params)) @function",
    )
    methods = [
        match["function"][0]
        for _, match in QueryCursor(functions).matches(root)
        if compact(match["name"][0]) == name
        and compact(match["params"][0]).endswith(",uint16_tamount)")
    ]
    if len(methods) != 1 or methods[0].has_error:
        raise ValueError(f"Cannot identify {name} with uint16_t amount")
    method = methods[0]
    returns = Query(
        CPP,
        "(if_statement condition: (condition_clause value: (_) @test) consequence: (_) @body)",
    )
    terms = [
        node
        for _, match in QueryCursor(returns).matches(method)
        if compact(match["body"][0]).strip("{}") in ("return;", "returnfalse;")
        for node in disjuncts(match["test"][0])
    ]

    def guard(left, right):
        matches = [
            node
            for node in terms
            if node.type == "binary_expression"
            and compact(node.child_by_field_name("left")) == left
            and compact(node.child_by_field_name("right")) == right
        ]
        if len(matches) != 1:
            raise ValueError(f"Review {name} guard for {left} against {right}")
        return matches[0]

    limit = "std::numeric_limits<uint64_t>::max()"
    price = guard("offer.price", limit + "/amount")
    bot = actor == "bot"
    credit = (
        guard("seller->getBankBalance()", limit + "-cost")
        if bot
        else guard("sellerBalance", limit + "-totalPrice")
    )
    if not any(
        compact(t) in ("!amount", "amount==0") and t.start_byte < price.start_byte
        for t in terms
    ):
        raise ValueError(f"Review {name} zero quantity check")
    delivery = "delivered!=amount" if bot else "delivered==0"
    if delivery not in {compact(t) for t in terms}:
        raise ValueError(f"Review {name} delivery check")
    writes = Query(CPP, "[(declaration) (assignment_expression)] @write")
    statements = {
        compact(n): n.start_byte for n in QueryCursor(writes).captures(method)["write"]
    }
    total = "constuint64_tcost" if bot else "uint64_ttotalPrice"
    initial = statements.get(total + "=offer.price*amount;", -1)
    settled = statements.get(
        "total=cost" if bot else "totalPrice=offer.price*delivered", -1
    )
    if not price.end_byte < initial < credit.start_byte or settled < initial:
        raise ValueError(f"Review {name} totals or guard order")
    if not bot and settled > credit.start_byte:
        raise ValueError(f"Review {name} credit after partial fill")
    return tuple(
        OPS[compact(node.child_by_field_name("operator"))] for node in (price, credit)
    )


class MarketContract(unittest.TestCase):
    def test_player(self):
        guards = read_guards((GAME / "game.cpp").read_bytes(), "player")
        self.assertIsNone(counterexample(*guards, partial=True))

    def test_bot(self):
        guards = read_guards((GAME / "game_bot_market.cpp").read_bytes(), "bot")
        self.assertIsNone(counterexample(*guards, partial=False))

    def test_overflow_without_credit_guard(self):
        witness = counterexample(operator.gt, lambda *_: False, partial=False)
        self.assertIsNotNone(witness)
        price, amount, delivered, balance = witness
        self.assertEqual(delivered, amount)
        self.assertLessEqual(price * amount, MAX)
        self.assertGreater(balance + price * amount, MAX)

    def test_rejecting_the_exact_limit_is_also_wrong(self):
        witness = counterexample(operator.ge, operator.gt, partial=False)
        self.assertIsNotNone(witness)
        price, amount, _, balance = witness
        self.assertEqual(price, MAX // amount)
        self.assertLessEqual(balance + price * amount, MAX)


if __name__ == "__main__":
    unittest.main(verbosity=2)
