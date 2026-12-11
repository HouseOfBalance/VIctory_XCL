#!/usr/bin/env python3
"""Screen a 4K/120 run by measured swap-chain size and reported frame counts.
Never treats an SDK counter as a physical scan-out or Frame Gen as base FPS."""
import argparse
import math
import re
import sys

from frame_windows import COLUMNS, MARKER

ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
SURFACE = "VICTORY_SURFACE_V1,"
BOUND_SIZE = re.compile(r"VICTORY_SIZE_AT_PRESENT_V1,(\d+),(\d+);VICTORY_FRAME_V1,")
VALID = {"DXGI ID RATE", "DLSS REPORTED"}


def evaluate(lines, warmup=15.0, seconds=60.0):
    if not math.isfinite(seconds) or not math.isfinite(warmup) or seconds <= 0 or warmup < 0:
        raise ValueError("invalid recording window")
    whole = measured = base = accepted = amount = slow = invalid = 0.0
    worst_p95 = 0.0
    surface = None
    crossed_non4k = False
    sources, reasons = set(), set()
    for lineno, line in enumerate(lines, 1):
        line = ANSI.sub("", line)
        if SURFACE in line:
            parts = line.split(SURFACE, 1)[1].strip().split(",")
            if len(parts) != 2:
                raise ValueError(f"bad surface dimensions on line {lineno}")
            surface = tuple(int(v) for v in parts)
            if surface != (3840, 2160):
                crossed_non4k = True
        if MARKER not in line:
            continue
        parts = line.split(MARKER, 1)[1].strip().split(",")
        if len(parts) != len(COLUMNS):
            raise ValueError(f"incomplete frame window on line {lineno}")
        row = dict(zip(COLUMNS, parts))
        dt, base_n, accepted_n = float(row["seconds"]), int(row["base_submits"]), int(row["present_ok"])
        if not math.isfinite(dt) or dt <= 0 or not 0 <= accepted_n <= base_n:
            raise ValueError(f"invalid frame window on line {lineno}")
        whole += dt
        if whole - dt < warmup - 1e-6:
            crossed_non4k = surface != (3840, 2160)
            continue
        measured += dt
        base += base_n
        accepted += accepted_n
        source = row["output_source"]
        sources.add(source)
        bound = BOUND_SIZE.search(line)
        if surface != (3840, 2160) or crossed_non4k or not bound or bound.groups() != ("3840", "2160"):
            reasons.add("missing runtime surface or non-4K surface")
        crossed_non4k = surface != (3840, 2160)
        if accepted_n != base_n:
            reasons.add("unaccepted application presents")
        t = float(row["p95_ms"])
        if not math.isfinite(t) or t < 0:
            raise ValueError(f"invalid p95 on line {lineno}")
        worst_p95 = max(worst_p95, t)
        if source not in VALID or not row["output_fps"]:
            reasons.add("output counter missing or estimated")
            invalid += dt
        else:
            out = float(row["output_fps"])
            if not math.isfinite(out) or out < 0:
                raise ValueError(f"invalid output rate on line {lineno}")
            amount += dt * out
            if out < 120:
                slow += dt
        if measured + 1e-6 >= seconds:
            break
    if measured + 1e-6 < seconds:
        reasons.add("recording too short")
    if len(sources) != 1:
        reasons.add("output counter changed or absent")
    avg = amount / measured if measured and invalid == 0 else None
    # A pass means only that every observed reporting window reached 120. It
    # cannot establish screen refresh, latency or every individual frame time.
    status = "INCONCLUSIVE" if reasons else ("BELOW" if slow else "COUNTER_TARGET_MET")
    return dict(status=status, seconds=measured, base_fps=base / measured if measured else None,
                present_fps=accepted / measured if measured else None, reported_output_fps=avg,
                worst_window_base_p95_ms=worst_p95 if measured else None, below_target_seconds=slow,
                sources=sorted(sources), reasons=sorted(reasons))


def main():
    import json
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("log")
    ap.add_argument("--warmup", type=float, default=15.0)
    ap.add_argument("--seconds", type=float, default=60.0)
    args = ap.parse_args()
    try:
        with open(args.log, encoding="utf-8-sig", errors="replace") as src:
            out = evaluate(src, args.warmup, args.seconds)
    except (ValueError, OSError) as e:
        ap.exit(2, str(e) + "\n")
    print(json.dumps(out, ensure_ascii=False, indent=2))
    return {"COUNTER_TARGET_MET": 0, "BELOW": 1, "INCONCLUSIVE": 2}[out["status"]]


if __name__ == "__main__":
    sys.exit(main())
