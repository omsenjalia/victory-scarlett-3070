#!/usr/bin/env python3
"""Where a run's frames went, from a victory log.

    python tools/measure.py runs/lowspec-B-20261201-2230.log

Reads the frame line of every five-second tick and the diagnostics around it,
and prints medians over the ticks that have world-scale draws. Logs written by
`Tee-Object` are UTF-16; either encoding works.
"""

from __future__ import annotations

import io
import os
import re
import statistics
import sys

TICK = re.compile(
    r"([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) preparing: copies ([\d.]+) ms ([\d.]+) MB, "
    r"textures ([\d.]+) ms ([\d.]+) MB; ([\d.]+) on the GPU; ([\d.]+) copying back"
)
DRAWS = re.compile(r"(\d+) draws/frame")
DROPPED = re.compile(r"dropped (\d+) without a host pipeline \(([\d-]+) being made\)")
BUSY = re.compile(r"the card about (\d+)% busy")

WORLD_DRAWS = 1500


def read(path: str) -> str:
    raw = open(path, "rb").read(4)
    encoding = "utf-16" if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8"
    if raw[:2] == b"\xff\xfe" or b"\x00" in raw:
        encoding = "utf-16"
    text = io.open(path, encoding=encoding, errors="replace").read()
    text = re.sub(r"\x1b\[[0-9;]*m", "", text)
    # Records wrap over several lines; one line each.
    text = re.sub(r"\r?\n(?!\d{4}-\d\d-\d\dT)", " ", text)
    return re.sub(r"[ \t]+", " ", text)


def med(values: list[float]) -> float | None:
    return statistics.median(values) if values else None


def main(path: str) -> int:
    if not os.path.exists(path):
        print(f"no such log: {path}")
        return 1
    text = read(path)

    adapter = re.search(r'adapter="([^"]+)"', text)
    console = re.search(r"console\s+(Xbox Series [SX])", text)
    print(f"log      {os.path.basename(path)}")
    if adapter:
        print(f"adapter  {adapter.group(1)}")
    if console:
        print(f"console  {console.group(1)}")

    ticks = []
    for m in TICK.finditer(text):
        tail = text[m.end() : m.end() + 200]
        d = DRAWS.search(tail)
        ticks.append(
            {
                "fps": float(m.group(1)),
                "ms": float(m.group(2)),
                "prep": float(m.group(3)),
                "copies_ms": float(m.group(4)),
                "copies_mb": float(m.group(5)),
                "tex_ms": float(m.group(6)),
                "tex_mb": float(m.group(7)),
                "gpu": float(m.group(8)),
                "back": float(m.group(9)),
                "draws": int(d.group(1)) if d else 0,
            }
        )
    if not ticks:
        print("no frame ticks in this log (was VICTORY_LOG=info set?)")
        return 1

    world = [t for t in ticks if t["draws"] >= WORLD_DRAWS]
    # Drop the first second of world ticks: the first frames after a save load
    # are pipelines and streaming, not the steady state.
    steady = world[len(world) // 10 :] if len(world) >= 20 else world

    def show(label: str, rows: list[dict], key: str, suffix: str = "") -> None:
        value = med([r[key] for r in rows])
        if value is not None:
            print(f"{label:<26} {value:8.1f}{suffix}")

    print(f"\nticks {len(ticks)}   world ticks {len(world)}   used {len(steady)}")
    if not steady:
        print("no world ticks: nothing to measure")
        return 1

    ms = sorted(r["ms"] for r in steady)
    p90 = ms[min(len(ms) - 1, int(len(ms) * 0.9))]
    print(f"{'fps (median)':<26} {med([r['fps'] for r in steady]):8.1f}")
    print(f"{'frame ms (median)':<26} {med(ms):8.1f}")
    print(f"{'frame ms (p90 / worst)':<26} {p90:8.1f} / {ms[-1]:.1f}")
    print()
    show("preparing", steady, "prep", " ms")
    show("  copies", steady, "copies_ms", " ms")
    show("  copies", steady, "copies_mb", " MB")
    show("  textures", steady, "tex_ms", " ms")
    show("  textures", steady, "tex_mb", " MB")
    show("on the GPU", steady, "gpu", " ms")
    show("copying back", steady, "back", " ms")

    frame = med(ms) or 0.0
    cpu = (med([r["prep"] for r in steady]) or 0) + (med([r["back"] for r in steady]) or 0)
    if frame:
        print(f"\n{'submitting thread + copy':<26} {cpu:8.1f} ms  ({100 * cpu / frame:.0f}% of the frame)")

    pipes = [int(m.group(2)) for m in DROPPED.finditer(text) if m.group(2).isdigit()]
    dropped = [int(m.group(1)) for m in DROPPED.finditer(text)]
    if pipes:
        print(f"{'pipelines being made':<26} {med(pipes):8.1f} median, {max(pipes)} most")
    if dropped:
        print(f"{'draws dropped':<26} {med(dropped):8.1f} median, {max(dropped)} most")
    busy = [int(m.group(1)) for m in BUSY.finditer(text)]
    if busy:
        busy.sort()
        print(f"{'card busy':<26} {med(busy):8.1f}% median, {busy[int(len(busy) * 0.1)]}% low, {busy[-1]}% high")

    worst = sorted(steady, key=lambda r: -r["ms"])[:3]
    print("\nworst world frames: " + ", ".join(f"{r['ms']:.0f} ms ({r['draws']} draws)" for r in worst))
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__)
        raise SystemExit(2)
    raise SystemExit(main(sys.argv[1]))
