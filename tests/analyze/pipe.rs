use super::{analyzed, catalog};
use crate::sink::Sink;
use bigquerysql::analyze;

#[test]
fn a_deep_pipe_chain_survives_a_small_stack() {
    const CYCLE: &str =
        " |> WHERE true |> SELECT COUNT(*) OVER () AS x |> ORDER BY 1 |> LIMIT 9 |> DISTINCT";
    const CYCLES: usize = 2_000;
    const SCANS_PER_CYCLE: usize = 6;
    const STACK: usize = 128 * 1024;

    let sql = format!("SELECT 1 AS x FROM t{}", CYCLE.repeat(CYCLES));
    let stmt = analyze(&sql, &catalog())
        .expect("a deep pipe chain analyzes")
        .into_statement();
    let links = CYCLES * SCANS_PER_CYCLE;

    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let copy = stmt.clone();
            assert!(copy == stmt, "a clone of a deep pipe chain differs from it");
            let mut sink = Sink(0);
            std::fmt::write(&mut sink, format_args!("{stmt:?}")).expect("Debug renders");
            assert!(
                sink.0 > links * 20,
                "the rendering is truncated: {} bytes for {links} scans",
                sink.0
            );
            drop(copy);
            drop(stmt);
        })
        .expect("spawn")
        .join()
        .expect("each single-input scan in a pipe chain must be a spine, not a box");
}

#[test]
fn a_deep_pipe_set_operation_chain_survives_a_small_stack() {
    let depth = 2_000;
    let mut sql = String::from("SELECT 1");
    for _ in 0..depth {
        sql.push_str(" |> UNION ALL (SELECT 1)");
    }
    let statement = analyzed(&sql);
    // Each pipe operator resolves to one nested set-operation scan.
    assert_eq!(
        statement.debug_string().matches("SetOperationScan").count(),
        depth,
    );

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let copy = statement.clone();
            assert!(statement == copy, "the clone differs");
            let rendering = format!("{statement:?}");
            assert!(
                rendering.len() > depth * 50,
                "truncated: {} bytes for {depth} levels",
                rendering.len()
            );
            drop(copy);
            drop(statement);
        })
        .expect("spawn")
        .join()
        .expect("a deep pipe set-operation statement overflowed the stack");
}

#[test]
fn a_deprecation_warning_shows_its_line_and_a_caret() {
    let sql = "select 1 x\nfrom t |> window sum(x) OVER () AS s\n";
    let analysis = bigquerysql::analyze(sql, &super::catalog()).unwrap();
    let [warning] = analysis.deprecation_warnings() else {
        panic!("one warning")
    };
    assert_eq!(warning.kind(), bigquerysql::DeprecationKind::PipeWindow);
    let caret = " ".repeat(7) + "^";
    assert_eq!(
        warning.caret_string(sql),
        "The pipe WINDOW operator is deprecated; Use EXTEND instead at [2:8]\n\
         from t |> window sum(x) OVER () AS s\n"
            .to_owned()
            + &caret
    );
}
