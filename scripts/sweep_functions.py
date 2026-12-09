#!/usr/bin/env python3
"""Generate SQL covering builtin names, argument types, and arities.

Arity one and two enumerate every combination; later rounds extend the
prefixes bigquerysql accepted. `listing` uses an unmatchable argument to obtain BigQuery's overload
list. Each run writes `<out>.sql` and a `<out>.map` sidecar used by `extend`.

Analyze the SQL with `cargo run --release -p bigquerysql-compliance --example
analyze_lines` and with `scripts/bq_oracle.py batch`, then compare the two with
`scripts/diff_signatures.py`. Use `LC_ALL=C`
when sorting output: locale collation can merge distinct calls.
"""

import argparse
import pathlib
import re
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
BUILTINS = REPO / "src/analyzer/functions/builtins.rs"

# `Operator` is reachable only through syntax; unknown dispatch kinds are fatal.
DISPATCH_KINDS = {
    "Scalar": "scalar",
    "Aggregate": "aggregate",
    "Operator": None,
    "AnalyticOnly": "analytic",
    "AggregateOverOnly": "analytic",
}

# CAST variants exercise typed nulls and string conversions.
VALUES = {
    "INT64": "1",
    "FLOAT64": "1.0",
    "NUMERIC": "NUMERIC '1'",
    "BIGNUMERIC": "BIGNUMERIC '1'",
    "BOOL": "TRUE",
    "STRING": "'a'",
    "BYTES": "b'a'",
    "DATE": "DATE '2020-01-01'",
    "DATETIME": "DATETIME '2020-01-01 00:00:00'",
    "TIME": "TIME '00:00:00'",
    "TIMESTAMP": "TIMESTAMP '2020-01-01 00:00:00'",
    "INTERVAL": "INTERVAL 1 DAY",
    "JSON": "JSON '1'",
    "ARRAY<INT64>": "[1]",
    "ARRAY<FLOAT64>": "[1.0]",
    "ARRAY<STRING>": "['a']",
    "ARRAY<BYTES>": "[b'a']",
    "ARRAY<DATE>": "[DATE '2020-01-01']",
    "ARRAY<INTERVAL>": "[INTERVAL 1 DAY]",
    "ARRAY<JSON>": "[JSON '1']",
    "ARRAY<STRUCT>": "[STRUCT(1 AS x)]",
    "STRUCT": "STRUCT(1 AS x)",
    "STRUCT<FLOAT64>": "STRUCT(1.0 AS x)",
    "RANGE<DATE>": "RANGE<DATE> '[2020-01-01, 2020-01-02)'",
    "GEOGRAPHY": "ST_GEOGPOINT(0, 0)",
    "NULL": "NULL",
    "DATEPART": "DAY",
    "INTERVAL-CAST": "CAST('1-0' AS INTERVAL)",
    "JSON-CAST": "CAST(NULL AS JSON)",
    "ARRAY<INTERVAL>-CAST": "CAST(NULL AS ARRAY<INTERVAL>)",
    "ARRAY<JSON>-CAST": "CAST(NULL AS ARRAY<JSON>)",
    "ARRAY<STRUCT>-CAST": "CAST(NULL AS ARRAY<STRUCT<x INT64>>)",
    "GEOGRAPHY-CAST": "CAST(NULL AS GEOGRAPHY)",
}

# Templated slots may accept this, so `listing` cannot expose those overloads.
UNMATCHABLE = "STRUCT(1 AS x, 'a' AS y)"

# Aggregate and analytic calls need a catalog-free input relation.
FROM_CLAUSE = " FROM UNNEST([1, 2]) AS u"

# Some analytic functions require ORDER BY and percentile functions forbid it.
ENUMERATED_WINDOWS = ("()", "(ORDER BY u)")

LISTING_WINDOWS = ("()",)


STRING_OR_CHAR = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\\\'])\'')
ENTRY_HEAD = re.compile(r'(\w+)\s*=>\s*"([^"]*)"\s*=\s*(\w+)\Z')
HAS_SIGNATURES = re.compile(r"(?<!\w)signatures:")
ALIASES = re.compile(r"(?<!\w)aliases:\s*&\[([^\]]*)\]")


def literal_end(text, index):
    """Index just past the string or char literal at `text[index]`, or `None`.

    A `'` that opens no char literal is a lifetime (`&'static str`).
    """
    match = STRING_OR_CHAR.match(text, index)
    return match.end() if match else None


def closing_brace(text, index):
    """Index of the `}` closing the `{` at `text[index]`."""
    depth = 0
    while index < len(text):
        if text[index] in "\"'":
            end = literal_end(text, index)
            if end is not None:
                index = end
                continue
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return index
        index += 1
    sys.exit(f"{BUILTINS}: unterminated brace in builtin_functions!")


def macro_entries(text):
    """`(name, dispatch, body)` per `builtin_functions!` entry, in source order.

    Match nested braces in entry bodies. Reject unrecognized entry headers
    so a registry change cannot silently reduce sweep coverage.
    """
    start = text.index("builtin_functions! {")
    index = text.index("{", start) + 1
    head_start = index
    while index < len(text):
        if text[index] in "\"'":
            end = literal_end(text, index)
            if end is not None:
                index = end
                continue
        if text[index] == "}":
            return
        if text[index] != "{":
            index += 1
            continue
        head = text[head_start:index].strip()
        match = ENTRY_HEAD.match(head)
        if not match:
            sys.exit(f"{BUILTINS}: unparsable builtin_functions! entry head {head!r}")
        end = closing_brace(text, index)
        yield match.group(2), match.group(3), text[index + 1 : end]
        index = end + 1
        while index < len(text) and text[index] in " \n\r\t,":
            index += 1
        head_start = index
    sys.exit(f"{BUILTINS}: builtin_functions! is not closed")


def inventory():
    """`{name: kind}` for every builtin bigquerysql can resolve by a written name.

    Exclude `$`-prefixed internal names and entries without signatures, matching
    `is_internal()` and `is_resolvable()` in `builtins.rs`. Reject unknown
    dispatch kinds. Include aliases under their entry's kind.
    """
    kinds = {}
    for name, dispatch, body in macro_entries(BUILTINS.read_text()):
        if dispatch not in DISPATCH_KINDS:
            sys.exit(
                f"{BUILTINS}: entry {name!r} has unknown dispatch kind {dispatch!r}. "
                f"Add it to DISPATCH_KINDS with a call shape, or `None` if it cannot "
                f"be called by name."
            )
        kind = DISPATCH_KINDS[dispatch]
        if kind is None or name.startswith("$") or not HAS_SIGNATURES.search(body):
            continue
        kinds[name] = kind
        aliases = ALIASES.search(body)
        for alias in re.findall(r'"([^"]+)"', aliases.group(1)) if aliases else []:
            kinds[alias] = kind
    return kinds


def calls(name, kind, types, windows):
    """Every statement calling `name` with one argument of each named type.

    One statement, except for an analytic name, which gets one per window in
    `windows` — see `ENUMERATED_WINDOWS` for why one window cannot serve.
    """
    inner = f"{name.upper()}({', '.join(VALUES[t] for t in types)})"
    if kind == "analytic":
        return [f"SELECT {inner} OVER {window}{FROM_CLAUSE}" for window in windows]
    if kind == "aggregate":
        return [f"SELECT {inner}{FROM_CLAUSE}"]
    return [f"SELECT {inner}"]


def emit(rows, out, windows):
    """Write `<out>.sql` and `<out>.map` from `[(name, kind, types)]`."""
    seen = set()
    sql_path, map_path = pathlib.Path(f"{out}.sql"), pathlib.Path(f"{out}.map")
    with open(sql_path, "w") as sql_file, open(map_path, "w") as map_file:
        for name, kind, types in rows:
            for sql in calls(name, kind, types, windows):
                if sql in seen:
                    continue
                seen.add(sql)
                sql_file.write(sql + "\n")
                map_file.write("\t".join([sql, name, kind, "|".join(types)]) + "\n")
    print(f"{sql_path}: {len(seen)} case(s)", file=sys.stderr)


def read_map(path):
    rows = {}
    with open(path) as f:
        for line in f:
            sql, name, kind, types = line.rstrip("\n").split("\t")
            rows[sql] = (name, kind, types.split("|") if types else [])
    return rows


def accepted(path):
    """The SQL of every case bigquerysql accepted, from an `analyze_lines` TSV."""
    keep = set()
    with open(path) as f:
        for line in f:
            fields = line.rstrip("\n").split("\t")
            if len(fields) >= 2 and fields[1] == "ACCEPTS":
                keep.add(fields[0])
    return keep


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="command", required=True)

    p_arity = sub.add_parser("arity", help="enumerate every name at this arity, whole")
    p_arity.add_argument("n", type=int)
    p_arity.add_argument("--out", required=True)

    p_extend = sub.add_parser("extend", help="one more argument on every accepted prefix")
    p_extend.add_argument("prefixes", help="the previous round's <out>.map")
    p_extend.add_argument("answers", help="the `analyze_lines` TSV for that round")
    p_extend.add_argument("--out", required=True)

    p_listing = sub.add_parser("listing", help="one unmatchable call per name per arity")
    p_listing.add_argument("--out", required=True)
    p_listing.add_argument("--max-arity", type=int, default=4)

    args = parser.parse_args()
    kinds = inventory()
    print(f"{len(kinds)} registered name(s)", file=sys.stderr)

    if args.command == "arity":
        rows = []
        for name, kind in sorted(kinds.items()):
            if args.n == 0:
                rows.append((name, kind, []))
            elif args.n == 1:
                rows.extend((name, kind, [t]) for t in VALUES)
            elif args.n == 2:
                rows.extend((name, kind, [a, b]) for a in VALUES for b in VALUES)
            else:
                sys.exit("whole enumeration is only sane up to arity 2; use `extend`")
        emit(rows, args.out, ENUMERATED_WINDOWS)
    elif args.command == "extend":
        prefixes, keep = read_map(args.prefixes), accepted(args.answers)
        rows = [
            (name, kind, types + [t])
            for sql, (name, kind, types) in prefixes.items()
            if sql in keep
            for t in VALUES
        ]
        print(f"{len(keep)} accepted prefix(es)", file=sys.stderr)
        emit(rows, args.out, ENUMERATED_WINDOWS)
    else:
        rows = [
            (name, kind, ["UNMATCHABLE"] * arity)
            for name, kind in sorted(kinds.items())
            for arity in range(1, args.max_arity + 1)
        ]
        VALUES["UNMATCHABLE"] = UNMATCHABLE
        emit(rows, args.out, LISTING_WINDOWS)


if __name__ == "__main__":
    main()
