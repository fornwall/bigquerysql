use super::{create_modifiers, create_statement_options, identifier_vector};
use crate::analyzer::{Analyzer, ExprContext, WrittenStatement};
use crate::ast;
use crate::ast::unparse::expression_sql;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

const NEW_SYNTAX_PREDICATE_CLAUSE: &str = "CREATE ROW ACCESS POLICY statement";
const LEGACY_SYNTAX_PREDICATE_CLAUSE: &str = "CREATE ROW POLICY statement";
const BOOL_CLAUSE: &str = "USING clause";

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_row_access_policy(
        &mut self,
        stmt: &ast::CreateRowAccessPolicyStatement,
    ) -> Result<r::Statement> {
        let written = if stmt.has_access_keyword {
            WrittenStatement::CreateRowAccessPolicy
        } else {
            WrittenStatement::CreateRowPolicy
        };
        let (_, create_mode) = create_statement_options(
            create_modifiers!(stmt, ast::CreateScope::Default),
            written.name(),
        )?;
        reject_policy_syntax_mismatch(stmt, written, create_mode)?;

        let predicate_clause = if stmt.has_access_keyword {
            NEW_SYNTAX_PREDICATE_CLAUSE
        } else {
            LEGACY_SYNTAX_PREDICATE_CLAUSE
        };
        let (table_scan, predicate) = self.resolve_table_and_predicate(
            &stmt.target,
            &stmt.filter_using.predicate,
            predicate_clause,
        )?;
        let predicate_str = expression_sql(self.src, &stmt.filter_using.predicate)?;
        let grantee_expr_list = match &stmt.grant_to {
            Some(grant_to) => self.resolve_grantees(&grant_to.grantees)?,
            None => Vec::new(),
        };

        Ok(r::Statement::CreateRowAccessPolicy(
            r::CreateRowAccessPolicyStmt {
                hint_list: Vec::new(),
                create_mode,
                name: stmt.name.as_ref().map_or_else(String::new, policy_name),
                target_name_path: identifier_vector(&stmt.target),
                grantee_expr_list,
                table_scan,
                predicate,
                predicate_str,
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_drop_row_access_policy(
        &self,
        stmt: &ast::DropRowAccessPolicyStatement,
    ) -> Result<r::Statement> {
        Ok(r::Statement::DropRowAccessPolicy(
            r::DropRowAccessPolicyStmt {
                hint_list: Vec::new(),
                is_drop_all: false,
                is_if_exists: stmt.is_if_exists,
                name: policy_name(&stmt.name),
                target_name_path: identifier_vector(&stmt.target),
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_drop_all_row_access_policies(
        &self,
        stmt: &ast::DropAllRowAccessPoliciesStatement,
    ) -> Result<r::Statement> {
        if !stmt.has_access_keyword {
            return Err(missing_access_keyword(stmt.span));
        }
        Ok(r::Statement::DropRowAccessPolicy(
            r::DropRowAccessPolicyStmt {
                hint_list: Vec::new(),
                is_drop_all: true,
                is_if_exists: false,
                name: String::new(),
                target_name_path: identifier_vector(&stmt.target),
            },
        ))
    }

    fn resolve_table_and_predicate(
        &mut self,
        target: &ast::PathExpression,
        predicate: &ast::Expr,
        clause: &'static str,
    ) -> Result<(r::TableScan, r::Expr)> {
        let (table_scan, target_scope) = self.scan_table_operand(target, None)?;
        let resolved = self.in_context(ExprContext::clause(clause), |analyzer| {
            analyzer.resolve_expr(predicate, &target_scope)
        })?;
        let resolved = self.coerce_to_bool(resolved, BOOL_CLAUSE, predicate.span())?;
        Ok((table_scan, resolved))
    }
}

fn reject_policy_syntax_mismatch(
    stmt: &ast::CreateRowAccessPolicyStatement,
    written: WrittenStatement,
    create_mode: r::CreateMode,
) -> Result<()> {
    if !stmt.has_access_keyword {
        return Err(missing_access_keyword(stmt.span));
    }
    if let Some(grant_to) = &stmt.grant_to
        && !grant_to.has_grant_keyword_and_parens
    {
        return Err(Error::invalid_clause(
            Some(grant_to.span),
            "Expected keyword GRANT before TO",
        ));
    }
    if !stmt.filter_using.has_filter_keyword {
        return Err(Error::invalid_clause(
            Some(stmt.filter_using.span),
            "Expected keyword FILTER before USING",
        ));
    }
    if stmt.name.is_none() && stmt.grant_to.is_none() {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            "Omitting the GRANT TO clause is not supported for unnamed row access policies",
        ));
    }
    if stmt.name.is_none() && create_mode != r::CreateMode::CreateDefault {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            format!(
                "{} with {} but policy name not specified",
                written.name(),
                create_mode.label(),
            ),
        ));
    }
    Ok(())
}

fn missing_access_keyword(span: Span) -> Error {
    Error::invalid_clause(Some(span), "Expected keyword ACCESS between ROW and POLICY")
}

fn policy_name(name: &ast::PathExpression) -> String {
    let [only] = &name.names[..] else {
        unreachable!("a row access policy name is parsed as one identifier wrapped in a path")
    };
    only.name.clone()
}
