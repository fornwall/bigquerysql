use super::{assert_cases, assert_well_formed, catalog};
use bigquerysql::ast::{Expr, StatementKind};
use bigquerysql::service::script::{
    StatementCheck, analyze_expression, analyze_variable_type, expression_evaluation,
    statement_check, unsupported_dynamic_statement, validate,
};
use bigquerysql::types::StructField;
use bigquerysql::{AnalyzeOptions, Error, Type, parse_expression, parse_script};
use std::collections::HashMap;
use std::sync::Arc;

/// Checks the rules on a script as a whole.
pub(crate) fn validated(sql: &str) -> Result<String, Error> {
    validate(&parse_script(sql)?, sql, &[])?;
    Ok(String::new())
}

/// Analyzes the types and values of a script's `DECLARE` and `SET` statements. The tree of a
/// value follows whether a dry run folds it; another statement gives the name under which
/// `EXECUTE IMMEDIATE` refuses it.
pub(crate) fn variables(sql: &str) -> Result<String, Error> {
    let script = parse_script(sql)?;
    let mut declared = HashMap::new();
    let mut found = String::new();
    let value = |found: &mut String, value: &Expr, ty: Option<&Type>| -> Result<Type, Error> {
        let fold = |value: &_| {
            *found += &format!("{:?} ", expression_evaluation(value));
            false
        };
        let options = AnalyzeOptions::default();
        let value = analyze_expression(value, sql, &catalog(), &options, ty, fold)?;
        let ty = value.expression().ty().clone();
        let statement = value.into_query().into_statement();
        assert_well_formed(sql, &statement);
        *found += &statement.debug_string();
        Ok(ty)
    };
    for statement in &script.statements {
        match &statement.kind {
            StatementKind::VariableDeclaration(declaration) => {
                let ty = declaration.ty.as_ref();
                let mut ty = ty
                    .map(|ty| analyze_variable_type(ty, sql))
                    .transpose()?
                    .map(|ty| ty.ty);
                if let Some(default) = &declaration.default {
                    ty = Some(value(&mut found, default, ty.as_ref())?);
                }
                let ty = ty.expect("a type or a default");
                declared.extend(
                    declaration
                        .names
                        .iter()
                        .map(|name| (name.name.clone(), ty.clone())),
                );
            }
            StatementKind::SingleAssignment(set) => {
                value(&mut found, &set.value, Some(&declared[&set.variable.name]))?;
            }
            StatementKind::AssignmentFromStruct(set) => {
                let fields = set
                    .variables
                    .iter()
                    .map(|name| declared[&name.name].clone());
                let ty = Type::Struct(Arc::new(fields.map(StructField::unnamed).collect()));
                value(&mut found, &set.value, Some(&ty))?;
            }
            other => {
                let name = unsupported_dynamic_statement(other);
                found += &format!("{}\n", name.unwrap_or("dynamic"));
            }
        }
    }
    Ok(found)
}

#[test]
fn a_session_name_can_be_replaced_only_by_a_new_top_level_declaration() {
    assert_cases(
        |sql| {
            validate(&parse_script(sql)?, sql, &["v"])?;
            Ok(String::new())
        },
        "
        DECLARE v INT64 DEFAULT v+1; SELECT v;
        BEGIN DECLARE v INT64; END;
          Variable 'v' redeclaration at [1:15]
        DECLARE v INT64; DECLARE v INT64;
          Variable 'v' redeclaration at [1:26]
        FOR v IN (SELECT 1 AS n) DO SELECT v; END FOR;
          Variable 'v' redeclaration at [1:5]
        BEGIN DECLARE other INT64; END; BEGIN DECLARE other INT64; END;
        ",
    );
}

#[test]
fn a_script_value_is_folded_once_after_its_coercion() {
    let analyze = |sql: &str, ty: Option<Type>, folds: bool| {
        let mut offered = Vec::new();
        let value = parse_expression(sql).unwrap();
        let options = AnalyzeOptions::default();
        let analysis =
            analyze_expression(&value, sql, &catalog(), &options, ty.as_ref(), |value| {
                offered.push(value.ty().clone());
                folds
            });
        (analysis.is_ok(), offered)
    };
    assert_eq!(
        analyze("1 + 2", Some(Type::Float64), true),
        (true, vec![Type::Float64])
    );
    assert_eq!(analyze("missing", None, true), (false, vec![]));
    assert_eq!(
        analyze("STRUCT(1)", Some(Type::Int64), true),
        (false, vec![])
    );
    // Folding a call retires its refusal at run time.
    for sql in [
        "SAFE.ARRAY_LENGTH([1])",
        "ARRAY_IS_DISTINCT([1.0, 2.0])",
        "COLLATE('a', 'binary')",
    ] {
        assert!(analyze(sql, None, true).0, "{sql}");
        assert!(!analyze(sql, None, false).0, "{sql}");
    }
}

/// Measured by dry runs of each statement, with and without an error in it, before a statement
/// that has one.
#[test]
fn a_check_of_a_script_ends_at_a_statement_that_changes_what_later_ones_read() {
    use StatementCheck::{Continue, Skip, Stop};
    for (sql, expected) in [
        ("CREATE TEMP TABLE t (a INT64)", Skip),
        ("CREATE TEMP FUNCTION f() AS (1)", Continue),
        ("CREATE MATERIALIZED VIEW v AS SELECT 1 AS a", Skip),
        ("CREATE SEARCH INDEX i ON t(ALL COLUMNS)", Skip),
        ("ALTER TABLE t ADD COLUMN b INT64", Stop),
        ("ALTER TABLE t ALTER COLUMN a SET DATA TYPE NUMERIC", Stop),
        ("ALTER TABLE t ALTER COLUMN a SET DEFAULT 1", Continue),
        ("ALTER TABLE t SET OPTIONS (description = 'd')", Continue),
        ("ALTER SCHEMA d SET OPTIONS (description = 'd')", Skip),
        ("DROP TABLE t", Stop),
        ("DROP MATERIALIZED VIEW v", Skip),
        ("DROP INDEX i", Stop),
        ("EXECUTE IMMEDIATE 'SELECT 1'", Stop),
    ] {
        let script = parse_script(sql).expect(sql);
        assert_eq!(statement_check(&script.statements[0]), expected, "{sql}");
    }
}
