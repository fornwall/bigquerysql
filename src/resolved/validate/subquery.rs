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
