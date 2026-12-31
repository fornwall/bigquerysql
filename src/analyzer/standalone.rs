use super::*;
use crate::analysis::ExpressionAnalysis;
use crate::bigquery::post_resolver::AnalysisRoot;

/// Analyzes an expression parsed from `src`, coerced to `assigned_to` if that is given: on its own,
/// or as a script does if there is a `fold`.
///
/// `fold` returns whether it has evaluated the resolved expression. BigQuery refuses some builtin
/// functions only in an expression of a script that it cannot evaluate up front.
pub fn analyze_expression(
    expr: &ast::Expr,
    src: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    assigned_to: Option<&Type>,
    fold: Option<&mut dyn FnMut(&r::Expr) -> bool>,
) -> Result<ExpressionAnalysis> {
    let node = ast::visit::Node::Expr(expr);
    let mut analyzer = Analyzer::new(catalog, src, node, options);
    analyzer.expr_context = "standalone expression".into();
    if fold.is_some() {
        analyzer.expr_context = "SELECT without FROM clause".into();
        analyzer.function_name_errors = FunctionNameErrors::Deferred(None);
        analyzer
            .read_stored_bodies(Vec::new(), node)
            .map_err(|error| error.with_source(src))?;
    }
    let resolved = analyzer
        .resolve_expr(expr, &Scope::default())
        .and_then(|resolved| match assigned_to {
            Some(target) => analyzer.assign_written_expression(resolved, expr, target),
            None => Ok(resolved),
        })
        .map_err(|error| {
            let earlier = analyzer.function_name_errors.take();
            earlier.unwrap_or(error).with_source(src)
        })?;
    let root = if fold.is_some_and(|fold| fold(&resolved)) {
        AnalysisRoot::FoldedExpression
    } else if let Some(error) = analyzer.function_name_errors.take() {
        return Err(error.with_source(src));
    } else {
        AnalysisRoot::Expression
    };
    let computed = analyzer.compute_column("$query", "$col1".into(), resolved);
    let column = computed.column.clone();
    let output = r::OutputColumn {
        name: column.name.clone(),
        column: column.clone(),
    };
    let query = r::Statement::Query(r::QueryStmt {
        output_columns: vec![output],
        is_value_table: false,
        query: project_scan(r::Scan::SingleRow, vec![computed], vec![column]),
    });
    let analysis = statement::finish_analysis(&mut analyzer, Box::new(query), src, root, None);
    analysis.map(ExpressionAnalysis)
}

impl Analyzer<'_> {
    pub(super) fn assign_written_expression(
        &self,
        resolved: r::Expr,
        written: &ast::Expr,
        target: &Type,
    ) -> Result<r::Expr> {
        let image = written.span().text(self.src);
        self.coerce_expr_to_type(resolved, target, Some(written.span()), &|target_name, _| {
            format!("Cannot coerce expression {image} to type {target_name}")
        })
    }
}
