# Changelog

All notable changes to this crate are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate is
experimental: any release may change its API.

## Unreleased

### Changed

- `ParsedIn` is removed. Functions that analyze or check an already parsed
  node now take the node and the SQL it was parsed from as two arguments:
  replace `f(ParsedIn::new(node, sql), ...)` with `f(node, sql, ...)`. This
  applies to `analyze_parsed`, `analyze_expression`, `analyze_type` and the
  `service` functions that took a `ParsedIn`.

## 0.2.0 - 2026-12-09

### Fixed

- More SQL that BigQuery rejects is rejected with BigQuery's error, among
  others `OVER` on a differential privacy aggregate, an aggregate over a
  `SELECT` alias that computes a window function, a temporary model's name,
  and a `NULL` or quoted `group_selection_strategy`.

## 0.1.0 - 2026-12-08

The first release.
