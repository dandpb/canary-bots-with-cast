"""Prepare direct Brain request bodies and score captured observations offline.

Run from deployment/brain with PYTHONPATH=src python -m tools.prompt_benchmark.
No HTTP client, credential, gameplay socket or spending database is opened.
"""

import argparse
import asyncio
import hashlib
import json
from collections import Counter
from functools import cache
from pathlib import Path
from typing import Any

from canary_brain import intent_routing, provider
from canary_brain.protocol import Observation, Outcome
from tools.prompt_metrics import summarize

Row = dict[str, Any]
CASES = Path(__file__).with_name("prompt_cases.json")
AUTOMATIC = {"survival", "supplies", "hunts"}
GROUPS = sorted(
    AUTOMATIC | {"orders", "ambiguity", "planning", "dialogue", "reflection"}
)


def digest(data: Any) -> str:
    return hashlib.sha256(
        json.dumps(data, ensure_ascii=False, allow_nan=False).encode()
    ).hexdigest()


@cache
def source_id(variant: str) -> str:
    root = Path(provider.__file__).parent
    files = ["provider.py", "controller.py", "intent_routing.py", "prompts.py"]
    # Include inherited behavior as well as each experimental overlay.
    if variant in {"E", "F", "G"}:
        files.extend(
            f"experimental_{part}.py" for part in ("actions", "dialogue", "router")
        )
    if variant in {"F", "G"}:
        files.extend(
            f"variant_f_{part}.py" for part in ("actions", "dialogue", "router")
        )
    if variant == "G":
        files.extend(
            f"variant_g_{part}.py"
            for part in ("actions", "dialogue", "router", "metrics")
        )
    return digest(
        {
            name: hashlib.sha256((root / name).read_bytes()).hexdigest()
            for name in files
            if (root / name).is_file()
        }
    )


def cases(
    include_holdout: bool = False,
    *,
    include_unseen: bool = False,
    include_challenge: bool = False,
) -> list[Row]:
    paths = [CASES]
    if include_holdout or include_unseen or include_challenge:
        paths.append(CASES.with_name("prompt_holdout.json"))
    if include_unseen or include_challenge:
        paths.append(CASES.with_name("prompt_unseen.json"))
    if include_challenge:
        paths.append(CASES.with_name("prompt_challenge.json"))
    rows: list[Row] = []
    for path in paths:
        rows.extend(json.loads(path.read_text(encoding="utf-8")))
    if len({row["id"] for row in rows}) != len(rows):
        raise ValueError("duplicate case")
    for row in rows:
        if (
            row["group"] not in GROUPS
            or not row["expected"]
            or not set(row["expected"]) <= row["actions"].keys()
            or (
                row["message"]
                and not row["authorized"]
                and row["expected"] != ["continue"]
            )
            or not row["checks"]
        ):
            raise ValueError(f"invalid reference for {row['id']}")
    return rows


def snapshot(row: Row, repeat: int) -> Observation:
    offered = list(row["actions"].items())
    # Identical permutation across variants. No random global state or label input.
    shift = repeat % len(offered)
    actions = [
        {"id": key, "action": key.split(":")[0], "description": desc, "ttl_ms": 1200}
        for key, desc in offered[shift:] + offered[:shift]
    ]
    return Observation.model_validate(
        {
            "world": "fixture",
            "sequence": 1,
            "captured_ms": 1000,
            "lease": "unused",
            "objective_generation": 1,
            "bot": {
                "id": 7,
                "name": "Companion",
                "level": 80,
                "vocation": 1,
                "state": "PARTY",
                "position": [100, 100, 7],
                "health": 90,
                "mana": 60,
                "potions": 30,
                "xp": 1000,
                "alive": True,
                **row["bot"],
            },
            "party": {"leader_id": 9, "members": [7, 9]},
            "actions": actions,
            "nearby": row.get("nearby", []),
        }
    )


def signals(text: str) -> tuple[bool, bool]:
    # Permit a run against the original worker from before planning_signals.
    current = getattr(intent_routing, "planning_signals", None)
    if current is not None:
        deep, sequence = current(text)
        return deep, sequence
    return (
        any(
            k in text.lower()
            for k in ("estratég", "estrateg", "planej", "pense com calma", "effort max")
        ),
        any(k in text.lower() for k in ("depois", "antes", "planej", "em seguida")),
    )


class Captured(Exception):
    """Stop the real prompt builder at the dispatch boundary."""


class Offline(provider.Provider):
    def __init__(self, variant: str, group: str) -> None:
        self.decision_timeout = 1.2
        self.requests: list[Row] = []
        self.variant = variant
        self.group = group

    async def _request(
        self, endpoint: str, body: Row, timeout: float, **kwargs: Any
    ) -> Row:
        # These changes belong only to the experiment, never to the running worker.
        if endpoint == "responses" and self.variant in {"C", "D"}:
            if self.group == "reflection":
                body.update(reasoning={"effort": "none"}, max_output_tokens=192)
            elif self.group == "dialogue":
                body.update(reasoning={"effort": "none"}, max_output_tokens=384)
            elif body["reasoning"]["effort"] == "max":
                message = json.loads(body["input"])["message"]
                if "effort max" not in message.casefold():
                    body.update(reasoning={"effort": "high"}, max_output_tokens=2048)
        self.requests.append({"endpoint": endpoint, "timeout_s": timeout, "body": body})
        raise Captured


async def prepare(row: Row, variant: str, repeat: int) -> Row:
    group, text = row["group"], row["message"]
    bot = Offline(variant, group)
    experimental = variant in {"E", "F", "G"}
    state = snapshot(row, repeat)
    authorized = row["authorized"]
    memory = row.get("memory", [])
    deep, sequence = signals(text) if authorized else (False, False)
    result: Row = {
        "id": row["id"],
        "group": group,
        "repeat": repeat,
        "variant": variant,
        "case_sha256": digest(row),
        "worker_sha256": source_id(variant),
        "deep": deep,
        "sequence": sequence,
        "requests": bot.requests,
    }
    try:
        # Lazy imports allow the original worker (A) to be loaded unchanged.
        if experimental:
            if variant == "G":
                from canary_brain import (
                    variant_g_actions,
                    variant_g_dialogue,
                    variant_g_router,
                )

                decide = variant_g_actions.decide
                reflect = variant_g_dialogue.reflect
                route_dialogue = variant_g_router.route_dialogue
                converse = variant_g_dialogue.converse
            elif variant == "F":
                from canary_brain import (
                    variant_f_actions,
                    variant_f_dialogue,
                    variant_f_router,
                )

                decide = variant_f_actions.decide
                reflect = variant_f_dialogue.reflect
                route_dialogue = variant_f_router.route_dialogue
                converse = variant_f_dialogue.converse
            else:
                from canary_brain import (
                    experimental_actions,
                    experimental_dialogue,
                    experimental_router,
                )

                decide = experimental_actions.decide
                reflect = experimental_dialogue.reflect
                route_dialogue = experimental_router.route_dialogue
                converse = experimental_dialogue.converse
        if group in AUTOMATIC and experimental:
            result["local_candidate"] = await decide(bot, state, {"episodes": memory})
        elif group in AUTOMATIC:
            result["local_candidate"] = await bot.decide(state, {"episodes": memory})
        elif group == "reflection":
            (candidate,) = (
                action.id for action in state.actions if action.id != "continue"
            )
            outcome = Outcome(
                world=state.world, bot_id=7, action_id="fixture", **row["outcome"]
            )
            if experimental:
                result["local_reply"] = reflect(candidate, outcome)
            elif variant == "D":
                result["local_reply"] = intent_routing.format_factual_outcome(
                    candidate, outcome.status, outcome.reason, outcome.metrics
                )
            else:
                await bot.reflect(
                    {
                        "type": "function_call",
                        "call_id": "fixture",
                        "name": "propose_objective",
                        "arguments": json.dumps(
                            {"candidate_id": candidate, "reply": "Vou tentar."}
                        ),
                    },
                    outcome.model_dump(),
                )
        else:
            if authorized and not deep and not sequence:
                try:
                    history = [m for m in memory if "speaker" in m]
                    if experimental:
                        route = await route_dialogue(
                            bot, state, text, authorized, history
                        )
                        if route and (route.decision != "converse" or route.reply):
                            result.update(
                                local_route=route.decision,
                                local_candidate=route.candidate_id
                                if route.decision == "act"
                                else "continue",
                                local_reply=route.reply,
                            )
                            result["packet_sha256"] = digest(result)
                            return result
                    else:
                        await bot.route_dialogue(state, text, authorized, history)
                except Captured:
                    # Second request is conditional. Never count both as observed usage.
                    result["second_request_if"] = "converse_or_router_unavailable"
            if experimental:
                answer = await converse(bot, state, text, authorized, memory, deep)
                result.update(
                    local_route="converse",
                    local_candidate=answer.candidate_id,
                    local_reply=answer.reply,
                )
            else:
                await bot.converse(state, text, authorized, memory, deep)
    except Captured:
        pass
    result["packet_sha256"] = digest(result)
    return result


async def packets(
    variant: str,
    repeats: int,
    group: str | None,
    *,
    include_holdout: bool = False,
    include_unseen: bool = False,
    include_challenge: bool = False,
) -> list[Row]:
    return [
        await prepare(row, variant, repeat)
        for row in cases(
            include_holdout,
            include_unseen=include_unseen,
            include_challenge=include_challenge,
        )
        if group is None or row["group"] == group
        for repeat in range(repeats)
    ]


def corpus_for(batch: list[Row]) -> list[Row]:
    requested = {p["id"] for p in batch}
    for expanded in (False, True):
        corpus = cases(expanded)
        if requested.issubset(r["id"] for r in corpus):
            return corpus
    corpus = cases(include_unseen=True)
    if requested.issubset(r["id"] for r in corpus):
        return corpus
    return cases(include_challenge=True)


def inspect_packets(data: list[Row]) -> Row:
    """Evaluate labels visible before inference. Never infer semantic success."""
    refs = {r["id"]: r for r in corpus_for(data)}
    labels = [(r, k) for r in data for k in ("deep", "sequence") if k in refs[r["id"]]]
    mismatches = [f"{r['id']}/{k}" for r, k in labels if r[k] != refs[r["id"]][k]]
    return {
        "variant": data[0]["variant"],
        "worker_sha256": data[0]["worker_sha256"],
        "cases": len(data),
        "groups": Counter(row["group"] for row in data),
        "local": sum(not row["requests"] for row in data),
        "conditional": sum("second_request_if" in row for row in data),
        "routing_labels": len(labels),
        "routing_errors": len(mismatches),
        "routing_mismatches": sorted(set(mismatches)),
        "provider_calls": 0,
        "corpus_sha256": digest(list(refs.values())),
    }


def index_packets(packets: list[Row]) -> dict[str, Row]:
    """Check the corpus and the integrity of each exported request bundle."""
    refs = {row["id"]: row for row in corpus_for(packets)}
    index = {}
    workers: dict[str, str] = {}
    for packet in packets:
        key = packet["packet_sha256"]
        if key in index or key != digest(
            {k: v for k, v in packet.items() if k != "packet_sha256"}
        ):
            raise ValueError("duplicate or altered packet")
        if (
            workers.setdefault(packet["variant"], packet["worker_sha256"])
            != packet["worker_sha256"]
        ):
            raise ValueError("mixed workers in one variant")
        if (
            packet["case_sha256"] != digest(refs[packet["id"]])
            or packet["group"] != refs[packet["id"]]["group"]
        ):
            raise ValueError("corpus changed")
        index[key] = packet
    return index


def score(packets: list[Row], answers: list[Row]) -> Row:
    """Join observations to an exact request set. Text needs a separate verdict."""
    refs = {row["id"]: row for row in corpus_for(packets)}
    index = index_packets(packets)
    workers = {p["variant"]: p["worker_sha256"] for p in packets}
    rows = []
    for answer in answers:
        p = index.pop(answer["packet_sha256"], None)
        if p is None:
            raise ValueError("duplicate or unknown observation")
        ref = refs[p["id"]]
        if any(k in answer and answer[k] != p[k] for k in ("id", "variant", "repeat")):
            raise ValueError("answer labels disagree with packet")
        candidate = answer["candidate_id"]
        if candidate is not None and not isinstance(candidate, str):
            raise ValueError("invalid candidate")
        route = answer.get("route")
        verdict = answer.get("rubric_pass")
        if verdict is not None and type(verdict) is not bool:
            raise ValueError("invalid rubric verdict")
        correct = (
            candidate in ref["expected"]
            and all(p[k] == ref[k] for k in ("deep", "sequence") if k in ref)
            and ("expected_route" not in ref or route == ref["expected_route"])
        )
        passed = (True if p["group"] in AUTOMATIC else verdict) if correct else False
        rows.append(
            {
                **{k: p[k] for k in ("id", "group", "variant", "repeat")},
                **{
                    k: answer[k]
                    for k in (
                        "timeout",
                        "elapsed_ms",
                        "spent_nanousd",
                        "input_tokens",
                        "cached_tokens",
                        "output_tokens",
                        "reasoning_tokens",
                    )
                },
                "false_action": candidate not in (None, "continue")
                and candidate not in ref["expected"],
                "passed": False if answer["timeout"] else passed,
            }
        )
    if index:
        raise ValueError("missing observations, record timeouts explicitly")
    return {
        "workers": workers,
        "corpus_sha256": digest(list(refs.values())),
        "summary": summarize(rows),
        "rows": rows,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    build = sub.add_parser("prepare")
    build.add_argument("--variant", choices=list("ABCDEFG"), required=True)
    build.add_argument("--repeat", type=int, choices=range(1, 21), default=1)
    build.add_argument("--include-holdout", action="store_true")
    build.add_argument(
        "--include-unseen",
        action="store_true",
        help="Include both rounds of additional cases (108 total)",
    )
    build.add_argument(
        "--include-challenge",
        action="store_true",
        help="Include all three additions (132 total)",
    )
    build.add_argument("--group", choices=GROUPS)
    build.add_argument("--out", type=Path, required=True)
    compare = sub.add_parser("score")
    compare.add_argument("--packets", type=Path, nargs="+", required=True)
    compare.add_argument("--answers", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "prepare":
        data = asyncio.run(
            packets(
                args.variant,
                args.repeat,
                args.group,
                include_holdout=args.include_holdout,
                include_unseen=args.include_unseen,
                include_challenge=args.include_challenge,
            )
        )
        with args.out.open("x", encoding="utf-8") as stream:
            json.dump(data, stream, ensure_ascii=False, allow_nan=False, indent=2)
        print(json.dumps(inspect_packets(data)))
    else:
        batch = [
            p
            for path in args.packets
            for p in json.loads(path.read_text(encoding="utf-8"))
        ]
        print(
            json.dumps(
                score(batch, json.loads(args.answers.read_text(encoding="utf-8"))),
                indent=2,
            )
        )


if __name__ == "__main__":
    main()
