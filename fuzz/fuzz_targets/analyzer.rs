#![no_main]

use bigquerysql::{
    Analysis, AnalyzeOptions, Column, Error, QueryParameters, SimpleCatalog, SimpleTable, Type,
    analyze, analyze_statements, analyze_with, catalog::SimplePropertyGraph, types::StructField,
};
use libfuzzer_sys::fuzz_target;
use std::sync::{Arc, OnceLock};

fn catalog() -> &'static SimpleCatalog {
    static CATALOG: OnceLock<SimpleCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        SimpleCatalog::new()
            .with_property_graph(SimplePropertyGraph::new(["g"]))
            .with_table(SimpleTable::new(
                "t",
                vec![
                    Column::new("id", Type::Int64),
                    Column::new("name", Type::String),
                    Column::new("score", Type::Float64),
                    Column::new("active", Type::Bool),
                    Column::new("tags", Type::Array(Arc::new(Type::String))),
                    Column::new(
                        "details",
                        Type::Struct(Arc::new(vec![
                            StructField {
                                name: Some("count".to_string()),
                                ty: Type::Int64,
                            },
                            StructField {
                                name: Some("label".to_string()),
                                ty: Type::String,
                            },
                        ])),
                    ),
                    Column::new("created_at", Type::Timestamp),
                    Column::new("amount", Type::Numeric),
                    Column::new("payload", Type::Json),
                ],
            ))
            .with_table(SimpleTable::new(
                "u",
                vec![
                    Column::new("id", Type::Int64),
                    Column::new("t_id", Type::Int64),
                    Column::new("note", Type::String),
                ],
            ))
    })
}

fn options() -> &'static AnalyzeOptions {
    static OPTIONS: OnceLock<AnalyzeOptions> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
            ("cutoff", Type::Int64),
            ("needle", Type::String),
        ]))
    })
}

fn consume_result(result: Result<Analysis, Error>, sql: &str) {
    match result {
        Ok(analysis) => {
            let _ = analysis.statement().debug_string();
            for warning in analysis.deprecation_warnings() {
                let span = warning.span();
                assert!(span.start <= span.end, "inverted warning span {span:?}");
                assert!(span.end <= sql.len(), "out-of-bounds warning span {span:?}");
                let _ = warning.caret_string(sql);
            }
        }
        Err(error) => {
            let _ = error.to_string();
            let _ = error.upstream_string();
            let _ = error.bigquery_string();
            let _ = error.caret_string(sql);
        }
    }
}

fuzz_target!(|sql: &str| {
    let catalog = catalog();
    let options = options();

    consume_result(analyze(sql, catalog), sql);
    consume_result(analyze_with(sql, catalog, options), sql);

    for analysis in analyze_statements(sql, catalog, &AnalyzeOptions::default()) {
        consume_result(analysis, sql);
    }
    for analysis in analyze_statements(sql, catalog, options) {
        consume_result(analysis, sql);
    }
});
