//! The array an operator reads, `x IN UNNEST(arr.f)`: there, and in a call of FLATTEN, a field access
//! reaches through an array, and `arr.f` holds the `f` of every element of `arr`.

use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::expr::subquery::mark_parameter_references_correlated;
use crate::analyzer::functions::{argument_value, misplaced_argument};
use crate::analyzer::{Analyzer, Scope, project_scan};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;
use std::sync::Arc;

const PRODUCER: &str = "$flatten";

/// The arrays that a path reaches through and the column for the elements of each. An array may
/// be read from an element of the one before it.
pub(crate) type FlattenedArrays = Vec<(r::Expr, r::ResolvedColumn)>;

impl Analyzer<'_> {
    pub(super) fn resolve_operand_and_array(
        &mut self,
        operand: &ast::Expr,
        array: &ast::Expr,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        let operand = self.resolve_expr(operand, scope)?;
        let mut arrays = Vec::new();
        let mut array = self.resolve_through_arrays(array, scope, &mut arrays)?;
        if !arrays.is_empty() {
            array = self.flattened_array(array, arrays);
        }
        Ok(vec![operand, array])
    }

    /// Finds the errors in the arguments of a call of FLATTEN, which BigQuery reads before it says
    /// that it does not have the function.
    pub(super) fn check_flatten_arguments(
        &mut self,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<()> {
        if !matches!(call.args.len(), 1 | 2) {
            reject!(
                call.span,
                "Number of arguments does not match for function FLATTEN. Supported signature: \
                 FLATTEN(ARRAY, [depth => INT64])"
            );
        }
        for (index, arg) in call.args.iter().enumerate() {
            let value = argument_value(arg);
            if index == 0 {
                self.resolve_through_arrays(value, scope, &mut Vec::new())?;
            } else {
                self.resolve_expr(value, scope)?;
            }
        }
        match misplaced_argument(&call.args.input().names) {
            Some(misplaced) => Err(misplaced.error("GoogleSQL:flatten")),
            None => Ok(()),
        }
    }

    fn resolve_through_arrays(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        arrays: &mut FlattenedArrays,
    ) -> Result<r::Expr> {
        match expr.unparenthesized() {
            ast::Expr::Path(path) => self.resolve_path(path, scope, Some(arrays)),
            ast::Expr::DotIdentifier { expr, name, .. } => self.one_level_deeper(|analyzer| {
                let base = analyzer.resolve_through_arrays(expr, scope, arrays)?;
                let base = analyzer.element_of(base, arrays);
                analyzer.resolve_field_access(base, name)
            }),
            ast::Expr::ArrayElement {
                array,
                position,
                bracket_loc,
                span,
            } => self.one_level_deeper(|analyzer| {
                let base = analyzer.resolve_through_arrays(array, scope, arrays)?;
                let position = position.unparenthesized();
                if arrays.is_empty() {
                    analyzer.resolve_subscript(base, position, bracket_loc.span, *span, scope)
                } else {
                    analyzer.resolve_array_element(base, position, *span, scope)
                }
            }),
            _ => self.resolve_expr(expr, scope),
        }
    }

    /// The element of `expr` if it is an array, which joins `arrays`, and `expr` if it is none.
    pub(super) fn element_of(&mut self, expr: r::Expr, arrays: &mut FlattenedArrays) -> r::Expr {
        let Type::Array(element) = expr.ty() else {
            return expr;
        };
        let element = self.new_column_with_collation(
            PRODUCER,
            "element".into(),
            Type::clone(element),
            expr.value_collation().child(0).clone(),
        );
        arrays.push((expr, element.clone()));
        r::Expr::local_column_ref(element)
    }

    /// `ARRAY(SELECT expr FROM UNNEST(array) AS element, ..)`.
    fn flattened_array(&mut self, expr: r::Expr, mut arrays: FlattenedArrays) -> r::Expr {
        let expr = self.element_of(expr, &mut arrays);
        let ty = Type::Array(Arc::new(expr.ty().clone()));
        let input = arrays
            .into_iter()
            .fold(None, |input: Option<r::Scan>, (array, element)| {
                let mut column_list = input
                    .as_ref()
                    .map_or(Vec::new(), |scan| scan.column_list().to_vec());
                column_list.push(element.clone());
                Some(r::Scan::Array(Box::new(r::ArrayScan {
                    hint_list: Vec::new(),
                    input: input.map(r::Spine::new),
                    array_expr: array,
                    element_column: element,
                    array_offset_column: None,
                    join_expr: None,
                    is_outer: false,
                    column_list,
                })))
            });
        let (column, computed) = self.passthrough_or_compute(expr, PRODUCER, "field".into());
        self.recorded_column_access.insert(column.id);
        let input = input.expect("a path that flattens reaches through an array");
        let mut subquery = project_scan(input, computed.into_iter().collect(), vec![column]);
        let parameter_list = self.correlation_parameters(&subquery);
        mark_parameter_references_correlated(&mut subquery, &parameter_list);
        r::Expr::SubqueryExpr(Box::new(r::SubqueryExpr {
            hint_list: Vec::new(),
            subquery_type: r::SubqueryType::Array,
            parameter_list,
            in_expr: None,
            subquery: Box::new(subquery),
            ty,
            in_collation: Default::default(),
        }))
    }
}
