"""Repeat the editing benchmark on macOS with two new games, outside the engine."""

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys


HERE = Path(__file__).resolve().parent


def build(engine, templates, place, start):
    game = place / start
    subprocess.run([
        "agentengine", "new", start, "--start", start, "--engine", templates, "--no-build",
    ], cwd=place, check=True)
    cargo = game / "Cargo.toml"
    if templates != engine:
        # Keep the same starting content when the new engine changes a preset or its menu.
        manifest = cargo.read_text()
        # Older engines had a patch for FreeType too.
        for path, fewest in [("crates/game", 1), ("vendor/freetype-sys", 0)]:
            old = json.dumps(str(templates / path), ensure_ascii=False)
            if not fewest <= manifest.count(old) <= 1:
                raise RuntimeError(f"Expected one local {path} dependency in {cargo}. Check the template.")
            manifest = manifest.replace(old, json.dumps(str(engine / path), ensure_ascii=False))
        cargo.write_text(manifest)
    with cargo.open("a") as manifest:
        print('\n[[example]]\nname = "trial"\npath = "src/trial.rs"', file=manifest)
        print("\n[dev-dependencies.agentengine-assets]", file=manifest)
        print("path =", json.dumps(str(engine / "crates/assets"), ensure_ascii=False), file=manifest)
    shutil.copyfile(HERE / "trial.rs", game / "src/trial.rs")
    obj = place / "memory.o"
    subprocess.run(["cc", "-Wall", "-Werror", "-c", HERE / "memory.c", "-o", obj], check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", place / "target")).resolve()
    subprocess.run([
        "agentengine", "turn", "--long", "--", "cargo", "rustc", "--release",
        "--example", "trial", "--target-dir", target, "--", f"-Clink-arg={obj}",
    ], cwd=game, check=True)
    shutil.copy2(target / "release/examples/trial", game / "trial")
    return game


def run(game, tag, *args):
    report = game / (tag + ".csv")
    with report.open("x") as output:
        subprocess.run([game / "trial", *args], cwd=game, stdout=output, check=True)
    with report.open() as source:
        return list(csv.DictReader(source))


def measure(game, rounds):
    cook, = run(game, "cold", "cook")
    print(game.name, "cooked", cook["assets"], "files,", int(cook["footprint"]) // 2**20, "MiB")
    checks = {}
    for n in range(1, rounds + 1):
        for mode, count in [("edit", 28), ("save", 28), ("record", 13)]:
            tag = f"{mode}-{n}"
            samples = run(game, tag, mode, str(count))
            if len(samples) != 1 + count or samples[-1]["stage"] != mode:
                raise RuntimeError(f"Check {tag}.csv for missing steps.")
            files = {"edit": ["json", "replay"], "save": ["json"], "record": ["replay"]}[mode]
            hashes = {k: hashlib.sha256((game / f"last.{k}").read_bytes()).hexdigest() for k in files}
            hashes["states"] = [[s[k] for k in ("hash", "tick", "cues", "bytes")] for s in samples]
            if checks.setdefault(mode, hashes) != hashes:
                raise RuntimeError(f"State or recording changed on {tag}.")
            delta = int(samples[-1]["footprint"]) - int(samples[0]["footprint"])
            median = statistics.median(int(s["ns"]) for s in samples[1:])
            print(f"{game.name} {tag} growth {delta / 2**20:.2f} MiB, median {median / 1e6:.2f} ms")
    (game / "checks.json").write_text(json.dumps(checks, indent=2) + "\n")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path, help="fresh directory outside the engine")
    p.add_argument("--rounds", default=4, type=int)
    p.add_argument("--engine", type=Path, default=HERE.parents[1])
    p.add_argument("--templates", type=Path, help="use the starts from this checkout in both measurements")
    args = p.parse_args()
    engine = args.engine.resolve()
    templates = args.templates.resolve() if args.templates else engine
    place = args.out.resolve()
    if sys.platform != "darwin" or any(place.is_relative_to(root) for root in (engine, templates)) or args.rounds < 1:
        p.error("Use a new directory outside the engine on a Mac and a positive round count.")
    place.mkdir(parents=True)
    for start in ["grove", "headland"]:
        measure(build(engine, templates, place, start), args.rounds)


if __name__ == "__main__":
    main()
