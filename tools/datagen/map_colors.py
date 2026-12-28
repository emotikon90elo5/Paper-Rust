#!/usr/bin/env python3
"""The colour every block state has on a map (`MapColor`).

    python3 -I tools/datagen/map_colors.py --jar /path/to/server.jar --data data/26.3

Like `extract.py` this reads the jar's bytecode and runs none of it: each block's
`BlockBehaviour.Properties.mapColor` function is evaluated for every state
(`BlockStateBase` keeps what it returns as the state's colour). A state whose colour
cannot be told aborts the run. The block list is compared with `<data>/blocks.json`.

Writes `<data>/map_colors.json`: `colors` (the RGB value per `MapColor` id, `null` for
unused ids) and `states` (colour ids in state-id order, run-length encoded as
`[id, count, id, count, ...]`).
"""

import argparse
import io
import json
import os
import sys
import threading
import zipfile

import_path = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, import_path)
import tables  # noqa: E402
import vanilla  # noqa: E402


def run(args):
    with zipfile.ZipFile(args.jar) as zf:
        inner = [n for n in zf.namelist() if n.startswith("META-INF/versions/") and n.endswith(".jar")]
        if inner:
            zf = zipfile.ZipFile(io.BytesIO(zf.read(inner[0])))
        van = vanilla.analyse(zf)
    with open(os.path.join(args.data, "blocks.json"), encoding="utf-8") as f:
        blocks = json.load(f)["blocks"]
    if [b["name"] for b in blocks] != list(van.blocks):
        sys.exit("the jar's blocks are not those of blocks.json")
    colors = {0: 0}
    states = []
    failed = []
    for block in blocks:
        fn = van.blocks[block["name"]].map_color
        if block["min_state"] != len(states):
            sys.exit("%s: state ids are not contiguous" % block["name"])
        count = 1
        for prop in block["properties"]:
            count *= len(prop["values"])
        block = dict(block, _states=count)
        for props in tables.state_properties(block):
            value = fn(props) if fn else None
            if value is None:
                failed.append(block["name"])
                value = (0, 0)
            ident, rgb = value
            if colors.setdefault(ident, rgb) != rgb:
                sys.exit("map colour %d has two values" % ident)
            states.append(ident)
    if failed:
        sys.exit("map colours unknown for: %s" % ", ".join(sorted(set(failed))))
    runs = []
    for ident in states:
        if runs and runs[-2] == ident:
            runs[-1] += 1
        else:
            runs += [ident, 1]
    out = {"colors": [colors.get(i) for i in range(max(colors) + 1)], "states": runs}
    with open(os.path.join(args.data, "map_colors.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, separators=(",", ":"))
    print("%d map colours for %d states" % (len(colors), len(states)))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--jar", required=True, help="vanilla server.jar (bundler) or the inner server jar")
    ap.add_argument("--data", required=True, help="the data/<version> directory to write into")
    args = ap.parse_args()
    result = []

    def target():
        try:
            run(args)
            result.append(0)
        except SystemExit as e:
            result.append(e)

    # The evaluator recurses deeply (as in extract.py).
    threading.stack_size(512 * 1024 * 1024)
    thread = threading.Thread(target=target)
    thread.start()
    thread.join()
    if not result:
        return 1
    if isinstance(result[0], SystemExit):
        raise result[0]
    return result[0]


if __name__ == "__main__":
    sys.exit(main())
