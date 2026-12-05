#!/usr/bin/env python3
"""Report medians and bootstrap confidence intervals from an A/B JSON file.

Intervals resample paired rounds. Judge changes against the workload's A/A
column; the report does not assign significance.
"""

import argparse
import json
import math
from statistics import median

BOOTSTRAP_SAMPLES = 20000

# Fixed, so re-running the report on the same JSON prints the same intervals.
SEED = 20260728


class Lcg:
    """A small deterministic PRNG: `random`'s stream varies across versions."""

    def __init__(self, seed):
        self.state = seed

    def below(self, n):
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return (self.state >> 33) % n


def validate_data(data):
    if not isinstance(data, dict) or len(data) < 2:
        raise ValueError("expected at least two benchmark arms")
    rounds = None
    workloads = None
    for name, samples in data.items():
        if not name or not isinstance(samples, list) or len(samples) < 2:
            raise ValueError(f"arm {name!r} must contain at least two rounds")
        if rounds is None:
            rounds = len(samples)
        elif len(samples) != rounds:
            raise ValueError(f"arm {name!r} has {len(samples)} rounds; expected {rounds}")
        for index, sample in enumerate(samples, 1):
            if not isinstance(sample, dict) or not sample:
                raise ValueError(f"arm {name!r}, round {index} has no workload results")
            if workloads is None:
                workloads = set(sample)
            elif set(sample) != workloads:
                raise ValueError(f"arm {name!r}, round {index} has different workloads")
            for workload, value in sample.items():
                if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
                    raise ValueError(
                        f"arm {name!r}, round {index}, {workload!r}: "
                        "timing must be a positive finite number"
                    )


def interval(arm_values, base_values, rounds):
    """Point estimate and 95% CI for arm/base - 1, as percentages."""
    point = (median(arm_values) / median(base_values) - 1) * 100
    rng = Lcg(SEED)
    ratios = []
    for _ in range(BOOTSTRAP_SAMPLES):
        picks = [rng.below(rounds) for _ in range(rounds)]
        ratios.append(
            median([arm_values[i] for i in picks])
            / median([base_values[i] for i in picks])
        )
    ratios.sort()
    low = (ratios[int(0.025 * BOOTSTRAP_SAMPLES)] - 1) * 100
    high = (ratios[int(0.975 * BOOTSTRAP_SAMPLES)] - 1) * 100
    return point, low, high


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Report medians and bootstrap CIs from an A/B sweep."
    )
    parser.add_argument("input", help="JSON written by linux-benchmark-ab.py")
    args = parser.parse_args(argv)

    try:
        with open(args.input) as handle:
            data = json.load(handle)
        validate_data(data)
    except (OSError, ValueError) as error:
        parser.error(f"{args.input}: {error}")

    names = list(data)
    base = names[0]
    rounds = len(data[base])
    workloads = list(data[base][0])

    print(f"{rounds} interleaved rounds, {len(names)} arms: {', '.join(names)}")
    print(f"baseline: {base}; every other column is a change against it\n")

    header = f"{'workload':<17}{base + ' (ns)':>14}"
    for name in names[1:]:
        header += f"{name:>30}"
    print(header)
    print("-" * len(header))

    for workload in workloads:
        base_values = [round_[workload] for round_ in data[base]]
        line = f"{workload:<17}{median(base_values):>14.1f}"
        for name in names[1:]:
            arm_values = [round_[workload] for round_ in data[name]]
            point, low, high = interval(arm_values, base_values, rounds)
            line += f"{f'{point:+.2f}% [{low:+.2f}, {high:+.2f}]':>30}"
        print(line)


if __name__ == "__main__":
    main()
