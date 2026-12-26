"""Check protocol validity and finite assignment quality against enumeration."""

import argparse
import itertools
import json
import random
import subprocess
import sys
from pathlib import Path


BLOCKED = 2**31 - 1


def problems():
    rng = random.Random(1832)
    for n in range(2, 7):
        for _ in range(6):
            widths = [rng.randint(2, 5) for _ in range(n)]
            unary = [[rng.randrange(-9, 10) for _ in range(k)] for k in widths]
            pairs = []
            for a in range(n):
                for b in range(a):
                    if rng.random() < 0.45:
                        continue
                    terms = [
                        BLOCKED if i > 0 and rng.random() < 0.2 else rng.randrange(-5, 8)
                        for i in range(widths[a] * widths[b])
                    ]
                    pairs.append([a, b, terms])
            yield dict(seed=rng.getrandbits(32), blocked=BLOCKED, unary=unary,
                       pairs=pairs, hints=[[0] * n])


def cost(case, values):
    domains = case["unary"]
    if len(values) != len(domains) or any(
        not 0 <= x < len(options) for x, options in zip(values, domains)
    ):
        raise ValueError("out of domain")
    total = sum(table[x] for table, x in zip(domains, values))
    for a, b, table in case["pairs"]:
        weight = table[len(domains[b]) * values[a] + values[b]]
        if weight == BLOCKED:
            return None
        total += weight
    return total


def verify(worker):
    script = Path(__file__).with_name(worker + "_worker.py")
    cases = list(problems())
    source = "".join(json.dumps(case) + "\n" for case in cases * 2)
    command = [sys.executable, "-u", str(script)]
    output = subprocess.check_output(command, input=source, text=True)
    hello, *answers = [json.loads(line) for line in output.splitlines()]
    n = len(cases)
    if hello["version"] != 1 or len(answers) != 2 * n or answers[:n] != answers[n:]:
        raise ValueError("unexpected or nondeterministic response")
    exact = 0
    for case, answer in zip(cases, answers):
        if answer.get("error"):
            raise ValueError(answer["error"])
        scores = [cost(case, row) for row in answer["solutions"]]
        if None in scores:
            raise ValueError("forbidden assignment")
        space = itertools.product(*(range(len(row)) for row in case["unary"]))
        optimum = min(c for row in space if (c := cost(case, row)) is not None)
        exact += int(bool(scores) and min(scores) == optimum)
    print(hello["name"], n, "repeatable problems,", exact, "matched exhaustive minima")
    if exact == 0:
        raise ValueError("no optimal assignments returned")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", choices=["sat", "cuda"])
    verify(parser.parse_args().worker)
