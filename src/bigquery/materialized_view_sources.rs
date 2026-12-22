use crate::ast;
use crate::catalog::{Catalog, Table, TableKind, TableValuedFunction};
use crate::error::{Error, Result};
use crate::function::UserDefinedFunction;
use crate::resolved::{self as r, visit::Node};
use std::collections::HashMap;
use std::sync::Arc;

/// The most levels a chain of views and routines reads through, a table it ends in included.
pub const MAX_NESTING_DEPTH: usize = 16;

/// The error for a chain of views and persistent functions nested deeper than
/// [`MAX_NESTING_DEPTH`], which also covers a circular reference.
pub const TOO_MANY_NESTED_STORED_BODIES: &str = "Too many nested views/persistent user-defined functions or possible circular reference of views/persistent user-defined functions referenced in query. Only 16 levels of nested views/persistent user-defined functions are allowed.";

pub(crate) fn read(query: &ast::Query, catalog: &dyn Catalog) -> Result<()> {
    let mut sources = Sources::of(catalog);
    for source in ast::visit::Node::Query(query).catalog_table_paths(&[]) {
        let path = source.path.name_strs();
        if let Ok(table) = catalog.find_table(&path) {
            sources.read_view(&*table, &path.join("."), 1)?;
        }
    }
    for node in ast::visit::Node::Query(query).descendants() {
        match node {
            ast::visit::Node::Expr(ast::Expr::FunctionCall { name, .. }) => {
                if let Ok(function) = catalog.find_function(&name.name_strs()) {
                    sources.read_function(&function, 1)?;
                }
            }
            ast::visit::Node::Tvf(call) => {
                let path = call.name.name_strs();
                if let Ok(function) = catalog.find_table_valued_function(&path) {
                    sources.read_table_function(&function, 1)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn read_resolved(query: &r::Scan, catalog: &dyn Catalog) -> Result<()> {
    Sources::of(catalog).read_node(Node::Scan(query), 1)
}

/// The name that identifies `table` among the sources of a materialized view.
pub(crate) fn source_name(catalog: &dyn Catalog, table: &dyn Table) -> String {
    let canonical = catalog.canonical_table_name(table);
    canonical.unwrap_or_else(|| table.name().to_owned())
}

/// The stored bodies a query reads through, each with the deepest level that reached it.
struct Sources<'c> {
    catalog: &'c dyn Catalog,
    depths: HashMap<String, usize>,
}

impl<'c> Sources<'c> {
    fn of(catalog: &'c dyn Catalog) -> Self {
        Sources {
            catalog,
            depths: HashMap::new(),
        }
    }

    fn read_view(&mut self, table: &dyn Table, written: &str, depth: usize) -> Result<()> {
        if table.kind() != Some(TableKind::View)
            || !self.reaches(source_name(self.catalog, table), depth)?
        {
            return Ok(());
        }
        let body = self.catalog.resolved_view_body(table).map_err(|error| {
            if error.position().is_some() {
                crate::error::stored_body::view_error(error, written)
            } else {
                error
            }
        })?;
        body.map_or(Ok(()), |body| {
            self.read_node(Node::Statement(body.statement()), depth + 1)
        })
    }

    fn read_function(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        depth: usize,
    ) -> Result<()> {
        let Some(body) = function.resolved_body() else {
            return Ok(());
        };
        self.catalog
            .read_stored_body(crate::catalog::StoredBodyRead::Function(&**function))?;
        if self.reaches(format!("function:{:p}", Arc::as_ptr(function)), depth)? {
            for node in body.nodes() {
                self.read_node(node, depth + 1)?;
            }
        }
        Ok(())
    }

    fn read_table_function(
        &mut self,
        function: &Arc<dyn TableValuedFunction>,
        depth: usize,
    ) -> Result<()> {
        if let Some(body) = function.resolved_body()
            && self.reaches(format!("tvf:{:p}", Arc::as_ptr(function)), depth)?
        {
            self.read_node(Node::Scan(body), depth + 1)?;
        }
        Ok(())
    }

    fn read_node(&mut self, node: Node<'_>, depth: usize) -> Result<()> {
        for node in node.descendants() {
            match node {
                Node::Scan(r::Scan::Table(table)) => {
                    self.read_view(&*table.table, &table.path, depth)?;
                }
                Node::Scan(r::Scan::Tvf(tvf)) => {
                    if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf {
                        self.read_table_function(function, depth)?;
                    }
                }
                Node::Expr(expr) => {
                    if let Some(function) = expr.user_defined_function() {
                        self.read_function(function, depth)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether `body` is read at a deeper level than before, which may exceed the limit.
    fn reaches(&mut self, body: String, depth: usize) -> Result<bool> {
        if depth >= MAX_NESTING_DEPTH {
            return Err(Error::bigquery_restriction(
                None,
                TOO_MANY_NESTED_STORED_BODIES,
            ));
        }
        let deepest = self.depths.entry(body).or_default();
        let is_deeper = depth > *deepest;
        *deepest = depth.max(*deepest);
        Ok(is_deeper)
    }
}
