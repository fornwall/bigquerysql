use crate::analyzer::ddl::identifier_vector;
use crate::analyzer::{Analyzer, ExprContext, Scope};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::dcl::{self, DCL_OBJECT_TYPE_IS_REQUIRED, DclVerb};
use crate::resolved as r;
use crate::types::Type;

const GRANTEE_CLAUSE: &str = "GRANTEE LIST";
const GRANTEE_MUST_BE_STRING: &str = "Query parameters in the GRANTEE list must be STRING type";

impl Analyzer<'_> {
    pub(super) fn resolve_grant(&mut self, stmt: &ast::GrantStatement) -> Result<r::Statement> {
        Ok(r::Statement::Grant(self.resolve_dcl(
            &stmt.privileges,
            &stmt.object_type,
            &stmt.target,
            &stmt.grantees,
            stmt.span,
            DclVerb::Grant,
        )?))
    }

    pub(super) fn resolve_revoke(&mut self, stmt: &ast::RevokeStatement) -> Result<r::Statement> {
        let r::GrantStmt {
            hint_list,
            privilege_list,
            object_type_list,
            name_path,
            grantee_expr_list,
        } = self.resolve_dcl(
            &stmt.privileges,
            &stmt.object_type,
            &stmt.target,
            &stmt.grantees,
            stmt.span,
            DclVerb::Revoke,
        )?;
        Ok(r::Statement::Revoke(r::RevokeStmt {
            hint_list,
            privilege_list,
            object_type_list,
            name_path,
            grantee_expr_list,
        }))
    }

    fn resolve_dcl(
        &mut self,
        privileges: &ast::Privileges,
        object_type: &[ast::Identifier],
        target: &ast::PathExpression,
        grantees: &ast::GranteeList,
        span: Span,
        verb: DclVerb,
    ) -> Result<r::GrantStmt> {
        let object_type_list = resolve_object_type(object_type, span, verb)?;
        let privilege_list = resolve_privileges(privileges, verb)?;
        Ok(r::GrantStmt {
            hint_list: Vec::new(),
            privilege_list,
            object_type_list,
            name_path: identifier_vector(target),
            grantee_expr_list: self.resolve_grantees(grantees)?,
        })
    }

    pub(in crate::analyzer) fn resolve_grantees(
        &mut self,
        list: &ast::GranteeList,
    ) -> Result<Vec<r::Expr>> {
        list.grantees
            .iter()
            .map(|grantee| self.resolve_grantee(grantee))
            .collect()
    }

    fn resolve_grantee(&mut self, grantee: &ast::Expr) -> Result<r::Expr> {
        let resolved = self.in_context(ExprContext::clause(GRANTEE_CLAUSE), |analyzer| {
            analyzer.resolve_expr(grantee, &Scope::empty())
        })?;
        if *resolved.ty() != Type::String
            && !self.analyze_options.query_parameters().allows_undeclared()
        {
            return Err(Error::type_mismatch(
                Some(grantee.span()),
                GRANTEE_MUST_BE_STRING,
            ));
        }
        Ok(resolved)
    }
}

fn resolve_privileges(privileges: &ast::Privileges, verb: DclVerb) -> Result<Vec<r::Privilege>> {
    privileges
        .privileges
        .iter()
        .map(|privilege| {
            let mut unit_list = Vec::new();
            for path in privilege.paths.iter().flat_map(|paths| &paths.paths) {
                if path.names.len() > 1 {
                    return Err(Error::invalid_clause(
                        Some(path.span),
                        format!(
                            "Privileges on nested fields are not supported in {}",
                            verb.written()
                        ),
                    ));
                }
                unit_list.push(r::ObjectUnit {
                    name_path: identifier_vector(path),
                });
            }
            Ok(r::Privilege {
                action_type: privilege.action.name.clone(),
                unit_list,
            })
        })
        .collect()
}

fn resolve_object_type(
    object_type: &[ast::Identifier],
    span: Span,
    verb: DclVerb,
) -> Result<Vec<String>> {
    let written: Vec<&str> = object_type.iter().map(ast::Identifier::as_str).collect();
    if written.is_empty() {
        return Err(Error::product_restriction(
            Some(span),
            DCL_OBJECT_TYPE_IS_REQUIRED,
        ));
    }
    if dcl::dcl_object_kind(&written).is_none() {
        return Err(Error::product_restriction(
            Some(span),
            dcl::invalid_object_type(&written, verb),
        ));
    }
    Ok(written.iter().map(|word| (*word).to_owned()).collect())
}
