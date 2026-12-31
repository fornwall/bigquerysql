use super::{assert_cases, assert_well_formed, catalog, options};
use bigquerysql::ast::Expr;
use bigquerysql::resolved::{self as r, Value};
use bigquerysql::service::analyze_script;
use bigquerysql::service::script::{
    StepEvaluator, assign_variables, expression_evaluation, validate,
};
use bigquerysql::{
    AnalyzeOptions, Catalog, Error, Type, Variables, analyze_expression, parse_expression,
    parse_script,
};

/// Checks the rules on a script as a whole.
pub(crate) fn validated(sql: &str) -> Result<String, Error> {
    validate(&parse_script(sql)?, sql, &[])?;
    Ok(String::new())
}

/// The tree of the statement whose result a dry run of a script returns.
pub(crate) fn dry_run(sql: &str) -> Result<String, Error> {
    dry_run_against(&catalog(), sql)
}

pub(crate) fn dry_run_against(catalog: &dyn Catalog, sql: &str) -> Result<String, Error> {
    let script = parse_script(sql)?;
    let answer = analyze_script(&script, sql, catalog, &AnalyzeOptions::default())?;
    let Some(answer) = answer else {
        return Ok("-".to_owned());
    };
    assert_well_formed(sql, answer.statement());
    Ok(answer.statement().debug_string())
}

/// Finds the values of variables, and writes the tree of each after whether a dry run folds it.
struct Values<'a> {
    sql: &'a str,
    options: AnalyzeOptions,
    found: String,
}

impl StepEvaluator for Values<'_> {
    type Error = Error;

    fn variables(&mut self) -> &mut Variables {
        &mut self.options.variables
    }

    fn expression(
        &mut self,
        value: &Expr,
        ty: Option<&Type>,
    ) -> Result<(Type, Option<Value>), Error> {
        let mut fold = |value: &_| {
            self.found += &format!("{:?} ", expression_evaluation(value));
            false
        };
        let value = analyze_expression(
            value,
            self.sql,
            &catalog(),
            &self.options,
            ty,
            Some(&mut fold),
        )?;
        let ty = value.expression().ty().clone();
        let statement = value.into_query().into_statement();
        assert_well_formed(self.sql, &statement);
        self.found += &statement.debug_string();
        Ok((ty, None))
    }
}

/// Analyzes the types and values of a script's `DECLARE` and `SET` statements.
pub(crate) fn variables(sql: &str) -> Result<String, Error> {
    let mut values = Values {
        sql,
        options: options(),
        found: String::new(),
    };
    for statement in &parse_script(sql)?.statements {
        assign_variables(statement, sql, &mut values)?;
    }
    Ok(values.found)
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
        let mut fold = |value: &r::Expr| {
            offered.push(value.ty().clone());
            folds
        };
        let ty = ty.as_ref();
        let analysis = analyze_expression(&value, sql, &catalog(), &options, ty, Some(&mut fold));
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
