use super::*;
use crate::analyzer::ddl::identifier_vector;
use crate::bigquery::statement_type::granted_object;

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
        if granted_object(&stmt.object_type).is_none() {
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
        let mut resolved = Vec::with_capacity(list.len());
        for grantee in list {
            let expr = self.resolve_expr_in("GRANTEE LIST", grantee, &Scope::default())?;
            if *expr.ty() != Type::String && !self.analyze_options.query_parameters.are_undeclared {
                return Err(mismatch!(
                    grantee.span(),
                    "Query parameters in the GRANTEE list must be STRING type"
                ));
            }
            resolved.push(expr);
        }
        Ok(resolved)
    }
}

fn resolve_privileges(privileges: &ast::Privileges, verb: &str) -> Result<Vec<r::Privilege>> {
    let mut resolved = Vec::with_capacity(privileges.privileges.len());
    for privilege in &privileges.privileges {
        let mut column_list = Vec::new();
        for path in privilege.paths.iter().flatten() {
            let [column] = &path.names[..] else {
                reject!(
                    path.span,
                    "Privileges on nested fields are not supported in {verb}"
                );
            };
            column_list.push(column.name.to_string());
        }
        resolved.push(r::Privilege {
            action_type: privilege.action.name.to_string(),
            column_list,
        });
    }
    Ok(resolved)
}
