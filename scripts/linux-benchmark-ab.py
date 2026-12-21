#!/usr/bin/env python3
"""Run interleaved A/B rounds and checkpoint benchmark medians as JSON.

Arms rotate and flip to balance order. CPU migration aborts the run. Include an
A/A arm, and pass stable binary copies rather than mutable `target/` paths.
"""

import argparse
import json
import re
import shlex
import subprocess
import sys
from pathlib import Path

RUN = Path(__file__).resolve().parent / "linux-benchmark-run.sh"

ROW = re.compile(r"^(\w+)\s+(\d+)\s+(\d+)\s+(\d+)\s+")

CORPUS = re.compile(r"^corpus: [\d.]+ ms/pass, (\d+) ns/input")

MIGRATIONS = re.compile(r"^\s*([\d,]+)\s+cpu-migrations", re.M)


def measure(binary, extra):
    """One run of one binary through run.sh, as {workload: median ns}."""
    proc = subprocess.run(
        [str(RUN), binary, *extra], capture_output=True, text=True, check=True
    )
    # systemd-run's pty moves perf output to stdout.
    found = MIGRATIONS.search(proc.stderr) or MIGRATIONS.search(proc.stdout)
    if found is None:
        sys.exit(
            f"error: no cpu-migrations counter in perf's output for {binary}.\n"
            f"Whatever ran, it did not run under run.sh's perf stat, so the\n"
            f"result cannot be trusted:\n{proc.stderr}"
        )
    if int(found.group(1).replace(",", "")) != 0:
        sys.exit(
            f"error: VOID RUN — cpu-migrations={found.group(1)} for {binary}.\n"
            f"The process moved between CPUs, so its cache and clock changed\n"
            f"underneath it. Re-establish the environment:\n"
            f"    scripts/linux-benchmark-teardown.sh && "
            f"scripts/linux-benchmark-setup.sh"
        )

    results = {}
    for line in proc.stdout.splitlines():
        row = ROW.match(line)
        if row:
            results[row.group(1)] = float(row.group(4))
        corpus = CORPUS.match(line)
        if corpus:
            results["corpus"] = float(corpus.group(1))
    if not results:
        sys.exit(
            f"error: parsed no workload rows from {binary}. Is it a benchmark\n"
            f"binary printing the table of `benches/time.rs`? Its output was:\n{proc.stdout}"
        )
    return results


def order_for(arms, round_index):
    """The arms in the order this round runs them.

    Rotate *and* flip: rotation alone always runs the same pair adjacently,
    flipping alone leaves a middle arm fixed.
    """
    n = len(arms)
    rotated = arms[round_index % n :] + arms[: round_index % n]
    return rotated if (round_index // n) % 2 == 0 else list(reversed(rotated))


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Interleaved A/B benchmark through linux-benchmark-run.sh.",
        epilog="Include an A/A arm: pass the baseline binary twice, under two "
        "names. Its spread is the noise floor, and a difference not "
        "comfortably outside it is not a result.",
    )
    parser.add_argument("rounds", type=int, help="rounds; a multiple of the arm count")
    parser.add_argument("output", help="JSON file to write (rewritten each round)")
    parser.add_argument(
        "arms",
        nargs="+",
        metavar="NAME=PATH",
        help="an arm per binary, e.g. base=/tmp/base pr=/tmp/pr base_aa=/tmp/base",
    )
    parser.add_argument(
        "--args",
        default="",
        help="extra arguments passed to every benchmark binary, e.g. '--secs 3'",
    )
    args = parser.parse_args(argv)
    if args.rounds < 1:
        parser.error("rounds must be positive")

    arms = []
    names = set()
    for arm in args.arms:
        if "=" not in arm:
            parser.error(f"expected NAME=PATH, got {arm!r}")
        name, path = arm.split("=", 1)
        if not name or name in names:
            parser.error(f"arm names must be nonempty and unique: {name!r}")
        if not Path(path).is_file():
            parser.error(f"no such binary for arm {name!r}: {path}")
        names.add(name)
        arms.append((name, str(Path(path).resolve())))
    if len(arms) < 2:
        parser.error("an A/B needs at least two arms")
    if args.rounds % len(arms):
        print(
            f"warning: {args.rounds} rounds over {len(arms)} arms does not divide "
            f"evenly, so the arms will not take every position equally often. "
            f"Prefer a multiple of {len(arms)}.",
            file=sys.stderr,
        )

    try:
        extra = shlex.split(args.args)
    except ValueError as error:
        parser.error(f"invalid --args: {error}")
    data = {name: [] for name, _ in arms}
    workloads = None
    for round_index in range(args.rounds):
        for name, path in order_for(arms, round_index):
            result = measure(path, extra)
            if workloads is None:
                workloads = set(result)
            elif set(result) != workloads:
                sys.exit(
                    f"error: workloads changed for arm {name!r}, round {round_index + 1}: "
                    f"expected {sorted(workloads)}, got {sorted(result)}"
                )
            data[name].append(result)
            corpus = result.get("corpus")
            shown = f"corpus={corpus:.0f}" if corpus else next(iter(result))
            print(
                f"round {round_index + 1}/{args.rounds} {name:10} {shown}", flush=True
            )
        Path(args.output).write_text(json.dumps(data))
    print(f"wrote {args.output} — report with linux-benchmark-report.py")


if __name__ == "__main__":
    main()
