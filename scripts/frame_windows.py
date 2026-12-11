#!/usr/bin/env python3
"""Extract per-window frame telemetry from victory play's log (stdlib only)."""
import argparse
import csv
import sys

MARKER = "VICTORY_FRAME_V1,"
COLUMNS = ("seconds,base_submits,present_ok,base_fps,present_ok_fps,"
           "output_source,output_fps,samples,p95_ms,p99_ms,max_ms").split(",")

def windows(lines):
    for lineno, line in enumerate(lines, 1):
        _, marker, data = line.partition(MARKER)
        if not marker:
            continue
        row = data.strip().split(",")
        if len(row) != len(COLUMNS):
            raise ValueError(f"incomplete telemetry at line {lineno}")
        yield row

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("log", help="path printed as 'Log file' by the launcher")
    ap.add_argument("-o", "--output", help="save CSV (UTF-8); otherwise stdout")
    args = ap.parse_args()
    from contextlib import nullcontext
    try:
        dest = open(args.output, "x", newline="", encoding="utf-8") if args.output else nullcontext(sys.stdout)
        with open(args.log, encoding="utf-8-sig", errors="replace") as src, dest as out:
            writer = csv.writer(out, lineterminator="\n")
            writer.writerow(COLUMNS)
            count = 0
            for row in windows(src):
                writer.writerow(row)
                count += 1
        if not count:
            ap.exit(1, "No VICTORY_FRAME_V1 rows. Use the upgraded binary and INFO logging.\n")
    except (OSError, ValueError) as exc:
        ap.exit(1, f"{exc}\n")

if __name__ == "__main__":
    main()
