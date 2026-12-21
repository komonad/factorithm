"""Reconstruct a selected candidate independently of its search prefix."""

import argparse
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from measure import read, sha


def check(folder, exe):
    with (folder / "check.log").open("wb") as log:
        subprocess.run(
            [exe, "generate", folder / "replay.json", "-o", folder / "check"],
            check=True,
            stdout=log,
            stderr=log,
        )
    v = read(folder / "layout.json")
    built = read(folder / "check" / "layout.json")
    matches = [
        key
        for key in ("blueprint", "layout", "metrics", "loads", "outputs_s", "inputs_s")
        if built.get(key) != v.get(key)
    ]
    print(folder.name, sha(built["blueprint"])[:12], matches, flush=True)
    if matches:
        raise ValueError(folder)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders", type=Path, nargs="+")
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--workers", type=int, default=1)
    args = parser.parse_args()
    with ThreadPoolExecutor(args.workers) as pool:
        list(pool.map(lambda p: check(p, args.exe), args.folders))


if __name__ == "__main__":
    main()
