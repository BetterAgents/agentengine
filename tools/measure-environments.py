"""Time the two outdoor starts in a generated game. Python 3.9+, standard library only."""

import argparse
import csv
import json
import math
import os
from pathlib import Path
import subprocess
import sys


def route(start, width, render_height=None):
    """Strings are untimed inputs. Each pair draws the given number of consecutive ticks."""
    if start == "grove":
        seed = 7
        steps = [
            "step 30", ("warm", 60), "hash", "hold w", ("walk", 540),
            "release w", "hold j", ("turn", 60), "release j",
            "send look yaw=20 pitch=9", "hold w", ("back", 540), "release w", "hash",
            "state world/player/transform", "expect wet >= 7", "expect found",
            "expect world/player/transform/position/z > 7", "state contacts",
            "press 3", ("dusk", 180), "hash", "expect hour == 3",
            "expect world/fireflies/emitter/on", "log",
        ]
    else:
        seed = 27
        steps = [
            ("warm", 45), "hold w", ("walk", 425), "send look yaw=-22 pitch=7",
            ("walk", 460), "release w", "step 18", "press e", "expect lit == true",
            "expect boards > 5", "state contacts", "send look yaw=180 pitch=-18",
            ("return", 150), "press r", "step 45", "hold w", "step 65", "hold a",
            "step 45", "release a", ("wade", 146), "release w", "expect wading > 0",
            "state wading", "press r", "step 38", "press 1", ("day", 106),
            "press 3", ("dusk", 106), "press 2", ("evening", 106), "log",
        ]
    commands = []
    # A headless player without --player FILE is new each run. A preference survives
    # a restart or a change of light, even if the game replaces the whole sky.
    if render_height is not None:
        commands.append((f"player preferences/render_height {render_height}", None, 0))
    for step in steps:
        if isinstance(step, str):
            commands.append((step, None, 0))
        else:
            name, ticks = step
            for tick in range(0, ticks, 60):
                count = min(ticks - tick, 60)
                call = f"call pace count={count} size=[{width},{width * 9 // 16}]"
                commands.append((call, name, count))
                commands.append(("call drawn", None, 0))
    return seed, commands


def read_run(log, commands, width, render_height):
    """When the player follows the game, measure the actual scene size from the first segment."""
    answers = [json.loads(line) for line in log.splitlines() if line.strip()]
    for row in answers:
        if "error" in row or row.get("warnings"):
            raise ValueError(f"Check this engine diagnostic in the log: {row}")
    replies = [r for r in answers if "step" in r]
    if not answers or answers[-1].get("how") != "ended" or len(replies) != len(commands):
        raise ValueError("Incomplete run. Check the engine log and rerun in a fresh folder.")
    height = width * 9 // 16
    size = next((r["ok"].get("scene_size") for r in replies if r["step"] == "call drawn"), None)
    if not size:
        raise ValueError("No scene size in the log. Use the CLI and game built with this engine.")
    if render_height is not None:
        ceiling = min(height, render_height or height)
        if size != [ceiling // 9 * 16, ceiling]:
            raise ValueError(f"Expected a scene height of {ceiling}, got {size}. Check the player override.")
    if not (len(size) == 2 and 0 < size[0] <= width and 0 < size[1] <= height):
        raise ValueError(f"Invalid scene size {size} for a window of {width} by {height}.")
    return size, list(frames(replies, commands, size, size != [width, height]))


def frames(replies, commands, expected_size, scaled):
    for row, (step, name, count) in zip(replies, commands):
        if step != row["step"] or (count and len(row["ok"]) != count):
            raise ValueError(f"Unexpected answer for {step}. Inspect the log before timing this game.")
        if step == "call drawn" and row["ok"]["scene_size"] != expected_size:
            raise ValueError(f"Expected a scene of {expected_size}, got {row['ok']['scene_size']}.")
        if step == "log":
            for event in row["ok"]["events"]:
                if event["event"].get("level") in ("warning", "warn", "error"):
                    raise ValueError(f"Resolve this game diagnostic before timing: {event}")
        if not count:
            continue
        for i, sample in enumerate(row["ok"], 1):
            times = {p["pass"]: p["ms"] for p in sample["frame"]}
            gpu = times.get("whole", 0)
            if not gpu or not math.isfinite(gpu) or gpu <= 0:
                raise ValueError("Missing GPU time. Use a device with GPU timestamps.")
            if ("enlarge" in times) != scaled:
                raise ValueError("The enlargement pass and the measured scene size disagree.")
            if name == "warm":
                continue
            sim = sample["tick"]
            compose = times["compose (processor)"]
            record = times["record (processor)"]
            cpu = sim + compose + record
            yield dict(tick=row["tick"] - count + i, part=name, simulation=sim,
                       compose=compose, record=record, cpu=cpu, gpu=gpu, work=cpu + gpu,
                       enlarge=times.get("enlarge", 0))


def summarize(rows):
    def times(key):
        values = sorted(r[key] for r in rows)
        return {f"p{p}": values[math.ceil(len(values) * p / 100) - 1] for p in (50, 95, 99, 100)}
    return dict(cpu=times("cpu"), gpu=times("gpu"), work=times("work"), enlarge=times("enlarge"),
                frames=len(rows),
                over=sum(r["work"] > 1000 / 60 for r in rows), peak=max(rows, key=lambda r: r["work"]))


def run(folder, start, width, render_height=None):
    folder.mkdir(parents=True)
    seed, commands = route(start, width, render_height)
    script = "; ".join([cmd for cmd, _, _ in commands] + ["quit"])
    (folder / "commands.play").write_text(f"start --seed {seed}\n" + script.replace("; ", "\n") + "\n")
    command = [os.environ.get("AGENTENGINE_CLI", "agentengine"), "run", "--beside", "--timeout",
               "2400", "--json", "--seed", str(seed), "--release", script]
    log = folder / "engine.jsonl"
    with log.open("wb") as out:
        subprocess.run(command, stdout=out, check=True)
    size, rows = read_run(log.read_text(encoding="utf-8"), commands, width, render_height)
    with (folder / "frames.csv").open("w", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    result = dict(start=start, seed=seed, size=[width, width * 9 // 16], **summarize(rows))
    result.update(render_height=render_height, scene_size=size)
    (folder / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(f"{folder}  p95 work {result['work']['p95']:.2f} ms  "
          f"{result['over']}/{len(rows)} over 1000/60 ms", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("start", choices=("grove", "headland"))
    parser.add_argument("out", type=Path, help="new directory for all measurements")
    parser.add_argument("--repeats", type=int, default=1)
    heights = (720, 900, 1080, 1440, 2160)
    parser.add_argument("--display-height", type=int, choices=heights,
                        help="one 16:9 output size instead of the pair 720p and 1080p")
    parser.add_argument("--render-height", type=int, choices=(0, 720, 900, 1080, 1296, 1440, 2160),
                        help="check this player ceiling on each segment, 0 for native")
    args = parser.parse_args()
    if args.repeats < 1 or args.out.exists() or not Path("assets/scenes/main.toml").is_file():
        parser.error("From the generated game, choose a new output directory and a positive repeat count.")
    try:
        for index in range(1, args.repeats + 1):
            for height in ([args.display_height] if args.display_height else [720, 1080]):
                width = height // 9 * 16
                run(args.out / str(index) / str(width), args.start, width, args.render_height)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Could not finish {args.start}. Check the CLI and logs under {args.out}. {exc}")
