use crate::analyzer::{Analyzer, ExprContext, Scope};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;

const ASSERT_SCALAR_CLAUSE: &str = "Expression clause";
const ASSERT_BOOL_CLAUSE: &str = "ASSERT expression";

impl Analyzer<'_> {
    pub(super) fn resolve_assert(&mut self, ast: &ast::AssertStatement) -> Result<r::Statement> {
        let expression = self
            .in_context(ExprContext::clause(ASSERT_SCALAR_CLAUSE), |analyzer| {
                analyzer.resolve_expr(&ast.expr, &Scope::empty())
            })?;
        let expression = self.coerce_to_bool(expression, ASSERT_BOOL_CLAUSE, ast.expr.span())?;
        let description = match &ast.description {
            None => String::new(),
            Some(ast::Expr::StringLiteral { value, .. }) => value.clone(),
            Some(_) => {
                unreachable!("the ASSERT grammar admits only a string literal as the description")
            }
        };
        Ok(r::Statement::Assert(r::AssertStmt {
            hint_list: Vec::new(),
            expression,
            description,
        }))
    }
}
