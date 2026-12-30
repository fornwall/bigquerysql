use crate::analyzer::ddl::identifier_vector;
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::bigquery::statement_type::grant_and_revoke_types;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_grant_or_revoke(
        &mut self,
        stmt: &ast::GrantOrRevokeStatement,
    ) -> Result<r::Statement> {
        let verb = if stmt.is_revoke { "REVOKE" } else { "GRANT" };
        let object_type_list: Vec<_> = (stmt.object_type.iter())
            .map(|word| word.name.to_string())
            .collect();
        if object_type_list.is_empty() {
            reject!(stmt.span, "object_type is required, but missing");
        }
        if grant_and_revoke_types(&stmt.object_type).is_none() {
            reject!(
                stmt.span,
                "Invalid object type for {verb} statement: {}",
                object_type_list.join(" ")
            );
        }
        let resolved = r::GrantOrRevokeStmt {
            privilege_list: resolve_privileges(&stmt.privileges, verb)?,
            object_type_list,
            name_path: identifier_vector(&stmt.target),
            grantee_expr_list: self.resolve_grantees(&stmt.grantees)?,
        };
        Ok(if stmt.is_revoke {
            r::Statement::Revoke(resolved)
        } else {
            r::Statement::Grant(resolved)
        })
    }

    pub(crate) fn resolve_grantees(&mut self, list: &ast::GranteeList) -> Result<Vec<r::Expr>> {
        list.iter()
            .map(|grantee| {
                let resolved = self.resolve_expr_in("GRANTEE LIST", grantee, &Scope::default())?;
                if *resolved.ty() != Type::String
                    && !self.analyze_options.query_parameters.are_undeclared
                {
                    return Err(Error::type_mismatch(
                        grantee.span(),
                        "Query parameters in the GRANTEE list must be STRING type",
                    ));
                }
                Ok(resolved)
            })
            .collect()
    }
}

fn resolve_privileges(privileges: &ast::Privileges, verb: &str) -> Result<Vec<r::Privilege>> {
    privileges
        .privileges
        .iter()
        .map(|privilege| {
            let mut unit_list = Vec::new();
            for path in privilege.paths.iter().flatten() {
                if path.names.len() > 1 {
                    reject!(
                        path.span,
                        "Privileges on nested fields are not supported in {verb}"
                    );
                }
                unit_list.push(r::ObjectUnit {
                    name_path: identifier_vector(path),
                });
            }
            Ok(r::Privilege {
                action_type: privilege.action.name.to_string(),
                unit_list,
            })
        })
        .collect()
}
