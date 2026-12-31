//! The objects that analysis resolves names against.

use crate::ascii::AsciiCase as _;
use crate::column_schema::{DatasetId, PartitionKind};
use crate::resolved::{
    Expr, ParameterBinding, ParameterDeclaration, ProcedureSignatureArgument, Value, visit::Node,
};
use crate::types::{Collation, CollationNameTree, Type, TypeParameterTree};
use crate::{AnalysisKind, Error, Result};
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// Implements what the objects of a catalog have in common. Each prints as its name.
macro_rules! catalog_objects {
    ($($object:ident: $definition:ident by $name:ident),* $(,)?) => {$(
        impl dyn $object {
            /// This object as the type `T` that the catalog returned, if it is one.
            pub fn downcast_ref<T: $object>(&self) -> Option<&T> {
                (self as &dyn Any).downcast_ref()
            }
        }

        impl std::ops::Deref for dyn $object {
            type Target = $definition;

            fn deref(&self) -> &$definition {
                self.definition()
            }
        }

        impl fmt::Debug for dyn $object {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.$name.fmt(f)
            }
        }

        impl $object for $definition {
            fn definition(&self) -> &$definition {
                self
            }
        }
    )*};
}

catalog_objects! {
    Table: SimpleTable by name,
    TableValuedFunction: SimpleTableValuedFunction by name_path,
    UserDefinedFunction: SimpleFunction by name_path,
}

mod graph;
mod model;
mod tvf;

pub use graph::{
    GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyValue, PropertyGraph,
};
pub use model::Model;
pub use tvf::{
    SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionSignature,
};

pub use crate::bigquery::path::path_segments;
pub use crate::function::{
    ResolvedFunctionBody, SimpleFunction, TemplatedFunctionBody, UserDefinedFunction,
    WindowOrdering, WindowSupport,
};

/// The objects a statement may name, looked up by the identifier path written in the SQL:
/// `["shop", "orders"]` for `shop.orders`, and `["shop.orders"]` for `` `shop.orders` ``.
///
/// A lookup returns `None` if nothing has that name, which analysis reports as BigQuery does. An
/// error, such as one of [`Error::from_catalog`], stops the analysis. By default the lookups find
/// nothing, and the hooks for what analysis cannot know without data or a clock check nothing.
///
/// What a lookup returns is in the resolved tree, where `downcast_ref` gives your type back:
///
/// ```
/// use bigquerysql::catalog::Table;
/// use bigquerysql::{AnalysisKind, Catalog, Column, ErrorKind, Result, SimpleTable, Type, analyze};
/// use std::sync::Arc;
///
/// struct StoredTable {
///     definition: SimpleTable,
///     owner: String,
/// }
///
/// impl Table for StoredTable {
///     fn definition(&self) -> &SimpleTable {
///         &self.definition
///     }
/// }
///
/// struct Metadata(Arc<StoredTable>);
///
/// impl Catalog for Metadata {
///     fn find_table(&self, path: &[&str]) -> Result<Option<Arc<dyn Table>>> {
///         let is_named = path.join(".") == "shop.orders";
///         Ok(is_named.then(|| self.0.clone() as _))
///     }
/// }
///
/// let orders = StoredTable {
///     definition: SimpleTable::new("orders", vec![Column::new("total", Type::Numeric)]),
///     owner: "sales".into(),
/// };
/// let catalog = Metadata(Arc::new(orders));
/// let analysis = analyze("SELECT SUM(total) FROM shop.orders", &catalog)?;
/// let scan = analysis.table_scans().next().unwrap();
/// assert_eq!(scan.table.downcast_ref::<StoredTable>().unwrap().owner, "sales");
///
/// let missing = analyze("SELECT * FROM shop.customers", &catalog).unwrap_err();
/// assert_eq!(missing.kind(), ErrorKind::Analysis(AnalysisKind::TableNotFound));
/// # Ok::<(), bigquerysql::Error>(())
/// ```
pub trait Catalog {
    /// Looks up a table-valued function.
    fn find_table_valued_function(
        &self,
        _path: &[&str],
    ) -> Result<Option<Arc<dyn TableValuedFunction>>> {
        Ok(None)
    }

    /// Looks up the model that a `MODEL` argument or an `EXPORT MODEL` statement names.
    fn find_model(&self, _path: &[&str]) -> Result<Option<Arc<Model>>> {
        Ok(None)
    }

    /// The full name of a connection that a statement names, unless as `DEFAULT`.
    fn find_connection(&self, _path: &[&str]) -> Result<Option<String>> {
        Ok(None)
    }

    /// Looks up a user-defined function.
    fn find_function(&self, _path: &[&str]) -> Result<Option<Arc<dyn UserDefinedFunction>>> {
        Ok(None)
    }

    /// Looks up the parameters of a stored procedure.
    fn find_procedure(&self, _path: &[&str]) -> Result<Option<Vec<ProcedureSignatureArgument>>> {
        Ok(None)
    }

    /// Looks up a table.
    fn find_table(&self, _path: &[&str]) -> Result<Option<Arc<dyn Table>>> {
        Ok(None)
    }

    /// The table at the time of a `FOR SYSTEM_TIME AS OF` clause that
    /// [`read_table_snapshot`](Self::read_table_snapshot) has accepted; by default as it is now.
    fn find_table_at(&self, snapshot: &TableSnapshot<'_>) -> Result<Option<Arc<dyn Table>>> {
        self.find_table(snapshot.table_path)
    }

    /// The path of a table that the body of a templated function in `project` names. The default
    /// prefixes it to a `dataset.table`.
    fn table_path_in_project<'a>(
        &self,
        path: &[&'a str],
        project: &'a str,
    ) -> Result<Vec<&'a str>> {
        let mut path = path_segments(path).into_owned();
        if path.len() == 2 {
            path.insert(0, project);
        }
        Ok(path)
    }

    /// Looks up a property graph.
    fn find_property_graph(&self, _path: &[&str]) -> Result<Option<Arc<PropertyGraph>>> {
        Ok(None)
    }

    /// Evaluates and checks the time of a `FOR SYSTEM_TIME AS OF`, whether or not the table exists.
    fn read_table_snapshot(&self, _snapshot: &TableSnapshot<'_>) -> Result<()> {
        Ok(())
    }

    /// The time zone of the constants of [`ConstantEvaluator::Request`], of default values of
    /// columns and of `FOR SYSTEM_TIME AS OF`, if not that of
    /// [`AnalyzeOptions`](crate::AnalyzeOptions). In BigQuery it is `America/Los_Angeles` in a
    /// request that does not set `@@time_zone`.
    fn request_option_time_zone(&self) -> Option<crate::TimeZone> {
        None
    }

    /// Evaluates a constant whose value a rule of analysis depends on: an option, or a key argument
    /// of `KEYS.NEW_WRAPPED_KEYSET`. Analysis reports one that it needs and does not get as
    /// unsupported.
    fn evaluate_constant(
        &self,
        _value: &Expr,
        _evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation> {
        Ok(ConstantEvaluation::NotEvaluated)
    }

    /// Why a string cannot be read as a value of `ty` by the `FORMAT` of a `CAST`, for
    /// `date_format`.
    fn unusable_format(&self, _ty: &Type, _format: &str) -> Option<String> {
        None
    }

    /// Checks the body of a procedure in strict mode, before the procedure's name and options. With
    /// `None`, analysis checks it against this catalog.
    fn check_procedure_body(&self, _body: &ProcedureBody<'_>) -> Option<Result<()>> {
        None
    }

    /// Checks that the dataset of a created object exists, where BigQuery looks it up early.
    fn check_dataset_of_created(&self, _name_path: &[&str]) -> Result<()> {
        Ok(())
    }

    /// The analysis of a view's stored query, for the checks of materialized views.
    fn resolved_view_body(
        &self,
        _table: &dyn Table,
    ) -> Result<Option<std::rc::Rc<crate::Analysis>>> {
        Ok(None)
    }

    /// Checks a stored body that a statement reads, such as whether it still analyzes.
    fn read_stored_body(&self, _body: StoredBodyRead<'_>) -> Result<()> {
        Ok(())
    }

    /// Refuses a statement that reads a table without the partition filter that it requires.
    /// Analysis calls it only before it reports an error that BigQuery finds later still.
    fn check_partition_filters(&self, _statement: &crate::resolved::Statement) -> Result<()> {
        Ok(())
    }
}

/// The two evaluators of constant expressions in BigQuery, which differ in the functions they know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstantEvaluator {
    /// Evaluates what the analysis of a statement reads.
    Statement,
    /// Before the analysis: an encryption key, the options of a materialized view, a script's
    /// values.
    Request,
}

/// The body of a procedure, for [`Catalog::check_procedure_body`].
#[derive(Debug, Clone, Copy)]
pub struct ProcedureBody<'a> {
    /// The identifier path of the procedure as written.
    pub name_path: &'a [&'a str],
    /// The procedure's parameters, which the body reads as variables.
    pub arguments: &'a [ProcedureSignatureArgument],
    /// The body, as a list of the one `BEGIN` block that it is.
    pub steps: &'a crate::ast::StatementList,
    /// The request that creates the procedure.
    pub sql: &'a str,
}

/// Outcome of [`Catalog::evaluate_constant`].
#[derive(Debug, Clone, PartialEq)]
pub enum ConstantEvaluation {
    /// The expression's value.
    Evaluated(Value),
    /// Evaluation failed with this message.
    EvaluationError(String),
    /// The catalog did not evaluate the expression.
    NotEvaluated,
}

pub(crate) fn evaluated_constant(
    catalog: &dyn Catalog,
    value: &Expr,
    evaluator: ConstantEvaluator,
) -> Result<ConstantEvaluation> {
    if let (ConstantEvaluator::Statement, Some(error)) =
        (evaluator, undeclared_parameter_error(value))
    {
        return Ok(ConstantEvaluation::EvaluationError(error));
    }
    let evaluation = catalog.evaluate_constant(value, evaluator)?;
    match &evaluation {
        ConstantEvaluation::Evaluated(result) if !result.has_type(value.ty()) => {
            Err(Error::analysis(
                AnalysisKind::CatalogFailure,
                "The catalog evaluated a constant to a value of another type",
            ))
        }
        _ => Ok(evaluation),
    }
}

/// BigQuery's error for evaluating `value`, if that reads a parameter without a value: it names the
/// first of them by name.
fn undeclared_parameter_error(value: &Expr) -> Option<String> {
    let nodes = Node::Expr(value).descendants();
    let undeclared = nodes.filter_map(|node| match node.as_expr()? {
        Expr::Parameter {
            binding: ParameterBinding::Name(name),
            declaration,
            ..
        } if *declaration != ParameterDeclaration::Declared => Some(name),
        _ => None,
    });
    let name = undeclared.min()?;
    Some(format!("Incomplete query parameters {name}"))
}

/// The value of an option that a request needs; `failed` ends the error of its evaluation.
pub(crate) fn evaluated_request_option(
    catalog: &dyn Catalog,
    value: &Expr,
    failed: &str,
) -> Result<Value> {
    match evaluated_constant(catalog, value, ConstantEvaluator::Request)? {
        ConstantEvaluation::Evaluated(value) => Ok(value),
        ConstantEvaluation::EvaluationError(error) => Err(invalid!("{error}; {failed}")),
        ConstantEvaluation::NotEvaluated => Err(Error::unsupported(
            "an option value that the catalog did not evaluate",
        )),
    }
}

/// A stored body a statement reads, offered to [`Catalog::read_stored_body`].
#[derive(Debug, Clone, Copy)]
pub enum StoredBodyRead<'a> {
    /// A user-defined function the analyzed statement calls, checked after resolution.
    Function(&'a dyn UserDefinedFunction),
    /// A table a stored body scans, which takes a level of the stored bodies' nesting.
    Table,
    /// A function a statement calls, read before the call resolves its arguments.
    CalledFunction(&'a dyn UserDefinedFunction),
    /// A table function a statement calls, read before the call resolves its arguments.
    CalledTableFunction(&'a dyn TableValuedFunction),
    /// A view the analyzed statement scans, checked after resolution.
    View(&'a dyn Table),
    /// A view a statement's query names, read once every table it names is found.
    NamedView {
        /// The view's catalog handle.
        view: &'a dyn Table,
        /// The view's path in the statement.
        path: &'a [&'a str],
    },
    /// A table-valued function the analyzed statement calls, checked after resolution.
    TableFunction(&'a dyn TableValuedFunction),
}

/// A table path and its `FOR SYSTEM_TIME AS OF` expression.
#[derive(Debug, Clone, Copy)]
pub struct TableSnapshot<'a> {
    /// The table's identifier path, as [`Catalog::find_table`] receives it.
    pub table_path: &'a [&'a str],
    /// The resolved `AS OF` expression, which reads no table and calls builtin functions only.
    pub expression: &'a Expr,
    /// The expression cast to `TIMESTAMP`, or `None` when no explicit cast allows it.
    pub as_timestamp: Option<&'a Expr>,
}

/// A table, view or other relation of a [`Catalog`], which dereferences to its definition.
pub trait Table: Any + Send + Sync {
    /// What analysis reads of the table.
    fn definition(&self) -> &SimpleTable;
}

/// The kind of object a [`Table`] handle stands for, which BigQuery-specific checks consult.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// A standard table stored in BigQuery.
    BaseTable,
    /// An external table over data outside BigQuery storage.
    External,
    /// A table snapshot.
    Snapshot,
    /// A logical view; its stored query is read through [`Catalog::read_stored_body`].
    View,
    /// A materialized view, whose stored query is read as that of a logical view is.
    MaterializedView,
    /// A wildcard table such as `dataset.events_*`.
    Wildcard,
    /// An `INFORMATION_SCHEMA` view.
    InformationSchemaView,
}

impl TableKind {
    /// Whether the table has a stored query.
    pub fn is_view(self) -> bool {
        matches!(self, Self::View | Self::MaterializedView)
    }
}

/// A column of a [`SimpleTable`]. The type parameters and collations are arranged like the type.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    /// The column's name.
    pub name: Arc<str>,
    /// The column's SQL type.
    pub ty: Type,
    /// Type parameters such as those of `STRING(10)` or `NUMERIC(10, 2)`.
    pub type_parameters: TypeParameterTree,
    /// The collation of the column's values.
    pub collation: Collation,
    /// The collation names as written for the column.
    pub collation_names: CollationNameTree,
    /// Whether this is a pseudo-column, such as `_PARTITIONTIME`, which `SELECT *` omits.
    pub is_pseudo: bool,
    /// Whether DML may write this column.
    pub is_writable: bool,
}

/// The first of `columns` that is named `name`, in any case.
pub(crate) fn column_named<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    let mut columns = columns.iter();
    columns.find(|column| column.name.eq_ignore_case(name))
}

impl Column {
    /// Creates an ordinary writable column with no type parameters or collation.
    pub fn new(name: impl Into<Arc<str>>, ty: Type) -> Self {
        Column {
            name: name.into(),
            ty,
            type_parameters: TypeParameterTree::default(),
            collation: Collation::Unspecified,
            collation_names: CollationNameTree::default(),
            is_pseudo: false,
            is_writable: true,
        }
    }

    /// Creates a writable pseudo-column.
    pub fn pseudo(name: impl Into<Arc<str>>, ty: Type) -> Self {
        Column {
            is_pseudo: true,
            ..Column::new(name, ty)
        }
    }

    /// Sets the collation, written with the names of `collation`.
    #[must_use]
    pub fn with_collation(mut self, collation: Collation) -> Self {
        self.collation_names = CollationNameTree::from_collation(&collation);
        self.collation = collation;
        self
    }
}

/// An in-memory [`Catalog`] for tests and small tools, built with its `with_*` methods.
///
/// A table is found by the last segment of its path, a constant by its name, and other objects by
/// their whole path, each ignoring ASCII case; the first one added wins. It has no procedures.
#[derive(Debug, Clone, Default)]
pub struct SimpleCatalog {
    tables: Vec<Arc<SimpleTable>>,
    table_aliases: Vec<(Vec<String>, Arc<SimpleTable>)>,
    property_graphs: Vec<Arc<PropertyGraph>>,
    functions: Vec<Arc<dyn UserDefinedFunction>>,
    table_valued_functions: Vec<Arc<dyn TableValuedFunction>>,
    models: Vec<Arc<Model>>,
    connections: Vec<String>,
}

impl SimpleCatalog {
    /// Creates an empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a table. To add several in a loop, [`extend`](Extend::extend) the catalog instead.
    #[must_use]
    pub fn with_table(mut self, table: SimpleTable) -> Self {
        self.tables.push(Arc::new(table));
        self
    }

    /// Makes the added table named `table` answer to exactly the path `alias` too.
    #[must_use]
    pub fn with_table_alias(mut self, alias: &[&str], table: &str) -> Self {
        let table = self.table(table).expect("an alias names an added table");
        let alias = alias.iter().map(|&name| name.to_owned()).collect();
        self.table_aliases.push((alias, table));
        self
    }

    fn table(&self, name: &str) -> Option<Arc<SimpleTable>> {
        let mut tables = self.tables.iter();
        tables
            .find(|table| table.name.eq_ignore_case(name))
            .cloned()
    }

    /// Adds a user-defined function; the first function added wins among equal names.
    #[must_use]
    pub fn with_function<F: UserDefinedFunction + 'static>(mut self, function: F) -> Self {
        self.functions.push(Arc::new(function));
        self
    }

    /// Adds a table-valued function.
    #[must_use]
    pub fn with_table_valued_function<F: TableValuedFunction + 'static>(
        mut self,
        function: F,
    ) -> Self {
        self.table_valued_functions.push(Arc::new(function));
        self
    }

    /// Adds a model.
    #[must_use]
    pub fn with_model(mut self, model: Model) -> Self {
        self.models.push(Arc::new(model));
        self
    }

    /// Adds a connection by its full name.
    #[must_use]
    pub fn with_connection(mut self, full_name: impl Into<String>) -> Self {
        self.connections.push(full_name.into());
        self
    }

    /// The tables, in the order they were added.
    pub fn tables(&self) -> impl Iterator<Item = &SimpleTable> {
        self.tables.iter().map(Arc::as_ref)
    }

    /// Adds a property graph.
    #[must_use]
    pub fn with_property_graph(mut self, graph: PropertyGraph) -> Self {
        self.property_graphs.push(Arc::new(graph));
        self
    }
}

impl Extend<SimpleTable> for SimpleCatalog {
    fn extend<I: IntoIterator<Item = SimpleTable>>(&mut self, tables: I) {
        self.tables.extend(tables.into_iter().map(Arc::new));
    }
}

impl Catalog for SimpleCatalog {
    fn find_table_valued_function(
        &self,
        path: &[&str],
    ) -> Result<Option<Arc<dyn TableValuedFunction>>> {
        Ok(find_by_name_path(&self.table_valued_functions, path, |f| {
            &f.name_path
        }))
    }

    fn find_model(&self, path: &[&str]) -> Result<Option<Arc<Model>>> {
        Ok(find_by_name_path(&self.models, path, |model| {
            std::slice::from_ref(&model.full_name)
        }))
    }

    fn find_connection(&self, path: &[&str]) -> Result<Option<String>> {
        Ok(find_by_name_path(
            &self.connections,
            path,
            std::slice::from_ref,
        ))
    }

    fn find_function(&self, path: &[&str]) -> Result<Option<Arc<dyn UserDefinedFunction>>> {
        Ok(find_by_name_path(&self.functions, path, |f| &f.name_path))
    }

    fn find_table(&self, path: &[&str]) -> Result<Option<Arc<dyn Table>>> {
        let mut aliases = self.table_aliases.iter();
        let table = aliases
            .find(|(alias, _)| crate::ascii::same_names(alias, path))
            .map(|(_, table)| Arc::clone(table))
            .or_else(|| self.table(path.last()?));
        Ok(table.map(|table| table as _))
    }

    fn find_property_graph(&self, path: &[&str]) -> Result<Option<Arc<PropertyGraph>>> {
        Ok(find_by_name_path(&self.property_graphs, path, |graph| {
            &graph.name_path
        }))
    }
}

fn find_by_name_path<T: Clone>(
    registered: &[T],
    path: &[&str],
    name_path: impl Fn(&T) -> &[String],
) -> Option<T> {
    let mut registered = registered.iter();
    registered
        .find(|object| path_matches(name_path(object), path))
        .cloned()
}

fn path_matches(registered: &[String], written: &[&str]) -> bool {
    crate::ascii::same_names(
        crate::bigquery::path::dotted_pieces(registered.iter().map(String::as_str)),
        crate::bigquery::path::dotted_pieces(written.iter().copied()),
    )
}

/// The schema of a table and the properties that analysis checks.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTable {
    /// The table's name, as the resolved tree and error messages show it.
    pub name: String,
    /// The dataset that holds the table, for errors and to tell tables of one name apart.
    pub dataset: Option<DatasetId>,
    /// The columns in schema order, which column indexes elsewhere refer to.
    pub columns: Vec<Column>,
    /// The kind of object behind the name.
    pub kind: TableKind,
    /// The indexes of the primary key's columns; empty when the table has none.
    pub primary_key: Vec<usize>,
    /// Whether the table has a privacy unit column, as differential privacy requires.
    pub has_privacy_unit_column: bool,
    /// How the table is partitioned.
    pub partitioning: Option<PartitionKind>,
    /// Whether this is an object table, as `EXTERNAL_OBJECT_TRANSFORM` requires.
    pub is_external_object_table: bool,
    /// The columns for which another one holds generated embeddings, for `VECTOR_SEARCH`.
    pub embedded_columns: Vec<String>,
    /// Whether the `enable_change_history` option is set, as `CHANGES` requires.
    pub change_history_enabled: bool,
    /// Whether this is a temporary table of a script or session.
    pub is_temporary: bool,
    /// Whether rows are values of the first column's type; every later column is a pseudo-column.
    pub is_value_table: bool,
}

impl SimpleTable {
    /// A standard table that is not partitioned and has no primary key.
    pub fn new(name: impl Into<String>, columns: Vec<Column>) -> Self {
        SimpleTable {
            name: name.into(),
            dataset: None,
            columns,
            kind: TableKind::BaseTable,
            primary_key: Vec::new(),
            has_privacy_unit_column: false,
            partitioning: None,
            is_external_object_table: false,
            embedded_columns: Vec::new(),
            change_history_enabled: false,
            is_temporary: false,
            is_value_table: false,
        }
    }

    /// `project:dataset.table`, or the name of a table that is in no dataset.
    pub fn full_name(&self) -> String {
        match &self.dataset {
            Some(dataset) => format!("{}.{}", dataset.as_ref(), self.name),
            None => self.name.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, column: &str) -> SimpleTable {
        SimpleTable::new(name, vec![Column::new(column, Type::Int64)])
    }

    #[test]
    fn the_first_table_of_a_name_wins_however_it_was_added() {
        let mut catalog = SimpleCatalog::new().with_table(table("Dup", "first"));
        catalog.extend([table("dUP", "second"), table("other", "only")]);
        for (path, column) in [
            (["dataset", "DUP"], "first"),
            (["dataset", "Other"], "only"),
        ] {
            let found = catalog.find_table(&path).unwrap().unwrap();
            assert_eq!(&*found.columns[0].name, column);
        }
        assert_eq!(catalog.tables().count(), 3);
    }
}
