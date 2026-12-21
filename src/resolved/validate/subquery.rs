use super::{Scope, Validator, ViolationKind};
use crate::resolved::{SubqueryExpr, SubqueryType};
use crate::types::Type;

impl Validator<'_> {
    pub(super) fn check_subquery_expr(&mut self, subquery: &SubqueryExpr, scope: &Scope) {
        const NODE: &str = "SubqueryExpr";
        let parameters = &subquery.parameter_list;
        for parameter in parameters {
            self.check_column_ref(NODE, &parameter.column, parameter.is_correlated, scope);
        }
        let columns = subquery.subquery.column_list();
        let output = columns.first().map(|column| &column.ty);
        let (kind, ty) = (subquery.subquery_type, &subquery.ty);
        let is_in = kind == SubqueryType::In;
        report! { self, NODE,
            UnorderedParameterList if !parameters.is_sorted_by(|a, b| a.column.id < b.column.id) =>
                "parameter_list is not strictly increasing by column id";
            ContradictoryStatementModifiers if is_in != subquery.in_expr.is_some() =>
                "in_expr must be present exactly for IN subqueries";
            TypeMismatch if !is_in && subquery.in_collation.is_specified() =>
                "in_collation is specified for a non-IN subquery";
            LengthMismatch if kind != SubqueryType::Exists && columns.len() != 1 =>
                "{} subquery requires one output column, found {}", kind.label(), columns.len();
        }
        if let Some(operand) = subquery.in_expr.as_ref().map(|expr| expr.ty()) {
            self.check_collation(NODE, operand, &subquery.in_collation);
            if let Some(output) = output {
                self.check_collation(NODE, output, &subquery.in_collation);
                report! { self, NODE,
                    TypeMismatch if is_in && !operand.equivalent(output) =>
                        "IN operand has type {operand}, but the output column has type {output}";
                }
            }
        }
        let (field, actual, expected) = match kind {
            SubqueryType::Scalar => ("result", Some(ty), output),
            SubqueryType::Array => ("element", ty.array_element(), output),
            SubqueryType::Exists | SubqueryType::In => ("result", Some(ty), Some(&Type::Bool)),
        };
        match (actual, expected) {
            (None, _) => report! { self, NODE,
                TypeMismatch => "ARRAY subquery result has type {ty}, not ARRAY";
            },
            (Some(actual), Some(expected)) => report! { self, NODE,
                TypeMismatch if !actual.equals(expected) =>
                    "{} subquery {field} has type {actual}, not {expected}", kind.label();
            },
            (Some(_), None) => {}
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
