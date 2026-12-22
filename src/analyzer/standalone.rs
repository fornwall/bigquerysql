use super::types::CoercionMode;
use crate::analysis::{ExpressionAnalysis, ExpressionContext};
use crate::ast;
use crate::bigquery::post_resolver::AnalysisRoot;
use crate::catalog::Catalog;
use crate::error::{AnalysisKind, Result};
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use crate::types::Type;

pub(crate) fn analyze_expression(
    expr: &ast::Expr,
    src: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    context: ExpressionContext,
    assigned_to: Option<&Type>,
    fold: impl FnOnce(&r::Expr) -> bool,
) -> Result<ExpressionAnalysis> {
    let mut analyzer = super::Analyzer::new(catalog, src, ast::visit::Node::Expr(expr), options);
    analyzer.prefetch.root = Some(ast::visit::Node::Expr(expr));
    if context == ExpressionContext::Script {
        analyzer.function_name_errors = super::FunctionNameErrors::Deferred(None);
    }
    analyzer.expr_context = super::ExprContext::clause(match context {
        ExpressionContext::Standalone => "standalone expression",
        ExpressionContext::Script => "SELECT without FROM clause",
    });
    analyzer.history_timestamps = match context {
        ExpressionContext::Standalone => r::HistoryBoundsEvaluation::Unmeasured,
        ExpressionContext::Script => r::HistoryBoundsEvaluation::AtStatementTime,
    };
    if context == ExpressionContext::Script {
        analyzer
            .read_stored_bodies(Vec::new(), ast::visit::Node::Expr(expr))
            .map_err(|error| error.with_source(src))?;
    }
    let resolved = analyzer
        .resolve_expr(expr, &super::Scope::default())
        .and_then(|resolved| match assigned_to {
            Some(target) => analyzer.assign_written_expression(resolved, expr, target),
            None => Ok(resolved),
        })
        .map_err(|error| {
            analyzer
                .function_name_errors
                .take()
                .unwrap_or(error)
                .with_source(src)
        })?;
    let folded_script = context == ExpressionContext::Script && fold(&resolved);
    if !folded_script && let Some(error) = analyzer.function_name_errors.take() {
        return Err(error.with_source(src));
    }
    let root = if folded_script {
        AnalysisRoot::FoldedExpression
    } else {
        AnalysisRoot::Expression
    };
    let column = analyzer.new_column_for_expr("$query", "$col1", &resolved);
    let mut projected = r::Statement::Query(r::QueryStmt {
        hint_list: Vec::new(),
        output_columns: vec![r::OutputColumn {
            name: column.name.clone(),
            column: column.clone(),
        }],
        is_value_table: false,
        query: super::project_scan(
            r::Scan::SingleRow,
            vec![r::ComputedColumn {
                column: column.clone(),
                expr: resolved,
            }],
            vec![column],
        ),
    });
    analyzer.prune_columns(&mut projected);
    super::statement::finish_analysis(analyzer, projected, src, root, None).map(ExpressionAnalysis)
}

impl super::Analyzer<'_> {
    pub(super) fn assign_written_expression(
        &self,
        resolved: r::Expr,
        written: &ast::Expr,
        target: &Type,
    ) -> Result<r::Expr> {
        let image = written.span().text(self.src);
        self.coerce_expr_to_type(
            resolved,
            target,
            CoercionMode::ImplicitAssignment,
            Some(written.span()),
            AnalysisKind::TypeMismatch,
            &|target_name, _| format!("Cannot coerce expression {image} to type {target_name}"),
        )
    }
}
