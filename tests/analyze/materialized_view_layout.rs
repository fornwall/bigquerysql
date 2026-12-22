use crate::schema::table;
use bigquerysql::catalog::TableKind;
use bigquerysql::column_schema::{PartitionKind, TimeGranularity};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

/// Tables that are partitioned as those of the same names in BigQuery.
pub(crate) fn catalog() -> SimpleCatalog {
    let by_day = PartitionKind::TimeColumn {
        column: "d".to_owned(),
        granularity: TimeGranularity::Day,
    };
    let by_range = PartitionKind::IntegerRange {
        column: "id".to_owned(),
        start: 0,
        end: 100,
        interval: 10,
    };
    let by_ingestion = PartitionKind::IngestionTime {
        granularity: TimeGranularity::Day,
    };
    let mut ingested = table("zzrev_store_5", "a INT64");
    ingested.columns.extend([
        Column::pseudo("_PARTITIONTIME", Type::Timestamp),
        Column::pseudo("_PARTITIONDATE", Type::Date),
    ]);
    let tables = [
        (
            table("lcc_src", "id INT64, d DATE, s STRING"),
            Some(by_day.clone()),
        ),
        (
            table("zz_lcc_part", "id INT64, d DATE, s STRING"),
            Some(by_day.clone()),
        ),
        (table("sq_layout_part", "d TIMESTAMP"), Some(by_day)),
        (table("sq_pf_int", "id INT64, x INT64"), Some(by_range)),
        (ingested, Some(by_ingestion)),
        (
            table(
                "sweep",
                "c_int64 INT64, c_date DATE, c_string STRING, c_arr_int64 ARRAY<INT64>",
            ),
            None,
        ),
    ];
    let mut catalog = SimpleCatalog::new();
    catalog.extend(tables.map(|(table, partitioning)| SimpleTable {
        partitioning,
        ..table
    }));
    catalog.with_table(SimpleTable {
        kind: TableKind::View,
        ..table("a_view", "id INT64")
    })
}
