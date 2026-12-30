//! The objects analysis resolves names against.
//!
//! Analysis asks a [`Catalog`] for each table, function, procedure, model, connection, constant
//! and property graph a statement names. The lookups return the object traits defined here, such
//! as [`Table`] and [`TableValuedFunction`]. [`SimpleCatalog`] is an in-memory
//! implementation for tests and small tools, built from [`SimpleTable`]s and the other
//! `Simple*` objects. To analyze against your own metadata, implement [`Catalog`] yourself,
//! as its documentation shows.

use crate::ascii::AsciiCase as _;
use crate::column_schema::PartitionKind;
use crate::resolved::{Expr, ProcedureSignature, ProcedureSignatureArgument, Value};
use crate::types::{Collation, CollationNameTree, Type, TypeParameterTree};
use crate::{AnalysisKind, Error, Span};
use std::any::Any;
use std::fmt;
use std::sync::Arc;

mod failure;
pub use failure::CatalogFailure;

macro_rules! downcast_catalog_objects {
    ($($object:ident),*) => {$(
        impl dyn $object {
            /// This object as the type `T` that the catalog returned, or `None` if it is
            /// of another type.
            pub fn downcast_ref<T: $object>(&self) -> Option<&T> {
                (self as &dyn Any).downcast_ref()
            }
        }

    )*};
}

downcast_catalog_objects!(Table, TableValuedFunction, UserDefinedFunction);

mod graph;
mod tvf;

pub use graph::{
    GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyValue, PropertyGraph,
};
pub use tvf::{
    SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionResult, TableValuedFunctionSignature,
};

pub use crate::bigquery::path::path_segments;
pub use crate::function::{
    ResolvedFunctionBody, TemplatedFunctionBody, UserDefinedFunction, WindowOrdering, WindowSupport,
};

/// The objects a statement may name, as analysis looks them up.
///
/// Analysis asks the catalog for tables and views, user-defined and table-valued functions,
/// procedures, models, connections, constants and property graphs, each by the identifier path
/// written in the SQL: `["shop", "orders"]` for `shop.orders`, and `["shop.orders"]` for
/// `` `shop.orders` ``. A lookup returns [`CatalogError::NotFound`] when nothing has that name,
/// which analysis reports as BigQuery's "not found" error, and [`CatalogError::Failed`] when the
/// lookup itself failed, which stops analysis with an [`AnalysisKind::CatalogFailure`] error.
///
/// Every method has a default, so an implementation overrides only the lookups it needs:
/// lookups find nothing, and the hooks for what analysis cannot know without data or a clock,
/// such as snapshot times and computed option values, leave those checks out.
///
/// [`SimpleCatalog`] is an in-memory implementation for tests and small tools. To analyze
/// against your own metadata, implement this trait and the object traits its lookups return,
/// such as [`Table`]. The handles a lookup returns appear unchanged in the resolved tree,
/// where `downcast_ref` turns them back into your types:
///
/// ```
/// use std::collections::HashMap;
/// use std::sync::Arc;
///
/// use bigquerysql::catalog::{CatalogError, CatalogFailure, Table};
/// use bigquerysql::{AnalysisKind, Catalog, Column, ErrorKind, SimpleTable, Type, analyze};
///
/// /// A table as your metadata store describes it.
/// #[derive(Debug)]
/// struct StoredTable {
///     schema: SimpleTable,
///     owner: String,
/// }
///
/// impl Table for StoredTable {
///     fn schema(&self) -> &SimpleTable {
///         &self.schema
///     }
/// }
///
/// /// Tables by `dataset.table` name.
/// struct Metadata {
///     tables: HashMap<String, Arc<StoredTable>>,
/// }
///
/// impl Catalog for Metadata {
///     fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
///         // `shop.orders` and `` `shop.orders` `` name the same table.
///         let name = path.join(".");
///         if name.starts_with("archive.") {
///             return Err(CatalogError::Failed(CatalogFailure::from("the archive is offline")));
///         }
///         match self.tables.get(&name) {
///             Some(table) => Ok(table.clone()),
///             None => Err(CatalogError::NotFound),
///         }
///     }
/// }
///
/// let columns = vec![Column::new("id", Type::Int64), Column::new("total", Type::Numeric)];
/// let orders = StoredTable {
///     schema: SimpleTable::new("orders", columns),
///     owner: "sales".into(),
/// };
/// let catalog = Metadata {
///     tables: HashMap::from([("shop.orders".to_string(), Arc::new(orders))]),
/// };
///
/// let analysis = analyze("SELECT SUM(total) FROM shop.orders", &catalog)?;
/// let scan = analysis.table_scans().next().unwrap();
/// let table = scan.table.downcast_ref::<StoredTable>().unwrap();
/// assert_eq!(table.owner, "sales");
///
/// let missing = analyze("SELECT * FROM shop.customers", &catalog).unwrap_err();
/// assert_eq!(missing.kind(), ErrorKind::Analysis(AnalysisKind::TableNotFound));
/// assert_eq!(missing.object_path().unwrap(), ["shop", "customers"].map(Box::from));
///
/// let failed = analyze("SELECT * FROM archive.orders", &catalog).unwrap_err();
/// assert_eq!(failed.kind(), ErrorKind::Analysis(AnalysisKind::CatalogFailure));
/// assert_eq!(failed.message(), "the archive is offline");
/// # Ok::<(), bigquerysql::Error>(())
/// ```
pub trait Catalog {
    /// Computes the output columns of an `EXTERNAL_QUERY` call from its connection, query and
    /// options arguments. The default returns `NotFound`, which analysis reports as
    /// unsupported.
    fn resolve_external_query(
        &self,
        _connection_id: &Expr,
        _query: &Expr,
        _options: Option<&Expr>,
    ) -> Result<Vec<Column>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a table-valued function by its identifier path.
    fn find_table_valued_function(
        &self,
        _path: &[&str],
    ) -> Result<Arc<dyn TableValuedFunction>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// The full name of the BigQuery ML model at an identifier path, which a `MODEL` argument
    /// or an `EXPORT MODEL` statement names.
    fn find_model(&self, _path: &[&str]) -> Result<String, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// The full name of the connection at an identifier path, which a `WITH CONNECTION` clause
    /// or a `CONNECTION` argument names; `$connection_default` stands for the default one.
    fn find_connection(&self, _path: &[&str]) -> Result<String, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a user-defined function by its identifier path.
    fn find_function(&self, _path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a stored procedure by its identifier path.
    fn find_procedure(&self, _path: &[&str]) -> Result<Procedure, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a table by its identifier path.
    fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up the definition that a table had at the time of a `FOR SYSTEM_TIME AS OF` clause,
    /// with the columns that it had then.
    ///
    /// Analysis resolves a table that has the clause to this definition, once
    /// [`read_table_snapshot`](Self::read_table_snapshot) has accepted the same `snapshot`. It may
    /// also ask [`find_table`](Self::find_table) whether the table still exists and whether it is
    /// a view. The default returns the present definition.
    fn find_table_at(&self, snapshot: &TableSnapshot<'_>) -> Result<Arc<dyn Table>, CatalogError> {
        self.find_table(snapshot.table_path)
    }

    /// Qualifies a table path written in a templated SQL function body with the project that
    /// owns the function, before a lookup or [`read_table_snapshot`](Self::read_table_snapshot)
    /// takes it.
    ///
    /// The default splits dotted segments and prefixes `project` to a `dataset.table` path.
    /// Override it for a different path layout, or return `Err` to refuse the path.
    fn table_path_in_project<'a>(
        &self,
        path: &[&'a str],
        project: &'a str,
    ) -> Result<Vec<&'a str>, CatalogError> {
        let mut path = crate::catalog::path_segments(path).into_owned();
        if path.len() == 2 {
            path.insert(0, project);
        }
        Ok(path)
    }

    /// Looks up a property graph by its identifier path.
    fn find_property_graph(&self, _path: &[&str]) -> Result<Arc<PropertyGraph>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a script variable, which the first name of a path that names no column may be.
    fn find_constant(&self, _name: &str) -> Result<Arc<Constant>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Evaluates a `FOR SYSTEM_TIME AS OF` expression and, when
    /// [`SnapshotChecks::TimeAndTable`] asks for it, checks that the table existed then.
    ///
    /// Analysis has no clock or storage, so these checks belong to the caller; return `Err` to
    /// reject the read. The default checks nothing.
    fn read_table_snapshot(&self, _snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        Ok(())
    }

    /// The default time zone in which analysis reads the constants of
    /// [`ConstantEvaluator::Request`], the default values of columns to check them, and the
    /// expression of a table's `FOR SYSTEM_TIME AS OF` clause, overriding the one in
    /// [`AnalyzeOptions`](crate::AnalyzeOptions); `None` keeps the latter.
    ///
    /// In BigQuery it is `America/Los_Angeles` in a request that does not set `@@time_zone`.
    fn request_option_time_zone(&self) -> Option<crate::TimeZone> {
        None
    }

    /// Evaluates a constant expression whose value a rule of analysis depends on: the value of
    /// an option, or a key argument of `KEYS.NEW_WRAPPED_KEYSET`. The default leaves it
    /// unevaluated, which makes analysis report a value it cannot do without as unsupported.
    fn evaluate_constant(
        &self,
        _value: &Expr,
        _evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogError> {
        Ok(ConstantEvaluation::NotEvaluated)
    }

    /// Why a string cannot be read as a value of `ty`, a date or time type, by `format`, the
    /// `FORMAT` of a `CAST`: BigQuery checks it for the options of files, such as `date_format`.
    /// The default checks nothing.
    fn unusable_format(&self, _ty: &Type, _format: &str) -> Option<String> {
        None
    }

    /// Checks the statements in the body of a procedure in strict mode, which BigQuery does before
    /// it looks at the procedure's name and options. The default checks nothing.
    fn check_procedure_body(&self, _body: &ProcedureBody<'_>) -> Result<(), CatalogError> {
        Ok(())
    }

    /// Checks that the dataset exists in which a statement creates `name_path`, where BigQuery
    /// looks that up while it analyzes the statement. The default checks nothing.
    fn check_dataset_of_created(&self, _name_path: &[&str]) -> Result<(), CatalogError> {
        Ok(())
    }

    /// Evaluates a filter predicate in a materialized view's query. `None` makes analysis read
    /// the predicate itself, which it can only if that is a literal.
    fn materialized_view_predicate(
        &self,
        _expression: &Expr,
    ) -> Result<Option<MaterializedViewPredicate>, CatalogError> {
        Ok(None)
    }

    /// The fully qualified name that identifies a table-valued function in materialized view
    /// diagnostics; `None` uses its name path.
    fn canonical_table_function_name(&self, _function: &dyn TableValuedFunction) -> Option<String> {
        None
    }

    /// The fully qualified name that identifies a table, so materialized view checks recognize
    /// two references to it as the same source; `None` uses its [name](SimpleTable::name).
    fn canonical_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }

    /// The analysis of a view's stored query, for materialized view checks that look through
    /// views to the tables beneath them; `None` skips the view's body.
    fn resolved_view_body(
        &self,
        _table: &dyn Table,
    ) -> crate::Result<Option<std::rc::Rc<crate::Analysis>>> {
        Ok(None)
    }

    /// Lets the catalog check each stored body a statement reads: a view, a user-defined
    /// function or a table-valued function, as [`StoredBodyRead`] describes. Return `Err` to
    /// reject the statement, for example when stored bodies nest too deeply or one no longer
    /// analyzes. The default accepts every read.
    fn read_stored_body(&self, _body: StoredBodyRead<'_>) -> crate::Result<()> {
        Ok(())
    }

    /// Refuses a statement that reads a table without the filter over its partitions that the
    /// table requires. BigQuery looks for these filters late, so a catalog can check a statement
    /// after its analysis. But some errors come later still, such as those for the names and types
    /// of a result: before analysis reports one of them it calls this. The default finds nothing.
    fn check_partition_filters(
        &self,
        _statement: &crate::resolved::Statement,
    ) -> crate::Result<()> {
        Ok(())
    }

    /// The table's name with its project number in place of the project ID, as some BigQuery
    /// error messages show it; `None` uses the name as written.
    fn numbered_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }
}

/// The two evaluators of constant expressions in BigQuery, which differ in the functions they
/// know. The default time zone of a call is that of [`Catalog::request_option_time_zone`] in both,
/// even where analysis reads the literals in another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstantEvaluator {
    /// Evaluates what the analysis of a statement reads.
    Statement,
    /// Evaluates what a request needs before its statement is analyzed, such as the encryption
    /// key of a `CREATE TABLE AS SELECT` or the location of a `CREATE SCHEMA`, and the options
    /// of a materialized view.
    Request,
}

/// The body of a procedure, for [`Catalog::check_procedure_body`].
#[derive(Debug, Clone, Copy)]
pub struct ProcedureBody<'a> {
    /// The identifier path of the procedure as written.
    pub name_path: &'a [&'a str],
    /// The procedure's parameters, which the body reads as variables.
    pub arguments: &'a [ProcedureSignatureArgument],
    /// Where [`sql`](Self::sql) has the statements between `BEGIN` and `END`.
    pub span: Span,
    /// The request that creates the procedure.
    pub sql: &'a str,
}

/// What a hook that only checks has found.
pub(crate) fn checked(result: Result<(), CatalogError>) -> crate::Result<()> {
    match result {
        Ok(()) | Err(CatalogError::NotFound) => Ok(()),
        Err(CatalogError::Failed(failure)) => Err(Error::from_catalog_failure(None, failure)),
    }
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

fn evaluator_failure(error: CatalogError, evaluator: &str) -> Error {
    match error {
        CatalogError::Failed(failure) => Error::from_catalog_failure(None, failure),
        CatalogError::NotFound => Error::analysis(
            AnalysisKind::CatalogFailure,
            format!("{evaluator} evaluator was not found"),
        ),
    }
}

pub(crate) fn evaluated_predicate(
    catalog: &dyn Catalog,
    predicate: &Expr,
) -> crate::Result<Option<MaterializedViewPredicate>> {
    catalog
        .materialized_view_predicate(predicate)
        .map_err(|error| evaluator_failure(error, "The materialized view predicate"))
}

pub(crate) fn evaluated_constant(
    catalog: &dyn Catalog,
    value: &Expr,
    evaluator: ConstantEvaluator,
) -> crate::Result<ConstantEvaluation> {
    let evaluation = catalog
        .evaluate_constant(value, evaluator)
        .map_err(|error| evaluator_failure(error, "The constant"))?;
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

/// The value of an option that a request needs; `failed` ends the error of an evaluation that
/// fails.
pub(crate) fn evaluated_request_option(
    catalog: &dyn Catalog,
    value: &Expr,
    failed: &str,
) -> crate::Result<Value> {
    match evaluated_constant(catalog, value, ConstantEvaluator::Request)? {
        ConstantEvaluation::Evaluated(value) => Ok(value),
        ConstantEvaluation::EvaluationError(error) => Err(invalid!("{error}; {failed}")),
        ConstantEvaluation::NotEvaluated => Err(Error::unsupported(
            "an option value that the catalog did not evaluate",
        )),
    }
}

/// A materialized view filter predicate as [`Catalog::materialized_view_predicate`] evaluates
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedViewPredicate {
    /// `None` means not folded; `Some(None)` is SQL `NULL`.
    pub value: Option<Option<bool>>,
    /// Resolved column identifiers referenced by the predicate.
    pub columns: Vec<usize>,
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

/// A table path and its `FOR SYSTEM_TIME AS OF` expression, offered to
/// [`Catalog::read_table_snapshot`] and then to [`Catalog::find_table_at`].
#[derive(Debug, Clone, Copy)]
pub struct TableSnapshot<'a> {
    /// The table's identifier path, as [`Catalog::find_table`] receives it.
    pub table_path: &'a [&'a str],
    /// The resolved `AS OF` expression, which reads no table and calls builtin functions only.
    pub expression: &'a Expr,
    /// The expression cast to `TIMESTAMP`, or `None` when no explicit cast allows it.
    pub as_timestamp: Option<&'a Expr>,
    /// Which checks the analyzer asks for.
    pub checks: SnapshotChecks,
}

/// The checks [`Catalog::read_table_snapshot`] is asked to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotChecks {
    /// Evaluate the snapshot time only.
    TimeOnly,
    /// Evaluate the snapshot time and check that the table existed at that time.
    TimeAndTable,
}

/// The error a [`Catalog`] lookup or hook returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// No object has the requested name, or the hook has nothing to offer.
    NotFound,
    /// The catalog failed; analysis stops with this failure.
    Failed(CatalogFailure),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogError::NotFound => f.write_str("not found"),
            CatalogError::Failed(failure) => fmt::Display::fmt(failure, f),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound => None,
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// A table, view or other relation of a [`Catalog`]. Analysis reads its [`schema`](Self::schema),
/// whose fields a `dyn Table` dereferences to; anything else that the implementing type holds
/// is the catalog's own.
pub trait Table: Any + Send + Sync {
    /// What analysis reads of the table.
    fn schema(&self) -> &SimpleTable;
}

impl std::ops::Deref for dyn Table {
    type Target = SimpleTable;

    fn deref(&self) -> &SimpleTable {
        self.schema()
    }
}

impl fmt::Debug for dyn Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.name.fmt(f)
    }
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

/// A script variable, which a statement reads as a constant.
#[derive(Debug, Clone, PartialEq)]
pub struct Constant {
    /// The variable's name.
    pub name: String,
    /// The variable's SQL type.
    pub ty: Type,
    /// The value, or `None` when it is unknown during analysis.
    pub value: Option<Value>,
}

/// A stored procedure that a `CALL` statement invokes.
#[derive(Debug, Clone)]
pub struct Procedure {
    /// The procedure's full identifier path.
    pub name_path: Vec<String>,
    /// The parameters a `CALL` must supply, with their modes and types.
    pub signature: ProcedureSignature,
}

/// A column of a [`SimpleTable`].
///
/// The type parameters and the collations are arranged like the type and must fit it.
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
/// A table is found by the last segment of the path written in the SQL, ignoring ASCII case,
/// so `orders`, `shop.orders` and `` `project.shop.orders` `` all find the table `orders`;
/// of tables whose names differ only in case, the first one added is found. Constants are found
/// by their name, and other objects by their whole name path, ignoring ASCII case, with `` `a.b` ``
/// matching `a.b`. Procedures are never found, and the hooks keep [`Catalog`]'s defaults.
///
/// ```
/// use bigquerysql::{Catalog, Column, SimpleCatalog, SimpleTable, Type};
///
/// let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
///     "orders",
///     vec![Column::new("id", Type::Int64), Column::new("total", Type::Numeric)],
/// ));
/// let orders = catalog.find_table(&["shop", "Orders"]).unwrap();
/// assert_eq!(&*orders.columns[1].name, "total");
/// ```
#[derive(Debug, Clone, Default)]
pub struct SimpleCatalog {
    tables: Vec<Arc<SimpleTable>>,
    table_aliases: Vec<(Vec<String>, Arc<SimpleTable>)>,
    property_graphs: Vec<Arc<PropertyGraph>>,
    constants: Vec<Arc<Constant>>,
    functions: Vec<Arc<dyn UserDefinedFunction>>,
    table_valued_functions: Vec<Arc<dyn TableValuedFunction>>,
    models: Vec<String>,
    connections: Vec<String>,
}

impl SimpleCatalog {
    /// Creates an empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a table; the first table added wins among names equal ignoring ASCII case.
    ///
    /// To add tables in a loop, [`extend`](Extend::extend) the catalog instead.
    #[must_use]
    pub fn with_table(mut self, table: SimpleTable) -> Self {
        self.tables.push(Arc::new(table));
        self
    }

    /// Makes the added table named `table` answer to exactly the path `alias` too.
    ///
    /// # Panics
    ///
    /// Panics if no table of that name was added.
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

    /// Adds a model by its full name, such as `dataset.model`.
    #[must_use]
    pub fn with_model(mut self, full_name: impl Into<String>) -> Self {
        self.models.push(full_name.into());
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

    /// Adds a constant.
    #[must_use]
    pub fn with_constant(mut self, constant: Constant) -> Self {
        self.constants.push(Arc::new(constant));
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
    ) -> Result<Arc<dyn TableValuedFunction>, CatalogError> {
        find_by_name_path(&self.table_valued_functions, path, |f| &f.name_path)
    }

    fn find_model(&self, path: &[&str]) -> Result<String, CatalogError> {
        find_by_name_path(&self.models, path, std::slice::from_ref)
    }

    fn find_connection(&self, path: &[&str]) -> Result<String, CatalogError> {
        find_by_name_path(&self.connections, path, std::slice::from_ref)
    }

    fn find_function(&self, path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        find_by_name_path(&self.functions, path, |f| f.name_path())
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        let mut aliases = self.table_aliases.iter();
        let table = aliases
            .find(|(alias, _)| crate::ascii::same_names(alias, path))
            .map(|(_, table)| Arc::clone(table))
            .or_else(|| self.table(path.last()?))
            .ok_or(CatalogError::NotFound)?;
        Ok(table)
    }

    fn find_property_graph(&self, path: &[&str]) -> Result<Arc<PropertyGraph>, CatalogError> {
        find_by_name_path(&self.property_graphs, path, |graph| &graph.name_path)
    }

    fn find_constant(&self, name: &str) -> Result<Arc<Constant>, CatalogError> {
        let mut constants = self.constants.iter();
        constants
            .find(|constant| constant.name.eq_ignore_case(name))
            .cloned()
            .ok_or(CatalogError::NotFound)
    }
}

fn find_by_name_path<T: Clone>(
    registered: &[T],
    path: &[&str],
    name_path: impl Fn(&T) -> &[String],
) -> Result<T, CatalogError> {
    registered
        .iter()
        .find(|object| path_matches(name_path(object), path))
        .cloned()
        .ok_or(CatalogError::NotFound)
}

fn path_matches(registered: &[String], written: &[&str]) -> bool {
    crate::ascii::same_names(
        crate::bigquery::path::dotted_pieces(registered.iter().map(String::as_str)),
        crate::bigquery::path::dotted_pieces(written.iter().copied()),
    )
}

/// The schema of a table and the properties that analysis checks, without its rows.
///
/// [`new`](Self::new) describes a standard table; set the fields in which another differs:
///
/// ```
/// use bigquerysql::{Column, SimpleTable, Type, catalog::TableKind};
///
/// let view = SimpleTable {
///     kind: TableKind::View,
///     ..SimpleTable::new("recent_orders", vec![Column::new("id", Type::Int64)])
/// };
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTable {
    /// The table's name, as the resolved tree and error messages show it.
    pub name: String,
    /// The columns in schema order, which column indexes elsewhere refer to.
    pub columns: Vec<Column>,
    /// The kind of object behind the name.
    pub kind: TableKind,
    /// The indexes of the primary key's columns; empty when the table has none.
    pub primary_key: Vec<usize>,
    /// Whether the table has a privacy unit column, as queries with differential privacy or an
    /// aggregation threshold require.
    pub has_privacy_unit_column: bool,
    /// How the table is partitioned, which decides whether a statement that alters or copies it may
    /// set partitioning options, and how a materialized view over it may be partitioned.
    pub partitioning: Option<PartitionKind>,
    /// Whether this is an object table over Cloud Storage objects, as
    /// `EXTERNAL_OBJECT_TRANSFORM` requires.
    pub is_external_object_table: bool,
    /// The names of the columns for which another column holds generated embeddings, which
    /// `VECTOR_SEARCH` uses.
    pub embedded_columns: Vec<String>,
    /// Whether the `enable_change_history` option is set, as the `CHANGES` table function
    /// requires.
    pub change_history_enabled: bool,
    /// Whether this is a temporary table of a script or session.
    pub is_temporary: bool,
    /// Whether rows are values of the first column's type, which a range variable binds
    /// directly. Every later column is a pseudo-column.
    pub is_value_table: bool,
}

impl SimpleTable {
    /// A standard table that is not partitioned and has no primary key.
    pub fn new(name: impl Into<String>, columns: Vec<Column>) -> Self {
        SimpleTable {
            name: name.into(),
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
}

impl Table for SimpleTable {
    fn schema(&self) -> &SimpleTable {
        self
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
            let found = catalog.find_table(&path).unwrap();
            assert_eq!(&*found.columns[0].name, column);
        }
        assert_eq!(catalog.tables().count(), 3);
    }
}
