-- The tables, views and graphs in `sq_scratch` that recorded replies rest on. Recreate dropped
-- ones by executing this file as one script with `scripts/bq_oracle.py raw --real --refresh`.

-- The fixture `analyze_lines` mirrors in its own catalog, so a sweep can ask
-- about a *column* argument and not only a literal: GoogleSQL's
-- `EXPLICIT_OR_LITERAL` coercions fire for a literal and not for a column.
CREATE TABLE IF NOT EXISTS sq_scratch.sweep (
  c_bool BOOL, c_int64 INT64, c_float64 FLOAT64,
  c_numeric NUMERIC, c_bignumeric BIGNUMERIC,
  c_string STRING, c_bytes BYTES,
  c_date DATE, c_datetime DATETIME, c_time TIME, c_timestamp TIMESTAMP,
  c_interval INTERVAL, c_json JSON,
  c_arr_int64 ARRAY<INT64>, c_arr_string ARRAY<STRING>, c_arr_float64 ARRAY<FLOAT64>,
  c_struct STRUCT<x INT64>
);

-- The primary-key fixtures. A `FOREIGN KEY` is checked against the referenced
-- table's key, so its shape is what the sentences turn on and one table cannot
-- show them all: `pk_t` reads the plural count and a single offender, `pk_one`
-- the singular (`has 1 primary key`), and `pk_two` which of several offenders
-- is named. Most of the probes in `tests/analyze/keys_and_constraints.txt`
-- rest on these.
CREATE TABLE IF NOT EXISTS sq_scratch.pk_t (
  id INT64, sub STRING, other INT64,
  PRIMARY KEY (id, sub) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk1_t (
  id INT64, other INT64,
  PRIMARY KEY (id) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk_one (
  k INT64, x INT64, y INT64,
  PRIMARY KEY (k) NOT ENFORCED
);
CREATE TABLE IF NOT EXISTS sq_scratch.pk_two (
  a INT64, b INT64, c INT64, d INT64,
  PRIMARY KEY (a, b) NOT ENFORCED
);

-- The only way to hold a MEASURE value in BigQuery: declared as a graph
-- property and read back through `GRAPH_EXPAND`. Without this graph every such
-- probe answers `Not found: Property graph`, which reads as a language verdict
-- and is not one. `bigquerysql-compliance`'s ENABLE_MEASURES row rests on it.
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.mg
NODE TABLES (
  sq_scratch.sweep KEY(c_int64)
    PROPERTIES(c_int64, MEASURE(SUM(c_int64)) AS total, MEASURE(COUNT(c_int64)) AS cnt)
);

-- The property graphs `smallquery-spectests`' `gql/graphs-within-sql/graph-expand.yml` asks
-- about. GRAPH_EXPAND names each result column `{element table}_{property}`
-- and reads the node tables alone, so no single graph shows the rule: `g2` is
-- the happy path, `g6` the same table under an alias, `g1` adds an edge table
-- that contributes nothing, and `g3`/`g4`/`g5` are the three multi-node-table
-- answers. A case naming a dropped graph silently starts measuring
-- `Not found: Property graph`.
CREATE TABLE IF NOT EXISTS sq_scratch.g_person AS
  SELECT * FROM UNNEST([STRUCT(1 AS id, 'ann' AS name), (2, 'bob'), (3, 'cid')]);
CREATE TABLE IF NOT EXISTS sq_scratch.g_knows AS
  SELECT * FROM UNNEST([STRUCT(1 AS src, 2 AS dst, 'x' AS since), (2, 3, 'y')]);

CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g1
  NODE TABLES (sq_scratch.pk1_t KEY (id) LABEL Person PROPERTIES (id, other))
  EDGE TABLES (sq_scratch.pk_t KEY (id, sub)
    SOURCE KEY (id) REFERENCES pk1_t DESTINATION KEY (id) REFERENCES pk1_t
    LABEL Knows PROPERTIES (other));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g2
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g3
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name),
               sq_scratch.pk1_t   KEY (id) LABEL Other  PROPERTIES (id, other));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g4
  NODE TABLES (sq_scratch.g_person KEY (id) LABEL Person PROPERTIES (id, name),
               sq_scratch.pk1_t   KEY (id) LABEL Other  PROPERTIES (id, other))
  EDGE TABLES (sq_scratch.g_knows KEY (src, dst)
    SOURCE KEY (src) REFERENCES g_person DESTINATION KEY (dst) REFERENCES pk1_t
    LABEL Knows PROPERTIES (since));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g5
  NODE TABLES (sq_scratch.pk1_t  KEY (id)     LABEL A PROPERTIES (id, other),
               sq_scratch.pk_two KEY (a, b)   LABEL B PROPERTIES (a, b, c, d))
  EDGE TABLES (sq_scratch.pk_one KEY (k)
    SOURCE KEY (k) REFERENCES pk1_t DESTINATION KEY (x, y) REFERENCES pk_two
    LABEL AB PROPERTIES (k));
CREATE PROPERTY GRAPH IF NOT EXISTS sq_scratch.g6
  NODE TABLES (sq_scratch.g_person AS p KEY (id) LABEL Person PROPERTIES (id, name));

-- The `CREATE TABLE ... LIKE/CLONE/COPY` sources, each isolating one part of
-- what those forms carry over: `lcc_data` has rows, `lcc_src` a PARTITION BY,
-- CLUSTER BY, description and labels, `lcc_nn` a NOT NULL column and a PRIMARY
-- KEY, and `lcc_view` is the object kind all three refuse.
--
-- `lcc_src` uses CURRENT_DATE deliberately: `sq_scratch` carries a 60-day
-- default partition expiration, so a fixed 2024 date would create a table
-- whose partitions are expired on arrival.
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_data
  OPTIONS(description='data source', labels=[('env','test')])
  AS SELECT 1 AS id, 'a' AS s UNION ALL SELECT 2 AS id, 'b' AS s;
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_src
  PARTITION BY d CLUSTER BY s
  OPTIONS(description='source table', labels=[('env','test')])
  AS SELECT 1 AS id, CURRENT_DATE() AS d, 'a' AS s
     UNION ALL SELECT 2 AS id, DATE_SUB(CURRENT_DATE(), INTERVAL 1 DAY) AS d, 'b' AS s;
CREATE TABLE IF NOT EXISTS sq_scratch.lcc_nn (
  id INT64 NOT NULL, s STRING,
  PRIMARY KEY (id) NOT ENFORCED
) OPTIONS(description='nn source');
CREATE VIEW IF NOT EXISTS sq_scratch.lcc_view AS SELECT id, s FROM sq_scratch.lcc_data;

-- `require_partition_filter` sources, one per partitioning kind: the gate is
-- decided by partition-elimination analysis, which answers differently across
-- the kinds, so a sweep needs all five. `sq_pf_plain` is the unpartitioned
-- table those probes correlate against. `smallquery-spectests`
-- query/querying_partitioned_tables.yml carries what they measured.
--
-- `sq_pf_t` and `sq_pf_plain` also exist in `smallquery-billing`, where the
-- same gate over a DELETE/UPDATE/MERGE can be asked; run this file with
-- `--project smallquery-billing` to recreate them.
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_t (d DATE, x INT64)
  PARTITION BY d OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_ts (t TIMESTAMP, x INT64)
  PARTITION BY TIMESTAMP_TRUNC(t, DAY) OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_dt (dt DATETIME, x INT64)
  PARTITION BY DATETIME_TRUNC(dt, DAY) OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_int (id INT64, x INT64)
  PARTITION BY RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10))
  OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_ing (x INT64)
  PARTITION BY _PARTITIONDATE OPTIONS(require_partition_filter=TRUE);
CREATE TABLE IF NOT EXISTS sq_scratch.sq_pf_plain (d DATE, a INT64);
