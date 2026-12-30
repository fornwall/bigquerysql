#!/usr/bin/env python3
"""Time benchmark binaries in turn for a number of rounds, and report the change of each against the
first with a 95% confidence interval, which resamples the rounds.

    linux-benchmark-ab.py 18 base=/tmp/base change=/tmp/change base_aa=/tmp/base

The baseline a second time, as here, is the A/A arm: its change is the noise, and a change that is
not well outside it is no result. Pass copies of the binaries, which a build does not replace. A run
that moved to another CPU ends the comparison.
"""

import argparse
import random
import re
import shlex
import subprocess
import sys
from pathlib import Path
from statistics import median

RUN = Path(__file__).resolve().with_name("linux-benchmark-run.sh")
# A line of the table that `benches/time.rs` prints: the workload, its bytes, its statements and its median.
ROW = re.compile(r"^(\w+)\s+\d+\s+\d+\s+(\d+)\s", re.M)
MIGRATIONS = re.compile(r"^\s*([\d,]+)\s+cpu-migrations", re.M)
RESAMPLES = 20000


def measure(binary, extra):
    """The median ns of each workload in one run of `binary`."""
    run = subprocess.run([RUN, binary, *extra], capture_output=True, text=True, check=True)
    migrations = MIGRATIONS.search(run.stderr)
    if not migrations or migrations[1] != "0":
        sys.exit(f"error: a void run of {binary}, which moved between CPUs:\n{run.stderr}")
    return {workload: float(ns) for workload, ns in ROW.findall(run.stdout)}


def order(arms, round_index):
    """The arms in the order of this round. They rotate and flip: with rotation alone one arm always
    follows the same other one, and with flipping alone the middle arm stays where it is."""
    turns, at = divmod(round_index, len(arms))
    rotated = arms[at:] + arms[:at]
    return rotated[::-1] if turns % 2 else rotated


def change(arm, base):
    """The change of the median from `base` to `arm`, with its interval."""
    rng = random.Random(0)
    percent = lambda rounds: (median(arm[i] for i in rounds) / median(base[i] for i in rounds) - 1) * 100
    resampled = sorted(percent(rng.choices(range(len(base)), k=len(base))) for _ in range(RESAMPLES))
    low, high = resampled[RESAMPLES // 40], resampled[-RESAMPLES // 40]
    return f"{percent(range(len(base))):+.2f}% [{low:+.2f}, {high:+.2f}]"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("rounds", type=int, help="a multiple of the number of arms")
    parser.add_argument("arms", nargs="+", metavar="NAME=PATH")
    parser.add_argument("--args", default="", type=shlex.split, help="arguments of every binary, such as '--secs 3'")
    args = parser.parse_args(argv)
    arms = [arm.partition("=")[::2] for arm in args.arms]
    runs = {name: [] for name, _ in arms}
    if not 2 <= len(runs) == len(arms) or args.rounds < 1 or args.rounds % len(arms):
        parser.error("needs two arms or more, each with its own name, and a multiple of their number of rounds")

    for index in range(args.rounds):
        for name, path in order(arms, index):
            runs[name].append(measure(path, args.args))
            print(f"round {index + 1}/{args.rounds} {name}", file=sys.stderr)

    base, *others = runs
    print(f"{'workload':<17}{base + ' (ns)':>14}" + "".join(f"{name:>30}" for name in others))
    for workload in runs[base][0]:
        ns = {name: [run[workload] for run in runs[name]] for name in runs}
        changes = "".join(f"{change(ns[name], ns[base]):>30}" for name in others)
        print(f"{workload:<17}{median(ns[base]):>14.1f}{changes}")


if __name__ == "__main__":
    main()
