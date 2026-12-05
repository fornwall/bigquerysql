use crate::ast;
use crate::catalog::{Catalog, Table, TableKind, TableValuedFunction};
use crate::error::{Error, Result};
use crate::function::UserDefinedFunction;
use crate::resolved as r;
use std::collections::HashMap;
use std::sync::Arc;

/// The most levels a chain of views and routines reads through, a table it ends in included.
pub const MOST_NESTED_STORED_BODIES: usize = 16;

/// The error for a chain of views and persistent functions nested deeper than
/// [`MOST_NESTED_STORED_BODIES`], which also covers a circular reference.
pub const TOO_MANY_NESTED_STORED_BODIES: &str = "Too many nested views/persistent user-defined functions or possible circular reference of views/persistent user-defined functions referenced in query. Only 16 levels of nested views/persistent user-defined functions are allowed.";

pub(crate) fn read(query: &ast::Query, catalog: &dyn Catalog) -> Result<()> {
    let mut depths = HashMap::new();
    for source in ast::visit::Node::Query(query).catalog_table_paths(&[]) {
        let path: Vec<_> = source
            .path
            .names
            .iter()
            .map(|name| name.name.as_str())
            .collect();
        if let Ok(table) = catalog.find_table(&path) {
            read_view(&*table, &path.join("."), 1, catalog, &mut depths)?;
        }
    }
    for node in ast::visit::Node::Query(query).descendants() {
        match node {
            ast::visit::Node::Expr(ast::Expr::FunctionCall { name, .. }) => {
                let path: Vec<_> = name.names.iter().map(|name| name.name.as_str()).collect();
                if let Ok(function) = catalog.find_function(&path) {
                    read_function(&function, 1, catalog, &mut depths)?;
                }
            }
            ast::visit::Node::Tvf(call) => {
                let path: Vec<_> = call
                    .name
                    .names
                    .iter()
                    .map(|name| name.name.as_str())
                    .collect();
                if let Ok(function) = catalog.find_table_valued_function(&path) {
                    read_table_function(&function, 1, catalog, &mut depths)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn read_resolved(query: &r::Scan, catalog: &dyn Catalog) -> Result<()> {
    read_node(r::visit::Node::Scan(query), 1, catalog, &mut HashMap::new())
}

fn read_view(
    table: &dyn Table,
    written: &str,
    depth: usize,
    catalog: &dyn Catalog,
    depths: &mut HashMap<String, usize>,
) -> Result<()> {
    if table.kind() != Some(TableKind::View) {
        return Ok(());
    }
    let identity = catalog
        .canonical_table_name(table)
        .unwrap_or_else(|| format!("{:p}", std::ptr::from_ref(table)));
    if !first_reached_at(identity, depth, depths)? {
        return Ok(());
    }
    let Some(body) = catalog.resolved_view_body(table).map_err(|error| {
        if error.position().is_some() {
            error.failing_to_parse_view(written)
        } else {
            error
        }
    })?
    else {
        return Ok(());
    };
    read_node(
        r::visit::Node::Statement(body.statement()),
        depth + 1,
        catalog,
        depths,
    )
}

fn read_function(
    function: &Arc<dyn UserDefinedFunction>,
    depth: usize,
    catalog: &dyn Catalog,
    depths: &mut HashMap<String, usize>,
) -> Result<()> {
    let Some(body) = function.resolved_body() else {
        return Ok(());
    };
    catalog.read_stored_body(crate::catalog::StoredBodyRead::Function(&**function))?;
    read_body(
        body.nodes(),
        format!("function:{:p}", Arc::as_ptr(function)),
        depth,
        catalog,
        depths,
    )
}

fn read_table_function(
    function: &Arc<dyn TableValuedFunction>,
    depth: usize,
    catalog: &dyn Catalog,
    depths: &mut HashMap<String, usize>,
) -> Result<()> {
    let Some(body) = function.resolved_body() else {
        return Ok(());
    };
    read_body(
        std::iter::once(r::visit::Node::Scan(body)),
        format!("tvf:{:p}", Arc::as_ptr(function)),
        depth,
        catalog,
        depths,
    )
}

fn read_node(
    node: r::visit::Node<'_>,
    depth: usize,
    catalog: &dyn Catalog,
    depths: &mut HashMap<String, usize>,
) -> Result<()> {
    for node in node.descendants() {
        match node {
            r::visit::Node::Scan(r::Scan::Table(table)) => {
                read_view(&*table.table, &table.written_path, depth, catalog, depths)?;
            }
            r::visit::Node::Scan(r::Scan::Tvf(tvf)) => {
                if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf {
                    read_table_function(function, depth, catalog, depths)?;
                }
            }
            r::visit::Node::Expr(expr) => {
                if let Some(function) = expr.user_defined_function() {
                    read_function(function, depth, catalog, depths)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn read_body<'a>(
    nodes: impl Iterator<Item = r::visit::Node<'a>>,
    identity: String,
    depth: usize,
    catalog: &dyn Catalog,
    depths: &mut HashMap<String, usize>,
) -> Result<()> {
    if !first_reached_at(identity, depth, depths)? {
        return Ok(());
    }
    for node in nodes {
        read_node(node, depth + 1, catalog, depths)?;
    }
    Ok(())
}

fn first_reached_at(
    identity: String,
    depth: usize,
    depths: &mut HashMap<String, usize>,
) -> Result<bool> {
    if depth >= MOST_NESTED_STORED_BODIES {
        return Err(Error::product_restriction(
            None,
            TOO_MANY_NESTED_STORED_BODIES,
        ));
    }
    if depths
        .get(&identity)
        .is_some_and(|previous| *previous >= depth)
    {
        return Ok(false);
    }
    depths.insert(identity, depth);
    Ok(true)
}
