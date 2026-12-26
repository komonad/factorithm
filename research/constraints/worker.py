"""Line protocol shared by optional native proposal engines."""

import json
import sys


def serve(name, solve):
    print(json.dumps({"version": 1, "name": name}), flush=True)
    for line in sys.stdin:
        try:
            solutions, count = solve(json.loads(line))
            reply = {"solutions": solutions, "sampled": count}
        except Exception as error:
            reply = {"solutions": [], "error": str(error)}
        print(json.dumps(reply, separators=(",", ":")), flush=True)
