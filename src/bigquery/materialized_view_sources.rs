use crate::Analysis;
use crate::ast;
use crate::catalog::{Catalog, Table, TableKind, TableValuedFunction};
use crate::error::{Error, Result};
use crate::function::UserDefinedFunction;
use crate::resolved::{self as r, visit::Node};
use std::rc::Rc;
use std::sync::Arc;

/// The most levels a chain of views and routines reads through, a table it ends in included.
pub const MAX_NESTING_DEPTH: usize = 16;

/// The error for a chain of views and persistent functions nested deeper than
/// [`MAX_NESTING_DEPTH`], which also covers a circular reference.
pub const TOO_MANY_NESTED_STORED_BODIES: &str = "Too many nested views/persistent user-defined functions or possible circular reference of \
     views/persistent user-defined functions referenced in query. Only 16 levels of nested \
     views/persistent user-defined functions are allowed.";

pub(crate) fn read(query: &ast::Query, catalog: &dyn Catalog) -> Result<()> {
    let mut sources = Sources::of(catalog);
    for source in ast::visit::Node::Query(query).catalog_table_paths() {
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

pub(crate) fn read_resolved<'c>(query: &r::Scan, catalog: &'c dyn Catalog) -> Result<Sources<'c>> {
    let mut sources = Sources::of(catalog);
    sources.read_node(Node::Scan(query), 1)?;
    Ok(sources)
}

/// The name that identifies `table` among the sources of a materialized view.
pub(crate) fn source_name(catalog: &dyn Catalog, table: &dyn Table) -> String {
    let canonical = catalog.canonical_table_name(table);
    canonical.unwrap_or_else(|| table.name.clone())
}

fn function_name(function: &Arc<dyn UserDefinedFunction>) -> String {
    format!("function:{:p}", Arc::as_ptr(function))
}

/// What a query reads through its stored bodies.
pub(crate) struct Sources<'c> {
    catalog: &'c dyn Catalog,
    bodies: Vec<StoredBody>,
    pub(crate) reads_a_snapshot: bool,
    /// Whether it reads a table that is not a view.
    pub(crate) reads_a_base_table: bool,
    /// The name of the first table function.
    pub(crate) table_function: Option<String>,
}

struct StoredBody {
    name: String,
    /// The deepest level that reached it.
    depth: usize,
    view: Option<Rc<Analysis>>,
}

impl<'c> Sources<'c> {
    fn of(catalog: &'c dyn Catalog) -> Self {
        Sources {
            catalog,
            bodies: Vec::new(),
            reads_a_snapshot: false,
            reads_a_base_table: false,
            table_function: None,
        }
    }

    pub(crate) fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// The body of the view `name`, with its place among the bodies.
    pub(crate) fn view(&self, name: &str) -> Option<(usize, &Analysis)> {
        let at = self.position(name)?;
        Some((at, self.bodies[at].view.as_deref()?))
    }

    /// The place of the body of `function` among the bodies.
    pub(crate) fn function(&self, function: &Arc<dyn UserDefinedFunction>) -> Option<usize> {
        self.position(&function_name(function))
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.bodies.iter().position(|body| body.name == name)
    }

    fn read_view(&mut self, table: &dyn Table, written: &str, depth: usize) -> Result<()> {
        self.reads_a_snapshot |= table.kind == TableKind::Snapshot;
        if !table.kind.is_view() {
            self.reads_a_base_table = true;
            return Ok(());
        }
        let name = source_name(self.catalog, table);
        let Some(at) = self.reaches(name, depth)? else {
            return Ok(());
        };
        let body = self.catalog.resolved_view_body(table).map_err(|error| {
            if error.position().is_some() {
                crate::error::stored_body::view_error(error, written)
            } else {
                error
            }
        })?;
        body.map_or(Ok(()), |body| {
            self.bodies[at].view = Some(body.clone());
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
        if self.reaches(function_name(function), depth)?.is_some() {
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
        let Some(body) = &function.resolved_body else {
            return Ok(());
        };
        let name = format!("tvf:{:p}", Arc::as_ptr(function));
        if self.reaches(name, depth)?.is_some() {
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
                Node::Scan(r::Scan::Tvf(tvf)) => match &tvf.tvf {
                    r::TableValuedFunctionIdentity::Builtin(call) => {
                        let name = call.name().to_owned();
                        self.table_function.get_or_insert(name);
                    }
                    r::TableValuedFunctionIdentity::Prefixed(name) => {
                        self.table_function
                            .get_or_insert_with(|| (*name).to_owned());
                    }
                    r::TableValuedFunctionIdentity::Catalog(function) => {
                        let canonical = self.catalog.canonical_table_function_name(&**function);
                        let name = canonical
                            .filter(|_| depth > 1)
                            .unwrap_or_else(|| function.name_path.join("."));
                        self.table_function.get_or_insert(name);
                        self.read_table_function(function, depth)?;
                    }
                    r::TableValuedFunctionIdentity::GraphExpand(_) => {
                        return Err(Error::unsupported(
                            "a graph table function in a materialized view",
                        ));
                    }
                },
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

    /// The place of the body `name` if this reads it at a deeper level than before, which may
    /// exceed the limit.
    fn reaches(&mut self, name: String, depth: usize) -> Result<Option<usize>> {
        if depth >= MAX_NESTING_DEPTH {
            reject!("{TOO_MANY_NESTED_STORED_BODIES}");
        }
        let known = self.position(&name);
        let at = known.unwrap_or(self.bodies.len());
        if known.is_none() {
            let view = None;
            self.bodies.push(StoredBody { name, depth, view });
        } else if depth <= self.bodies[at].depth {
            return Ok(None);
        }
        self.bodies[at].depth = depth;
        Ok(Some(at))
    }
}
