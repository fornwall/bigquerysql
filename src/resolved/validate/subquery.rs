use super::{Validator, ViolationKind};
use crate::resolved::{SubqueryExpr, SubqueryType};
use crate::types::Type;

impl Validator<'_> {
    pub(super) fn check_subquery_expr(&mut self, subquery: &SubqueryExpr) {
        let columns = subquery.subquery.column_list();
        let is_in = subquery.subquery_type == SubqueryType::In;
        self.report_if(
            is_in != subquery.in_expr.is_some(),
            ViolationKind::ContradictoryStatementModifiers,
            "SubqueryExpr",
            || "in_expr must be present exactly for IN subqueries",
        );
        self.report_if(
            !is_in && subquery.in_collation.is_specified(),
            ViolationKind::TypeMismatch,
            "SubqueryExpr",
            || "in_collation is specified for a non-IN subquery",
        );
        if let Some(in_expr) = &subquery.in_expr {
            self.check_collation("SubqueryExpr", in_expr.ty(), &subquery.in_collation);
            if let Some(output) = columns.first() {
                self.check_collation("SubqueryExpr", &output.ty, &subquery.in_collation);
                self.report_if(
                    is_in && !in_expr.ty().equivalent(&output.ty),
                    ViolationKind::TypeMismatch,
                    "SubqueryExpr",
                    || {
                        format!(
                            "IN operand has type {}, but the output column has type {}",
                            in_expr.ty().debug_string(),
                            output.ty.debug_string(),
                        )
                    },
                );
            }
        }
        if subquery.subquery_type != SubqueryType::Exists {
            self.report_if(
                columns.len() != 1,
                ViolationKind::LengthMismatch,
                "SubqueryExpr",
                || {
                    format!(
                        "{} subquery requires one output column, found {}",
                        subquery.subquery_type.label(),
                        columns.len(),
                    )
                },
            );
        }
        let (actual, expected, field) = match subquery.subquery_type {
            SubqueryType::Scalar => (&subquery.ty, columns.first().map(|c| &c.ty), "result"),
            SubqueryType::Array => {
                let Some(element) = subquery.ty.array_element() else {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "SubqueryExpr",
                        format!(
                            "ARRAY subquery result has type {}, not ARRAY",
                            subquery.ty.debug_string(),
                        ),
                    );
                    return;
                };
                (element, columns.first().map(|c| &c.ty), "element")
            }
            SubqueryType::Exists | SubqueryType::In => (&subquery.ty, Some(&Type::Bool), "result"),
        };
        if let Some(expected) = expected {
            self.report_if(
                !actual.equals(expected),
                ViolationKind::TypeMismatch,
                "SubqueryExpr",
                || {
                    format!(
                        "{} subquery {field} has type {}, not {}",
                        subquery.subquery_type.label(),
                        actual.debug_string(),
                        expected.debug_string(),
                    )
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{Violation, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{Expr, Scan, Statement, Value};
    use crate::types::{Collation, StructField};
    use std::sync::Arc;

    const SUBQUERIES: [&str; 4] = [
        "SELECT (SELECT 1)",
        "SELECT ARRAY(SELECT 1)",
        "SELECT 1 IN (SELECT 1)",
        "SELECT EXISTS(SELECT 1)",
    ];

    fn subquery_violations(statement: &Statement) -> Vec<Violation> {
        validate(statement)
            .into_iter()
            .filter(|violation| violation.node == "SubqueryExpr")
            .collect()
    }

    #[test]
    fn subquery_results_match_their_kind_and_output_type() {
        for (sql, ty) in SUBQUERIES
            .map(|sql| (sql, Type::String))
            .into_iter()
            .chain([(
                "SELECT ARRAY(SELECT 1)",
                Type::Array(Arc::new(Type::String)),
            )])
        {
            let statement = perturbed!(sql,
                NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.ty = ty.clone());
            let violations = subquery_violations(&statement);
            assert_eq!(violations.len(), 1, "{sql}: {ty:?}: {violations:?}");
            assert_eq!(violations[0].kind, ViolationKind::TypeMismatch);
        }
    }

    #[test]
    fn value_subqueries_require_exactly_one_output_column() {
        for sql in &SUBQUERIES[..3] {
            for count in [0, 2] {
                let statement = perturbed!(sql,
                NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                    let Scan::Project(project) = subquery.subquery.as_mut() else {
                        panic!("a SELECT literal produces a projection");
                    };
                    let column = project.column_list[0].clone();
                    project.column_list.resize(count, column);
                });
                let violations = subquery_violations(&statement);
                assert_eq!(violations.len(), 1, "{sql}: {count}: {violations:?}");
                assert_eq!(violations[0].kind, ViolationKind::LengthMismatch);
            }
        }
    }

    #[test]
    fn only_in_subqueries_have_a_comparison_operand() {
        for sql in SUBQUERIES {
            let statement = perturbed!(sql,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.in_expr = subquery.in_expr.is_none().then(|| Box::new(int64(1)));
            });
            let violations = subquery_violations(&statement);
            assert_eq!(violations.len(), 1, "{sql}: {violations:?}");
            assert_eq!(
                violations[0].kind,
                ViolationKind::ContradictoryStatementModifiers,
            );
        }
    }

    #[test]
    fn in_subquery_operands_have_equivalent_types() {
        let statement = perturbed!("SELECT 1 IN (SELECT 1)",
        NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
            subquery.in_expr = Some(Box::new(Expr::Literal {
                value: Value::Bool(true),
                ty: Type::Bool,
                has_explicit_type: false,
                float_literal_id: Default::default(),
            }));
        });
        assert_eq!(
            subquery_violations(&statement),
            vec![Violation {
                kind: ViolationKind::TypeMismatch,
                node: "SubqueryExpr",
                detail: "IN operand has type BOOL, but the output column has type INT64".into(),
            }],
        );
        let statement = perturbed!("SELECT STRUCT(1 AS a) IN (SELECT AS STRUCT 1 AS a)",
        NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
            subquery.in_expr = Some(Box::new(Expr::MakeStruct {
                fields: vec![int64(1)],
                ty: Type::Struct(vec![StructField {
                    name: Some("b".into()),
                    ty: Type::Int64,
                }].into()),
            }));
        });
        assert_eq!(validate(&statement), Vec::new());
    }

    #[test]
    fn comparison_collation_requires_an_in_subquery_and_compatible_types() {
        for (sql, expected_count) in [
            ("SELECT (SELECT 'a')", 1),
            ("SELECT ARRAY(SELECT 'a')", 1),
            ("SELECT EXISTS(SELECT 'a')", 1),
            ("SELECT 1 IN (SELECT 1)", 2),
        ] {
            let statement = perturbed!(sql,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.in_collation = Collation::UndCi;
            });
            let violations = subquery_violations(&statement);
            assert_eq!(violations.len(), expected_count, "{sql}: {violations:?}");
            assert!(
                violations
                    .iter()
                    .all(|v| v.kind == ViolationKind::TypeMismatch)
            );
        }
        analyzed("SELECT COLLATE('a', 'und:ci') IN (SELECT 'A')");
    }

    #[test]
    fn subqueries_accept_structs_coercions_and_exists_projections() {
        for sql in [
            "SELECT (SELECT AS STRUCT 1 AS a, 'x' AS b)",
            "SELECT ARRAY(SELECT AS STRUCT 1 AS a, 'x' AS b)",
            "SELECT EXISTS(SELECT 1, 'x')",
            "SELECT EXISTS(SELECT AS VALUE 1)",
            "SELECT 1 IN (SELECT 1.0)",
            "SELECT STRUCT(1 AS a) IN (SELECT AS STRUCT 1 AS b)",
        ] {
            analyzed(sql);
        }
    }

    #[test]
    fn scalar_and_array_result_types_compare_struct_names_case_insensitively() {
        for sql in [
            "SELECT (SELECT AS STRUCT 1 AS a)",
            "SELECT ARRAY(SELECT AS STRUCT 1 AS a)",
        ] {
            let statement = perturbed!(sql,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                let element = Type::Struct(vec![StructField {
                    name: Some("A".into()),
                    ty: Type::Int64,
                }].into());
                subquery.ty = if subquery.subquery_type == SubqueryType::Array {
                    Type::Array(Arc::new(element))
                } else {
                    element
                };
            });
            assert_eq!(validate(&statement), Vec::new(), "{sql}");
        }
    }
}
