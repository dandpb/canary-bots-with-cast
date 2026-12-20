"""Prepare a paired offline review and a blank answer sheet for prompt_benchmark."""

import argparse
import json
import re
from collections import defaultdict
from pathlib import Path

from tools.prompt_benchmark import Row, index_packets, inspect_packets
from tools.prompt_metrics import COUNTERS


def body_bytes(rows: list[Row], position: int) -> int:
    return sum(
        len(json.dumps(r["requests"][position]["body"], ensure_ascii=False).encode())
        for r in rows
        if len(r["requests"]) > position
    )


def write_report(packets: list[Row], out: Path) -> None:
    index = index_packets(packets)
    pairs: dict[str, set[tuple[str, int]]] = defaultdict(set)
    groups: dict[tuple[str, str], list[Row]] = defaultdict(list)
    workers: dict[str, str] = {}
    answers = []
    for row in index.values():
        variant, repeat = row["variant"], row["repeat"]
        if (
            variant not in ("A", "B", "C", "D", "E", "F", "G")
            or type(repeat) is not int
            or repeat < 0
        ):
            raise ValueError("invalid variant or repeat")
        if not re.fullmatch(r"[0-9a-f]{64}", row["worker_sha256"]):
            raise ValueError("invalid worker SHA-256")
        if len(row["requests"]) != (
            0
            if "local_candidate" in row or "local_reply" in row
            else 2
            if "second_request_if" in row
            else 1
        ):
            raise ValueError("request count does not match routing")
        key = row["id"], repeat
        if key in pairs[variant]:
            raise ValueError("duplicate (id, repeat) in variant")
        pairs[variant].add(key)
        groups[row["group"], variant].append(row)
        workers[variant] = row["worker_sha256"]
        answers.append(
            {
                **{k: row[k] for k in ("packet_sha256", "id", "variant", "repeat")},
                **dict.fromkeys(
                    (
                        "candidate_id",
                        "route",
                        "rubric_pass",
                        "timeout",
                        "elapsed_ms",
                        *COUNTERS,
                    )
                ),
            }
        )
    if "A" not in pairs or any(keys != pairs["A"] for keys in pairs.values()):
        raise ValueError("variants must match baseline A by (id, repeat)")

    lines = [
        "# Comparação offline dos prompts do Brain",
        "",
        (
            "Cada amostra representa um caso e uma repetição. Os tamanhos somam os bytes "
            "dos corpos JSON em UTF-8. Uma segunda requisição depende da resposta à primeira."
        ),
        "",
        (
            "Nenhuma chamada foi enviada. Qualidade das respostas, tokens, custo e latência "
            "ainda não foram medidos."
        ),
        "",
        (
            "| Grupo | Variante | Amostras | Locais | Primeiras | Condicionais | "
            "Bytes iniciais | Bytes condicionais | Divergências de roteamento / rótulos |"
        ),
        "|---|---|---:|---:|---:|---:|---:|---:|---:|",
    ]
    errors = []
    for (group, variant), rows in sorted(groups.items()):
        stats = inspect_packets(rows)
        local = stats["local"]
        lines.append(
            f"| {group} | {variant} | {len(rows)} | {local} | {len(rows) - local} | "
            f"{stats['conditional']} | {body_bytes(rows, 0)} | {body_bytes(rows, 1)} | "
            f"{stats['routing_errors']}/{stats['routing_labels']} |"
        )
        if stats["routing_mismatches"]:
            errors.append(
                f"- {variant} · {group} · " + ", ".join(stats["routing_mismatches"])
            )
    lines.extend(
        [
            "",
            (
                "O roteamento compara apenas os sinais locais de planejamento e sequência. "
                "O valor 0/0 indica ausência de rótulos."
            ),
            *errors,
            "",
            "## Versões do worker (SHA-256)",
            "",
            *(f"- {v} · `{sha}`" for v, sha in sorted(workers.items())),
            "",
            (
                "Preencha `answers.json` com as observações de cada amostra antes de usar "
                "`score`. Registre `timeout` como verdadeiro ou falso. Deixe contadores "
                "desconhecidos e avaliações humanas pendentes como `null`."
            ),
            "",
        ]
    )
    out.mkdir(exist_ok=False)
    (out / "README.md").write_text("\n".join(lines), encoding="utf-8")
    (out / "answers.json").write_text(
        json.dumps(answers, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--packets", type=Path, nargs="+", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    rows = []
    for path in args.packets:
        batch = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(batch, list) or not batch:
            parser.error(f"{path} must contain a nonempty list of packets")
        rows.extend(batch)
    write_report(rows, args.out)


if __name__ == "__main__":
    main()
