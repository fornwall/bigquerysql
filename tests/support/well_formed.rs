use bigquerysql::{Catalog, analyze, resolved as r};

#[track_caller]
pub(crate) fn assert_well_formed(sql: &str, stmt: &r::Statement) {
    let violations = r::validate::validate(stmt);
    assert!(
        violations.is_empty(),
        "`{sql}` resolved to a malformed tree:\n{}\n\n{}",
        violations
            .iter()
            .map(|v| format!("  {v}"))
            .collect::<Vec<_>>()
            .join("\n"),
        stmt.debug_string(),
    );
}

#[track_caller]
pub(crate) fn analyzed_against(catalog: &dyn Catalog, sql: &str) -> r::Statement {
    let statement = match analyze(sql, catalog) {
        Ok(analysis) => analysis.into_statement(),
        Err(error) => panic!("`{sql}` should resolve: {error}"),
    };
    assert_well_formed(sql, &statement);
    statement
}
