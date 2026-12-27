#!/usr/bin/env python3
"""What the plugin API's `BlockData` asks about blocks: their sound types
(`getSoundGroup`) and which of them need support (`isSupported`).

    python3 -I tools/datagen/block_api.py --jar /path/to/server.jar --data data/26.3

Like `extract.py` this reads the jar's bytecode and runs none of it: each block's
`BlockBehaviour.Properties.soundType` is evaluated symbolically. One block picks its
sound type per state (`decorated_pot`: `cracked=true` sounds different); any other
such override aborts the run, so a new one is noticed. The block list is compared
with `<data>/blocks.json`.

Writes `<data>/block_api.json`: `sound_types` (volume, pitch and the five sound
events), `blocks` (an index into them per block, in registry order), `states`
(the exceptions: a block, a property value and the sound type of those states) and
`need_support` (the blocks whose class overrides `canSurvive`; the others may stand
anywhere).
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
import vanilla  # noqa: E402

PER_STATE = "minecraft:decorated_pot"


def run(args):
    with zipfile.ZipFile(args.jar) as zf:
        inner = [n for n in zf.namelist() if n.startswith("META-INF/versions/") and n.endswith(".jar")]
        if inner:
            zf = zipfile.ZipFile(io.BytesIO(zf.read(inner[0])))
        van = vanilla.analyse(zf)
    with open(os.path.join(args.data, "blocks.json"), encoding="utf-8") as f:
        names = [b["name"] for b in json.load(f)["blocks"]]
    if names != list(van.blocks):
        sys.exit("the jar's blocks are not those of blocks.json")
    types = []

    def index(sound, what):
        if sound is None:
            sys.exit("no sound type for %s" % what)
        if sound not in types:
            types.append(sound)
        return types.index(sound)

    if len(van.pot_sounds) != 2:
        sys.exit("the decorated pot's sound types are not known")
    blocks = []
    for name in names:
        info = van.blocks[name]
        if info.overrides_sound != (name == PER_STATE):
            sys.exit("%s: unexpected per-state sound types" % name)
        # The pot's override gives its own type to whole pots too, not its properties'.
        blocks.append(index(van.pot_sounds[0] if name == PER_STATE else info.sound, name))
    states = [{"block": PER_STATE, "property": "cracked", "value": "true",
               "type": index(van.pot_sounds[1], "cracked pots")}]
    keys = ("volume", "pitch", "break", "step", "place", "hit", "fall")
    need_support = []
    for name in names:
        overrides = van.blocks[name].overrides_survival
        if overrides is None:
            sys.exit("%s: cannot tell whether it needs support" % name)
        if overrides:
            need_support.append(name)
    out = {"sound_types": [dict(zip(keys, t)) for t in types], "blocks": blocks, "states": states,
           "need_support": need_support}
    with open(os.path.join(args.data, "block_api.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, separators=(",", ":"))
    print("%d sound types for %d blocks, %d of which need support" % (len(types), len(blocks), len(need_support)))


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
