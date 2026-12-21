use super::{create_mode, identifier_vector};
use crate::analyzer::Analyzer;
use crate::ast;
use crate::ast::unparse::expression_sql;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_row_access_policy(
        &mut self,
        stmt: &ast::CreateRowAccessPolicyStatement,
    ) -> Result<r::Statement> {
        let statement = if stmt.has_access_keyword {
            "CREATE ROW ACCESS POLICY"
        } else {
            "CREATE ROW POLICY"
        };
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            statement,
        )?;
        reject_policy_syntax_mismatch(stmt, create_mode)?;

        let predicate = &stmt.filter_using.predicate;
        let (table_scan, target_scope) = self.scan_table_operand(&stmt.target, None)?;
        let resolved = self.resolve_expr_in_clause(
            "CREATE ROW ACCESS POLICY statement",
            predicate,
            &target_scope,
        )?;
        let predicate_expr = self.coerce_to_bool(resolved, "USING clause", predicate.span())?;
        let predicate_str = expression_sql(self.src, predicate)?;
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
                predicate: predicate_expr,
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
}

fn reject_policy_syntax_mismatch(
    stmt: &ast::CreateRowAccessPolicyStatement,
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
                "CREATE ROW ACCESS POLICY with {} but policy name not specified",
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
